//! Access-control configuration schema and validation.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// View an agent in any console surface: sidebar, roster, topology,
/// timeline frames, identity status, inspection, and event streams.
pub const ACTION_AGENT_VIEW: &str = "agent.view";
/// Send a message to an agent (console send / chat).
pub const ACTION_AGENT_SEND: &str = "agent.send";
/// Change an agent's console schedules: create, edit, pause, resume and
/// delete them. A schedule is a deferred send, so each change also needs
/// `agent.send`; this action lets a deployment keep some who may message an
/// agent from changing its schedules. A configuration that names no
/// schedule action grants it wherever it grants `agent.send`
/// ([`normalize_access_config_for_schedule_actions`]).
pub const ACTION_SCHEDULE_MANAGE: &str = "schedule.manage";
/// Write durable identity-scoped memory records for future agent context.
pub const ACTION_AGENT_MEMORY_WRITE: &str = "agent.memory.write";
/// Delete durable identity-scoped memory records.
pub const ACTION_AGENT_MEMORY_DELETE: &str = "agent.memory.delete";
/// Read identity-scoped memory: the recall/manifest RPCs and every console
/// Memory-panel read (§10.3). Realm-scoped reads ride an *unscoped*
/// `agent.memory.read` grant (a rule with no resource selector).
pub const ACTION_AGENT_MEMORY_READ: &str = "agent.memory.read";
/// Read operator-scoped memory records (§10.3): cross-mob personal facts
/// about the operator, more sensitive than any other scope. Never implied
/// by an unscoped `agent.memory.read` grant and never granted by the
/// migration compat rewrite — always an explicit rule.
pub const ACTION_OPERATOR_MEMORY_READ: &str = "operator.memory.read";
/// Read another person's operator-scoped memory. `operator.memory.read`
/// reads the caller's own operator scope only; reading anyone else's needs
/// this action on top. Admins hold it, as they hold every action.
pub const ACTION_OPERATOR_MEMORY_READ_ANY: &str = "operator.memory.read_any";
/// Administrative memory operations: the purge of a retired record's
/// content (`meta/agent_memory/purge`), on the identity for an identity's
/// record and unscoped for a record of a shared scope. Imports, re-keying
/// and floor overrides map to no console RPC yet.
pub const ACTION_AGENT_MEMORY_ADMIN: &str = "agent.memory.admin";
/// Read mob-scoped memory records in the console Memory panel.
pub const ACTION_MOB_MEMORY_READ: &str = "mob.memory.read";
/// Propose a record into mob scope (`propose` surfaces).
pub const ACTION_MOB_MEMORY_PROPOSE: &str = "mob.memory.propose";
/// Commit records directly into mob scope. Reserved for a future direct
/// commit RPC — steward promotions ride the gating flow (`gating.decide`),
/// not this action, so nothing maps to it yet.
pub const ACTION_MOB_MEMORY_COMMIT: &str = "mob.memory.commit";
/// Retire a mob-scoped memory record (`meta/agent_memory/forget_in_scope`).
/// It names no agent: a rule grants it for the console as a whole.
pub const ACTION_MOB_MEMORY_DELETE: &str = "mob.memory.delete";
/// Read the quarantine queue and its verdict surfaces (§10.3).
pub const ACTION_MEMORY_QUARANTINE_REVIEW: &str = "memory.quarantine.review";
/// Create new members: ensure/spawn/fork helpers, run flows.
pub const ACTION_AGENT_SPAWN: &str = "agent.spawn";
/// Respawn an existing agent.
pub const ACTION_AGENT_RESPAWN: &str = "agent.respawn";
/// Retire / force-cancel / delete an agent.
pub const ACTION_AGENT_RETIRE: &str = "agent.retire";
/// Reset an agent's durable state.
pub const ACTION_AGENT_RESET: &str = "agent.reset";
/// Issue and revoke an agent's scoped tool grants
/// (`meta/tool_grants/grant` and `meta/tool_grants/revoke`). Reading them
/// (`list`, `audit`) rides `agent.view`.
pub const ACTION_AGENT_TOOL_GRANTS_MANAGE: &str = "agent.tool_grants.manage";
/// Add single tools to an agent's record beyond what its profile gives.
///
/// A tool is a unit of this action, and a rule names a unit in its action
/// entry: `agent.tools.assign:<tool name>`. An allow rule gives a caller a
/// tool only by such an entry that names that tool; the bare action, and a
/// wildcard that covers it (`agent.*`, `*`), give no tool. A deny rule
/// that names the bare action, or covers it by a wildcard, denies every
/// tool; one with `agent.tools.assign:<tool name>` denies that tool. A
/// subject the configuration lists in `admins` holds every tool the host
/// makes available. See `AccessControlConfig::for_tool_unit`.
pub const ACTION_AGENT_TOOLS_ASSIGN: &str = "agent.tools.assign";

/// The tool a rule's action entry names as a unit of
/// [`ACTION_AGENT_TOOLS_ASSIGN`] (`agent.tools.assign:<tool name>`);
/// `None` for any other entry, and for one that names no tool: an empty
/// name, a name with space at either end, a name of space alone. A name is
/// compared as written, so an entry that pads it would name no tool, and a
/// deny of it would read as a deny and deny nothing: such an entry is no
/// known action and the configuration that holds it is refused
/// ([`validate_access_config`]).
pub(crate) fn tool_unit_of(entry: &str) -> Option<&str> {
    entry
        .strip_prefix(ACTION_AGENT_TOOLS_ASSIGN)?
        .strip_prefix(':')
        .filter(|unit| !unit.is_empty() && unit.trim() == *unit)
}
/// Create long-term agents (`meta/identity/create`). It names no agent: a
/// rule grants it for the console as a whole. Which profiles a caller may
/// create agents of, and under which outcome, is the host's identity
/// policy; this action only opens the method to the caller.
pub const ACTION_AGENT_IDENTITY_CREATE: &str = "agent.identity.create";
/// Change a long-term agent: update, archive and unarchive it, and release
/// it from configuration (`meta/identity/update`, `archive`, `unarchive`,
/// `adopt`), on the agent the request names. Reading agents (`list`, `get`,
/// `directory`, `operation`) rides `agent.view`.
pub const ACTION_AGENT_IDENTITY_MANAGE: &str = "agent.identity.manage";
/// Remove a long-term agent for good (`meta/identity/remove`), on the agent
/// the request names. Kept apart from `agent.identity.manage` because a
/// removal is permanent: the name is never available again.
pub const ACTION_AGENT_IDENTITY_REMOVE: &str = "agent.identity.remove";
/// Read gating queues and audit history.
pub const ACTION_GATING_VIEW: &str = "gating.view";
/// Decide pending gating approvals.
pub const ACTION_GATING_DECIDE: &str = "gating.decide";
/// Read durable decisions on the console: the list, one decision and its
/// rendering. It never widens what a caller sees of a decision: that is the
/// decision kind's rule ([`crate::durable_decisions`]), applied whatever the
/// rules say.
pub const ACTION_DECISIONS_VIEW: &str = "decisions.view";
/// Decide durable decisions on the console. Reserved: no console route
/// decides yet.
pub const ACTION_DECISIONS_DECIDE: &str = "decisions.decide";
/// Administer durable decisions on the console: read every decision whole
/// while access control is enforced, and withdraw a decision as the host.
pub const ACTION_DECISIONS_ADMIN: &str = "decisions.admin";
/// Read WorkGraph state: snapshots, items, attention bindings, events.
pub const ACTION_WORKGRAPH_VIEW: &str = "workgraph.view";
/// Mutate WorkGraph state: goals, item lifecycle, attention operations.
pub const ACTION_WORKGRAPH_MANAGE: &str = "workgraph.manage";
/// Subscribe to whole-mob event surfaces (raw mob/structural event streams).
pub const ACTION_MOB_OBSERVE: &str = "mob.observe";
/// Operate runtime plumbing: routing tables, labels, wiring, reconcile.
pub const ACTION_RUNTIME_ADMIN: &str = "runtime.admin";
/// Inspect topology for an agent. Query results require this and
/// `agent.view` on every visible endpoint.
pub const ACTION_TOPOLOGY_VIEW: &str = "topology.view";
/// Read durable topology mutation audit records, including actor/principal
/// attribution. Kept separate from topology.view because operator identity is
/// more sensitive than graph shape.
pub const ACTION_TOPOLOGY_AUDIT: &str = "topology.audit";
/// Add a desired peer edge. Evaluated independently against both endpoints.
pub const ACTION_TOPOLOGY_CONNECT: &str = "topology.connect";
/// Suppress and remove a peer edge. Evaluated against both endpoints.
pub const ACTION_TOPOLOGY_DISCONNECT: &str = "topology.disconnect";
/// Remove a suppression and repair the desired edge. Kept distinct from
/// connect so deployments can gate restoration more tightly.
pub const ACTION_TOPOLOGY_RECONNECT: &str = "topology.reconnect";
/// Submit more than one explicit topology operation in one transaction.
pub const ACTION_TOPOLOGY_BULK: &str = "topology.bulk";
/// Mutate an edge spanning two authorities through the explicit same-process
/// bilateral host coordinator. Authority-local RPC never advertises or
/// accepts this operation.
pub const ACTION_TOPOLOGY_CROSS_AUTHORITY: &str = "topology.cross_authority";
/// Author mobpacks in the Flow Editor: drafts, authoring operations,
/// validation, source rendering, export/import, and authoring catalogs.
pub const ACTION_MOBPACK_AUTHOR: &str = "mobpack.author";
/// Execute a mobpack deploy on the host (`rkat mob run`).
pub const ACTION_MOBPACK_DEPLOY: &str = "mobpack.deploy";
/// Read the console audit log (`meta/console/audit`): who made each console
/// change, when, and how it ended. Kept apart from `access.admin` so a
/// reviewer can read the log without editing access.
pub const ACTION_AUDIT_VIEW: &str = "audit.view";
/// Read and mutate the access-control configuration itself.
pub const ACTION_ACCESS_ADMIN: &str = "access.admin";

/// The console label that makes a member private to one person: its value is
/// that person's private-owner key, the opaque caller scope
/// `meta/console/whoami` reports to a signed-in person (`caller_scope`).
///
/// A member whose console labels, or the labels of any link of its lineage
/// (its spawners, a side chat's source), carry a non-blank value is visible
/// to that person and to the access admins (`admins`) only, for every agent
/// action, whether or not an access configuration is installed or enabled.
/// Every other caller is answered as for an unknown member. Only Meta writes
/// it on a roster: on a side chat at fork, and on every member a private
/// member's own turn spawns or a fork of it seats, which gets its owner; or
/// the host declares it. Every caller label path refuses it
/// (`crate::member_comms_id::RESERVED_AUTHORITY_LABELS`), so the label on a
/// member's own roster row is its owner, after the member that passed it
/// on retired too.
pub const PRIVATE_TO_LABEL: &str = "console.private_to";

/// The private-owner key `labels` name: the non-blank [`PRIVATE_TO_LABEL`].
pub(crate) fn private_owner(labels: &BTreeMap<String, String>) -> Option<&str> {
    labels
        .get(PRIVATE_TO_LABEL)
        .map(|owner| owner.trim())
        .filter(|owner| !owner.is_empty())
}

/// Whether an agent whose labels are `labels` is private to a person other
/// than the reader whose private-owner key is `reader`: the one comparison
/// of the private-owner rule, for a caller's view and for a subscriber
/// alike. An agent private to no one is private to no other person, and a
/// reader with no key is no agent's person.
pub(crate) fn private_to_another(labels: &BTreeMap<String, String>, reader: Option<&str>) -> bool {
    private_owner(labels).is_some_and(|owner| reader != Some(owner))
}

/// The private owner of a member whose retirement the memory store recorded
/// as private when no record names the person it was private to (it ended
/// before this process read who its members belong to): a key no caller's
/// scope equals, so it is hidden from everyone but the access admins.
pub(crate) const UNKNOWN_PRIVATE_OWNER: &str = "console-caller:v1:unknown";

/// The private owner the console gives a member of a mob whose creation
/// record leaves its owner undecided, when the member has no owner of its
/// own (`crate::private_owners::withhold_from_all_but_admins`): a key no
/// caller's scope equals. While access control is on, such a member is
/// hidden from everyone but the access admins, as one private to
/// [`UNKNOWN_PRIVATE_OWNER`] is. While it is off, the member is shown to the
/// anonymous caller of a console with no sign-in, who is its operator, and
/// to no signed-in caller: a console with sign-in and no access
/// configuration names no admin and keeps what is private per person.
pub(crate) const UNDECIDED_PRIVATE_OWNER: &str = "console-caller:v1:undecided";

/// The full action vocabulary, in display order.
pub const ACCESS_ACTIONS: &[&str] = &[
    #[cfg(feature = "extension-state")]
    "extension.read",
    #[cfg(feature = "extension-state")]
    "extension.edit",
    #[cfg(feature = "extension-state")]
    "extension.manage",
    ACTION_AGENT_VIEW,
    ACTION_AGENT_SEND,
    ACTION_SCHEDULE_MANAGE,
    ACTION_AGENT_MEMORY_WRITE,
    ACTION_AGENT_MEMORY_DELETE,
    ACTION_AGENT_MEMORY_READ,
    ACTION_AGENT_MEMORY_ADMIN,
    ACTION_OPERATOR_MEMORY_READ,
    ACTION_OPERATOR_MEMORY_READ_ANY,
    ACTION_MOB_MEMORY_READ,
    ACTION_MOB_MEMORY_PROPOSE,
    ACTION_MOB_MEMORY_COMMIT,
    ACTION_MOB_MEMORY_DELETE,
    ACTION_MEMORY_QUARANTINE_REVIEW,
    ACTION_AGENT_SPAWN,
    ACTION_AGENT_RESPAWN,
    ACTION_AGENT_RETIRE,
    ACTION_AGENT_RESET,
    ACTION_AGENT_TOOL_GRANTS_MANAGE,
    ACTION_AGENT_TOOLS_ASSIGN,
    ACTION_AGENT_IDENTITY_CREATE,
    ACTION_AGENT_IDENTITY_MANAGE,
    ACTION_AGENT_IDENTITY_REMOVE,
    ACTION_GATING_VIEW,
    ACTION_GATING_DECIDE,
    ACTION_DECISIONS_VIEW,
    ACTION_DECISIONS_DECIDE,
    ACTION_DECISIONS_ADMIN,
    ACTION_WORKGRAPH_VIEW,
    ACTION_WORKGRAPH_MANAGE,
    ACTION_MOB_OBSERVE,
    ACTION_RUNTIME_ADMIN,
    ACTION_TOPOLOGY_VIEW,
    ACTION_TOPOLOGY_AUDIT,
    ACTION_TOPOLOGY_CONNECT,
    ACTION_TOPOLOGY_DISCONNECT,
    ACTION_TOPOLOGY_RECONNECT,
    ACTION_TOPOLOGY_BULK,
    ACTION_TOPOLOGY_CROSS_AUTHORITY,
    ACTION_MOBPACK_AUTHOR,
    ACTION_MOBPACK_DEPLOY,
    ACTION_AUDIT_VIEW,
    ACTION_ACCESS_ADMIN,
];

/// Root access-control configuration. Serializable as TOML
/// (`config/access.toml`) and JSON (RPC admin surface).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessControlConfig {
    /// Master switch. When `false` the controller is a transparent no-op
    /// and every surface behaves exactly as if no access control existed.
    #[serde(default)]
    pub enabled: bool,
    /// Subjects with unconditional full access, including the right to
    /// edit this configuration. Must be non-empty while `enabled` is true
    /// so a bad rule set can never lock every administrator out.
    #[serde(default)]
    pub admins: Vec<String>,
    /// Named groups of subjects. Group membership is the per-user live
    /// configuration surface: assigning a subject to a group immediately
    /// changes what every rule referencing that group grants them.
    #[serde(default)]
    pub groups: BTreeMap<String, AccessGroup>,
    /// Attribute rules, evaluated as a set (order is irrelevant;
    /// deny-overrides-allow).
    #[serde(default)]
    pub rules: Vec<AccessRule>,
    /// Approver identities and who holds them. Keys are the approver ids a
    /// gating request can name in `requested_approver` (for example
    /// `person:alice` or `role:release-manager`). Holders are read from the
    /// live configuration when a decision is made, so removing a holder, or
    /// a subject from a holding group, revokes the identity immediately.
    /// Several principals may hold one id (a shared role).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub approvers: BTreeMap<String, AccessApprover>,
}

/// Who holds one approver identity: listed subjects and members of listed
/// groups, the people a declared decision ingress attests, the stdio
/// operator, and people whose identities span ingresses.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessApprover {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subjects: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    /// Holders as a declared decision ingress attests them
    /// (`{ ingress = "chat", subject = "U123" }`), and the stdio operator,
    /// the built-in ingress `operator` with no subject.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ingress_subjects: Vec<AccessIngressSubject>,
    /// One entry per person, within this binding. The entry links the stdio
    /// operator and the declared-ingress identities it lists as one person:
    /// a decision one of them requested is that person's own, and none of
    /// them may approve it. Its Console `subjects` make the person a holder
    /// for Console reads and the gating decide; a request made from the
    /// Console is not matched to the person, since the Console decides no
    /// durable decision. Linking is per binding: a person is linked only in
    /// the bindings whose entries list it, so link a person in every binding
    /// it holds. An identity appears in at most one entry of a binding.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<AccessApproverPerson>,
}

/// The built-in ingress name of the stdio operator in an approver's
/// `ingress_subjects`.
pub const OPERATOR_INGRESS: &str = "operator";

/// One identity a decision ingress attests: the ingress's name and the
/// subject it attests, or the built-in `operator` ingress, which names no
/// subject (one operator per gateway).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessIngressSubject {
    pub ingress: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
}

/// One person in an approver's `people`: the Console subjects and the
/// ingress identities, the stdio operator among them, that are this one
/// person within the binding.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessApproverPerson {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subjects: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ingress_subjects: Vec<AccessIngressSubject>,
}

impl AccessApprover {
    /// Whether anything holds the approver id.
    fn has_holders(&self) -> bool {
        self.subjects
            .iter()
            .any(|subject| !subject.trim().is_empty())
            || !self.groups.is_empty()
            || !self.ingress_subjects.is_empty()
            || self.people.iter().any(AccessApproverPerson::names_anyone)
    }

    /// Every ingress identity the approver id lists, directly or in a
    /// person.
    pub(crate) fn all_ingress_subjects(&self) -> impl Iterator<Item = &AccessIngressSubject> {
        self.ingress_subjects.iter().chain(
            self.people
                .iter()
                .flat_map(|person| person.ingress_subjects.iter()),
        )
    }
}

impl AccessApproverPerson {
    fn names_anyone(&self) -> bool {
        !self.subjects.is_empty() || !self.ingress_subjects.is_empty()
    }
}

/// Whether `name` is an ingress name: 1 to 64 of `a-z`, `0-9`, `.`, `_`
/// and `-`.
pub(crate) fn is_ingress_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
}

/// Refuse an approver map that names an ingress outside `declared`, the
/// decision ingresses a launch declares. The built-in `operator` is always
/// known.
///
/// # Errors
/// [`AccessConfigError::UnknownIngress`] for the first such ingress.
pub(crate) fn check_declared_ingresses(
    config: &AccessControlConfig,
    declared: &std::collections::BTreeSet<String>,
) -> Result<(), AccessConfigError> {
    for (approver, holders) in &config.approvers {
        for identity in holders.all_ingress_subjects() {
            if identity.ingress != OPERATOR_INGRESS && !declared.contains(&identity.ingress) {
                return Err(AccessConfigError::UnknownIngress {
                    approver: approver.clone(),
                    ingress: identity.ingress.clone(),
                });
            }
        }
    }
    Ok(())
}

/// A named set of subjects.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessGroup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub members: Vec<String>,
}

/// Allow or deny.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccessEffect {
    #[default]
    Allow,
    Deny,
}

/// One attribute rule.
///
/// Dimension semantics:
/// - `subjects` / `groups`: the rule applies to a principal when its
///   subject is listed in `subjects` (or `subjects` contains `"*"`), or it
///   belongs to any listed group. When both lists are empty the rule
///   applies to every principal, including unauthenticated ones.
/// - `actions`: required, non-empty. Entries are exact action names,
///   `"prefix.*"` wildcards, or `"*"`.
/// - `agents` / `roles` / `match_labels`: resource selectors. Each
///   specified selector must match (logical AND across dimensions); within
///   `agents` and `roles` any listed value matches (logical OR), and
///   `"*"` matches every value. Empty selectors leave that dimension
///   unconstrained. A rule with all three
///   empty matches every resource, including action checks that have no
///   resource at all (e.g. `gating.decide`).
/// - `mobs`: which of the host's mobs the rule's agents are members of.
///   Without it an allow rule is the default mob's (the mob the launch
///   names): it matches no agent of any other mob, so a configuration
///   written for one mob grants nothing in another. A deny rule without it
///   matches an agent of every mob, so a deny never stops applying because
///   another mob appears. With it the rule matches an agent of a listed mob
///   (by mob id), and `"*"` lists every mob of the host, the default mob
///   included. An entry that is no mob's id selects no mob. A rule with
///   `mobs` constrains its resource, so it matches no check without one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessRule {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub effect: AccessEffect,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subjects: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    pub actions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub match_labels: BTreeMap<String, String>,
    /// The mobs whose members the rule selects. Empty: the default mob's
    /// for an allow, every mob's for a deny.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mobs: Vec<String>,
}

impl AccessControlConfig {
    /// This configuration as a check of the single tool `unit` reads it
    /// ([`ACTION_AGENT_TOOLS_ASSIGN`]): its rules as rules about the bare
    /// action, so the ordinary evaluation (subjects, groups, resource
    /// selectors, mobs, deny over allow) decides the unit. A deny rule is
    /// kept when it names the bare action, covers it by a wildcard, or
    /// names this unit. An allow rule is kept only when an entry of it
    /// names this unit: the bare action and every wildcard give no tool.
    pub(crate) fn for_tool_unit(&self, unit: &str) -> Self {
        let names_unit = |rule: &AccessRule| {
            rule.actions
                .iter()
                .any(|entry| tool_unit_of(entry) == Some(unit))
        };
        let rules =
            self.rules
                .iter()
                .filter(|rule| match rule.effect {
                    AccessEffect::Allow => names_unit(rule),
                    AccessEffect::Deny => {
                        names_unit(rule)
                            || rule.actions.iter().any(|entry| {
                                action_pattern_matches(entry, ACTION_AGENT_TOOLS_ASSIGN)
                            })
                    }
                })
                .map(|rule| AccessRule {
                    actions: vec![ACTION_AGENT_TOOLS_ASSIGN.to_owned()],
                    ..rule.clone()
                })
                .collect();
        Self {
            rules,
            ..self.clone()
        }
    }
}

impl AccessRule {
    /// True when the rule constrains the resource in any way.
    pub fn has_resource_selector(&self) -> bool {
        !self.agents.is_empty()
            || !self.roles.is_empty()
            || !self.match_labels.is_empty()
            || !self.mobs.is_empty()
    }

    /// Whether the rule selects the members of the mob `mob`. A rule that
    /// names no mobs: an allow selects the default mob's members, a deny
    /// the members of every mob. A rule that names mobs: the mobs it lists
    /// by id, or every mob with `"*"`.
    pub(crate) fn selects_mob(&self, mob: &super::engine::AccessResourceMob<'_>) -> bool {
        if self.mobs.is_empty() {
            // A deny holds in every mob of the host, so it never stops
            // applying because another mob appears. An allow grants in
            // the default mob only.
            return matches!(self.effect, AccessEffect::Deny) || mob.is_default();
        }
        match mob.id() {
            Some(mob_id) => self
                .mobs
                .iter()
                .any(|candidate| candidate == "*" || candidate == mob_id),
            // The default mob of a host that does not know its id: the
            // rule cannot be told to name it or not, so an allow grants
            // nothing there and a deny holds.
            None => {
                matches!(self.effect, AccessEffect::Deny)
                    || self.mobs.iter().any(|candidate| candidate == "*")
            }
        }
    }
}

/// Validation failure for an [`AccessControlConfig`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessConfigError {
    EnabledWithoutAdmins,
    EmptyRuleId,
    DuplicateRuleId(String),
    EmptyActions(String),
    UnknownAction {
        rule: String,
        action: String,
    },
    UnknownGroup {
        rule: String,
        group: String,
    },
    EmptyApproverId,
    ApproverWithoutHolders(String),
    UnknownApproverGroup {
        approver: String,
        group: String,
    },
    UnknownRule(String),
    Parse(String),
    Io(String),
    RevisionExhausted,
    PaddedApproverId(String),
    /// An approver's ingress identity names something that is not an
    /// ingress name.
    InvalidIngressName {
        approver: String,
        ingress: String,
    },
    /// An approver lists the stdio operator with a subject: one operator per
    /// gateway, so it names none.
    OperatorIngressWithSubject {
        approver: String,
    },
    /// An approver's ingress identity names no subject, or an empty or
    /// padded one.
    InvalidIngressSubject {
        approver: String,
        ingress: String,
    },
    /// An approver's `people` entry names no identity.
    ApproverPersonWithoutIdentity {
        approver: String,
    },
    /// An approver's ingress identity names an ingress the launch does not
    /// declare (`runtime_options.decisions`).
    UnknownIngress {
        approver: String,
        ingress: String,
    },
    /// One identity (a Console subject, the stdio operator or an ingress
    /// subject) is listed in two `people` entries of one approver: each
    /// entry is one person.
    DuplicatePersonIdentity {
        approver: String,
        identity: String,
    },
}

impl AccessConfigError {
    /// A stable name for the failure. The Console's refusal of an invalid
    /// configuration reports it as the flat token `data.reason`, beside
    /// `data.detail`, the text that says what is at fault.
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::EnabledWithoutAdmins => "enabled_without_admins",
            Self::EmptyRuleId => "empty_rule_id",
            Self::DuplicateRuleId(_) => "duplicate_rule_id",
            Self::EmptyActions(_) => "empty_actions",
            Self::UnknownAction { .. } => "unknown_action",
            Self::UnknownGroup { .. } => "unknown_group",
            Self::EmptyApproverId => "empty_approver_id",
            Self::PaddedApproverId(_) => "padded_approver_id",
            Self::ApproverWithoutHolders(_) => "approver_without_holders",
            Self::UnknownApproverGroup { .. } => "unknown_approver_group",
            Self::UnknownRule(_) => "unknown_rule",
            Self::Parse(_) => "invalid_toml",
            Self::Io(_) => "io",
            Self::RevisionExhausted => "revision_exhausted",
            Self::InvalidIngressName { .. } => "invalid_ingress_name",
            Self::OperatorIngressWithSubject { .. } => "operator_ingress_with_subject",
            Self::InvalidIngressSubject { .. } => "invalid_ingress_subject",
            Self::ApproverPersonWithoutIdentity { .. } => "approver_person_without_identity",
            Self::UnknownIngress { .. } => "unknown_ingress",
            Self::DuplicatePersonIdentity { .. } => "duplicate_person_identity",
        }
    }
}

impl std::fmt::Display for AccessConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EnabledWithoutAdmins => write!(
                f,
                "access control cannot be enabled without at least one admin subject"
            ),
            Self::EmptyRuleId => write!(f, "access rule id must not be empty"),
            Self::EmptyApproverId => write!(f, "approver id must not be empty"),
            Self::PaddedApproverId(id) => write!(
                f,
                "approver {id:?}: id must not have leading or trailing whitespace"
            ),
            Self::ApproverWithoutHolders(id) => {
                write!(
                    f,
                    "approver {id}: at least one subject or group must hold it"
                )
            }
            Self::UnknownApproverGroup { approver, group } => {
                write!(f, "approver {approver}: unknown group {group:?}")
            }
            Self::DuplicateRuleId(id) => write!(f, "duplicate access rule id: {id}"),
            Self::EmptyActions(id) => write!(f, "access rule {id}: actions must not be empty"),
            Self::UnknownAction { rule, action } => {
                write!(f, "access rule {rule}: unknown action {action:?}")
            }
            Self::UnknownGroup { rule, group } => {
                write!(f, "access rule {rule}: unknown group {group:?}")
            }
            Self::UnknownRule(id) => write!(f, "unknown access rule id: {id}"),
            Self::Parse(message) => write!(f, "access config could not be parsed: {message}"),
            Self::Io(message) => write!(f, "access config io error: {message}"),
            Self::RevisionExhausted => write!(f, "access configuration revision exhausted"),
            Self::InvalidIngressName { approver, ingress } => write!(
                f,
                "approver {approver:?}: {ingress:?} is not an ingress name (1 to 64 of a-z, \
                 0-9, '.', '_' and '-')"
            ),
            Self::OperatorIngressWithSubject { approver } => write!(
                f,
                "approver {approver:?}: the operator ingress names no subject (one operator \
                 per gateway)"
            ),
            Self::InvalidIngressSubject { approver, ingress } => write!(
                f,
                "approver {approver:?}: ingress {ingress:?} needs a subject that is not empty \
                 and has no leading or trailing whitespace"
            ),
            Self::ApproverPersonWithoutIdentity { approver } => {
                write!(f, "approver {approver:?}: a people entry names no identity")
            }
            Self::UnknownIngress { approver, ingress } => write!(
                f,
                "approver {approver:?}: unknown ingress {ingress:?} (declare it in \
                 runtime_options.decisions)"
            ),
            Self::DuplicatePersonIdentity { approver, identity } => write!(
                f,
                "approver {approver:?}: {identity} is listed in two people entries (each entry \
                 is one person)"
            ),
        }
    }
}

impl std::error::Error for AccessConfigError {}

fn action_pattern_is_known(pattern: &str) -> bool {
    if pattern == "*" || tool_unit_of(pattern).is_some() {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix(".*") {
        return ACCESS_ACTIONS.iter().any(|action| {
            action
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('.'))
        });
    }
    ACCESS_ACTIONS.contains(&pattern)
}

/// Whether a rule action pattern (`*`, `prefix.*`, or an exact name)
/// matches a concrete action. Single source of truth for pattern
/// semantics, shared with rule evaluation.
pub(crate) fn action_pattern_matches(pattern: &str, action: &str) -> bool {
    if pattern == "*" || pattern == action {
        return true;
    }
    pattern.strip_suffix(".*").is_some_and(|prefix| {
        action
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('.'))
    })
}

/// True when the pattern explicitly references the memory action family —
/// one of its dot-separated segments (with a trailing `.*` stripped) is
/// `memory`. Broad wildcards (`*`, `agent.*`) do NOT count: they already
/// match the memory actions through ordinary pattern semantics and need no
/// compat handling.
fn pattern_mentions_memory(pattern: &str) -> bool {
    pattern
        .strip_suffix(".*")
        .unwrap_or(pattern)
        .split('.')
        .any(|segment| segment == "memory")
}

/// §10.3 migration compat: configs written before the per-scope memory read
/// actions existed keep working.
///
/// A config that mentions **no** memory action in any rule (neither the
/// pre-existing `agent.memory.write`/`delete` nor any of the new read
/// actions) is treated as memory-naive: every rule matching `agent.view`
/// is extended to also cover `agent.memory.read`, for allow *and* deny
/// rules alike, so "read rides view" exactly reproduces the pre-migration
/// recall behavior (deny-overrides included). A config that mentions any
/// memory action anywhere is taken literally and left untouched.
///
/// The extension is materialized into the rule list (and therefore into the
/// persisted TOML on the next admin save), which also makes the rewrite
/// self-limiting: a normalized config mentions `agent.memory.read` and is
/// never rewritten again. Returns `true` when anything changed; callers log
/// the recommendation to write explicit memory rules.
pub fn normalize_access_config_for_memory_actions(config: &mut AccessControlConfig) -> bool {
    let changed = extend_rules_unless_family_named(
        config,
        pattern_mentions_memory,
        ACTION_AGENT_VIEW,
        ACTION_AGENT_MEMORY_READ,
    );
    if changed {
        tracing::warn!(
            target: "meta::access",
            "access config predates memory read actions; granting agent.memory.read wherever \
             agent.view is granted (write explicit agent.memory.read / mob.memory.read / \
             memory.quarantine.review rules to silence this)"
        );
    }
    changed
}

/// True when the pattern explicitly references the schedule action family:
/// one of its dot-separated segments (with a trailing `.*` stripped) is
/// `schedule`. Broad wildcards (`*`) already match `schedule.manage` and do
/// not count.
fn pattern_mentions_schedule(pattern: &str) -> bool {
    pattern
        .strip_suffix(".*")
        .unwrap_or(pattern)
        .split('.')
        .any(|segment| segment == "schedule")
}

/// Migration compat for [`ACTION_SCHEDULE_MANAGE`]: configurations written
/// before it existed keep working.
///
/// Console schedule writes used to need only `agent.send`. A configuration
/// that mentions **no** schedule action in any rule gets `schedule.manage`
/// on every rule matching `agent.send`, allow and deny rules alike, so
/// "manage rides send" reproduces what its rules allowed before. A
/// configuration that mentions a schedule action anywhere is taken
/// literally. Like [`normalize_access_config_for_memory_actions`], the
/// extension is materialized into the rule list, reaches the persisted TOML
/// on the next admin save, and never rewrites a normalized configuration
/// again. Returns `true` when anything changed.
pub fn normalize_access_config_for_schedule_actions(config: &mut AccessControlConfig) -> bool {
    let changed = extend_rules_unless_family_named(
        config,
        pattern_mentions_schedule,
        ACTION_AGENT_SEND,
        ACTION_SCHEDULE_MANAGE,
    );
    if changed {
        tracing::warn!(
            target: "meta::access",
            "access config predates schedule.manage; granting it wherever agent.send is granted \
             (write explicit schedule.manage rules to silence this)"
        );
    }
    changed
}

/// Extend every rule that matches `carrier` to also cover `action`, allow and
/// deny rules alike, unless some rule already names an action of the family
/// `names_family` recognizes. Returns `true` when anything changed.
fn extend_rules_unless_family_named(
    config: &mut AccessControlConfig,
    names_family: fn(&str) -> bool,
    carrier: &str,
    action: &str,
) -> bool {
    let named = config
        .rules
        .iter()
        .flat_map(|rule| rule.actions.iter())
        .any(|pattern| names_family(pattern));
    if named {
        return false;
    }
    let mut changed = false;
    for rule in &mut config.rules {
        let carries = rule
            .actions
            .iter()
            .any(|pattern| action_pattern_matches(pattern, carrier));
        let covers = rule
            .actions
            .iter()
            .any(|pattern| action_pattern_matches(pattern, action));
        if carries && !covers {
            rule.actions.push(action.to_string());
            changed = true;
        }
    }
    changed
}

/// Validate a configuration before accepting it.
///
/// Enforces the anti-lockout invariant (enabled implies admins), unique
/// non-empty rule ids, a non-empty known action list per rule, and that
/// every referenced group is defined.
pub fn validate_access_config(config: &AccessControlConfig) -> Result<(), AccessConfigError> {
    if config.enabled && config.admins.iter().all(|admin| admin.trim().is_empty()) {
        return Err(AccessConfigError::EnabledWithoutAdmins);
    }
    let mut seen_ids = std::collections::BTreeSet::new();
    for rule in &config.rules {
        if rule.id.trim().is_empty() {
            return Err(AccessConfigError::EmptyRuleId);
        }
        if !seen_ids.insert(rule.id.as_str()) {
            return Err(AccessConfigError::DuplicateRuleId(rule.id.clone()));
        }
        if rule.actions.is_empty() {
            return Err(AccessConfigError::EmptyActions(rule.id.clone()));
        }
        for action in &rule.actions {
            if !action_pattern_is_known(action) {
                return Err(AccessConfigError::UnknownAction {
                    rule: rule.id.clone(),
                    action: action.clone(),
                });
            }
        }
        for group in &rule.groups {
            if !config.groups.contains_key(group) {
                return Err(AccessConfigError::UnknownGroup {
                    rule: rule.id.clone(),
                    group: group.clone(),
                });
            }
        }
    }
    for (approver, holders) in &config.approvers {
        if approver.trim().is_empty() {
            return Err(AccessConfigError::EmptyApproverId);
        }
        if approver.trim() != approver {
            return Err(AccessConfigError::PaddedApproverId(approver.clone()));
        }
        // An empty person entry is the more precise fault than an approver
        // without holders, which it may also leave.
        if holders.people.iter().any(|person| !person.names_anyone()) {
            return Err(AccessConfigError::ApproverPersonWithoutIdentity {
                approver: approver.clone(),
            });
        }
        if !holders.has_holders() {
            return Err(AccessConfigError::ApproverWithoutHolders(approver.clone()));
        }
        for group in &holders.groups {
            if !config.groups.contains_key(group) {
                return Err(AccessConfigError::UnknownApproverGroup {
                    approver: approver.clone(),
                    group: group.clone(),
                });
            }
        }
        for identity in holders.all_ingress_subjects() {
            validate_ingress_subject(approver, identity)?;
        }
        validate_people_identities(approver, holders)?;
    }
    Ok(())
}

/// Each identity of `approver`'s `people` (a Console subject, the stdio
/// operator or an ingress subject) appears in at most one entry: an entry
/// is one person. One entry may repeat its own identity.
fn validate_people_identities(
    approver: &str,
    holders: &AccessApprover,
) -> Result<(), AccessConfigError> {
    let mut listed = std::collections::BTreeSet::new();
    for person in &holders.people {
        let identities: std::collections::BTreeSet<String> = person
            .subjects
            .iter()
            .map(|subject| format!("subject {subject:?}"))
            .chain(person.ingress_subjects.iter().map(
                |identity| match identity.subject.as_deref() {
                    None => "the operator".to_string(),
                    Some(subject) => {
                        format!("ingress {:?} subject {subject:?}", identity.ingress)
                    }
                },
            ))
            .collect();
        for identity in identities {
            if listed.contains(&identity) {
                return Err(AccessConfigError::DuplicatePersonIdentity {
                    approver: approver.to_string(),
                    identity,
                });
            }
            listed.insert(identity);
        }
    }
    Ok(())
}

/// One ingress identity of `approver`: an ingress name, and a subject
/// exactly when the ingress is not the stdio operator.
fn validate_ingress_subject(
    approver: &str,
    identity: &AccessIngressSubject,
) -> Result<(), AccessConfigError> {
    if !is_ingress_name(&identity.ingress) {
        return Err(AccessConfigError::InvalidIngressName {
            approver: approver.to_string(),
            ingress: identity.ingress.clone(),
        });
    }
    match identity.subject.as_deref() {
        Some(_) if identity.ingress == OPERATOR_INGRESS => {
            Err(AccessConfigError::OperatorIngressWithSubject {
                approver: approver.to_string(),
            })
        }
        None if identity.ingress == OPERATOR_INGRESS => Ok(()),
        Some(subject) if !subject.is_empty() && subject.trim() == subject => Ok(()),
        _ => Err(AccessConfigError::InvalidIngressSubject {
            approver: approver.to_string(),
            ingress: identity.ingress.clone(),
        }),
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;

    fn rule(id: &str, actions: &[&str]) -> AccessRule {
        AccessRule {
            id: id.to_string(),
            actions: actions.iter().map(ToString::to_string).collect(),
            ..AccessRule::default()
        }
    }

    #[test]
    fn default_config_is_disabled_and_valid() {
        let config = AccessControlConfig::default();
        assert!(!config.enabled);
        assert!(validate_access_config(&config).is_ok());
    }

    #[test]
    fn enabling_requires_admins() {
        let config = AccessControlConfig {
            enabled: true,
            ..AccessControlConfig::default()
        };
        assert_eq!(
            validate_access_config(&config),
            Err(AccessConfigError::EnabledWithoutAdmins)
        );
    }

    #[test]
    fn rules_require_known_actions() {
        let mut config = AccessControlConfig {
            admins: vec!["root@example.test".to_string()],
            rules: vec![rule(
                "r1",
                &["agent.view", "agent.memory.*", "agent.*", "*"],
            )],
            ..AccessControlConfig::default()
        };
        assert!(validate_access_config(&config).is_ok());
        config.rules.push(rule("r2", &["agent.fly"]));
        assert!(matches!(
            validate_access_config(&config),
            Err(AccessConfigError::UnknownAction { .. })
        ));
    }

    /// A rule's tool entry names its tool exactly. One whose name has space
    /// at either end, or is only space, names no tool: were it accepted, a
    /// deny of it would read as a deny and deny nothing. It is refused like
    /// any unknown action, with the entry as written.
    #[test]
    fn a_tool_entry_with_space_around_its_name_is_an_unknown_action() {
        let config_of = |entry: &str| AccessControlConfig {
            admins: vec!["root@example.test".to_string()],
            rules: vec![rule("r1", &[entry])],
            ..AccessControlConfig::default()
        };
        assert!(validate_access_config(&config_of("agent.tools.assign:apply_patch")).is_ok());
        for padded in [
            "agent.tools.assign: apply_patch",
            "agent.tools.assign:apply_patch ",
            "agent.tools.assign:\tapply_patch",
            "agent.tools.assign:apply_patch\n",
            "agent.tools.assign: ",
        ] {
            assert_eq!(
                validate_access_config(&config_of(padded)),
                Err(AccessConfigError::UnknownAction {
                    rule: "r1".to_string(),
                    action: padded.to_string(),
                }),
                "{padded:?}"
            );
        }
        let mut deny = config_of("agent.tools.assign: apply_patch");
        deny.rules[0].effect = AccessEffect::Deny;
        assert_eq!(
            validate_access_config(&deny),
            Err(AccessConfigError::UnknownAction {
                rule: "r1".to_string(),
                action: "agent.tools.assign: apply_patch".to_string(),
            })
        );
    }

    #[test]
    fn rules_reject_duplicate_ids_and_unknown_groups() {
        let mut config = AccessControlConfig {
            rules: vec![rule("r1", &["agent.view"]), rule("r1", &["agent.send"])],
            ..AccessControlConfig::default()
        };
        assert_eq!(
            validate_access_config(&config),
            Err(AccessConfigError::DuplicateRuleId("r1".to_string()))
        );
        config.rules.pop();
        config.rules[0].groups = vec!["ops".to_string()];
        assert!(matches!(
            validate_access_config(&config),
            Err(AccessConfigError::UnknownGroup { .. })
        ));
    }

    #[test]
    fn memory_actions_validate() {
        let config = AccessControlConfig {
            admins: vec!["root@example.test".to_string()],
            rules: vec![rule(
                "r1",
                &[
                    "agent.memory.read",
                    "agent.memory.admin",
                    "operator.memory.read",
                    "mob.memory.read",
                    "mob.memory.propose",
                    "mob.memory.commit",
                    "memory.quarantine.review",
                    "mob.memory.*",
                    "memory.*",
                ],
            )],
            ..AccessControlConfig::default()
        };
        assert!(validate_access_config(&config).is_ok());
    }

    #[test]
    fn memory_naive_config_grants_read_alongside_view() {
        // Pre-migration config: view granted broadly, view denied on one
        // agent, an unrelated send rule. No memory action anywhere.
        let mut deny_view = rule("deny-secret", &["agent.view"]);
        deny_view.effect = AccessEffect::Deny;
        deny_view.agents = vec!["identity:secret".to_string()];
        let mut config = AccessControlConfig {
            enabled: true,
            admins: vec!["root@example.test".to_string()],
            rules: vec![
                rule("view-all", &["agent.view"]),
                deny_view,
                rule("send-one", &["agent.send"]),
            ],
            ..AccessControlConfig::default()
        };
        assert!(normalize_access_config_for_memory_actions(&mut config));
        let actions_of = |id: &str| {
            config
                .rules
                .iter()
                .find(|rule| rule.id == id)
                .expect("rule")
                .actions
                .clone()
        };
        assert!(actions_of("view-all").contains(&"agent.memory.read".to_string()));
        assert!(
            actions_of("deny-secret").contains(&"agent.memory.read".to_string()),
            "denies mirror too, so read cannot outlive a view deny"
        );
        assert!(!actions_of("send-one").contains(&"agent.memory.read".to_string()));
        // Idempotent: the normalized config now mentions memory.
        assert!(!normalize_access_config_for_memory_actions(&mut config));
    }

    #[test]
    fn config_mentioning_any_memory_action_is_taken_literally() {
        // The pre-existing write action counts as "mentions memory": the
        // author knew about memory actions, so the absence of read rules is
        // an explicit choice.
        let mut config = AccessControlConfig {
            enabled: true,
            admins: vec!["root@example.test".to_string()],
            rules: vec![
                rule("view-all", &["agent.view"]),
                rule("writer", &["agent.memory.write"]),
            ],
            ..AccessControlConfig::default()
        };
        assert!(!normalize_access_config_for_memory_actions(&mut config));
        assert!(
            !config.rules[0]
                .actions
                .contains(&"agent.memory.read".to_string())
        );

        // A prefix wildcard naming the family counts as a mention as well.
        let mut config = AccessControlConfig {
            rules: vec![
                rule("view-all", &["agent.view"]),
                rule("mem", &["agent.memory.*"]),
            ],
            ..AccessControlConfig::default()
        };
        assert!(!normalize_access_config_for_memory_actions(&mut config));
    }

    #[test]
    fn broad_wildcards_do_not_trigger_or_need_compat() {
        // `agent.*` already matches agent.memory.read through pattern
        // semantics, so the rule needs no rewrite; `*` likewise.
        let mut config = AccessControlConfig {
            rules: vec![rule("all-agent-verbs", &["agent.*"])],
            ..AccessControlConfig::default()
        };
        assert!(!normalize_access_config_for_memory_actions(&mut config));
        assert!(action_pattern_matches("agent.*", "agent.memory.read"));
        assert!(action_pattern_matches("*", "memory.quarantine.review"));
        assert!(!action_pattern_matches("agent.*", "mob.memory.read"));
    }

    /// A configuration that names no schedule action keeps the schedule
    /// gate it had: `schedule.manage` rides every rule that matches
    /// `agent.send`, allow and deny alike, `agent.*` included (it matches
    /// the send but not the schedule action), and the rewrite runs once.
    #[test]
    fn schedule_naive_config_grants_manage_alongside_send() {
        let mut deny_send = rule("deny-secret", &["agent.send"]);
        deny_send.effect = AccessEffect::Deny;
        deny_send.agents = vec!["identity:secret".to_string()];
        let mut config = AccessControlConfig {
            enabled: true,
            admins: vec!["root@example.test".to_string()],
            rules: vec![
                rule("send-all", &["agent.send"]),
                deny_send,
                rule("agent-verbs", &["agent.*"]),
                rule("view-one", &["agent.view"]),
                rule("everything", &["*"]),
            ],
            ..AccessControlConfig::default()
        };
        assert!(normalize_access_config_for_schedule_actions(&mut config));
        let actions_of = |id: &str| {
            config
                .rules
                .iter()
                .find(|rule| rule.id == id)
                .expect("rule")
                .actions
                .clone()
        };
        let manage = ACTION_SCHEDULE_MANAGE.to_string();
        assert!(actions_of("send-all").contains(&manage));
        assert!(
            actions_of("deny-secret").contains(&manage),
            "a send deny denies schedule changes too"
        );
        assert!(actions_of("agent-verbs").contains(&manage));
        assert!(!actions_of("view-one").contains(&manage));
        assert_eq!(actions_of("everything"), vec!["*".to_string()]);
        assert!(!normalize_access_config_for_schedule_actions(&mut config));
        assert_eq!(validate_access_config(&config), Ok(()));
    }

    /// A configuration that names a schedule action anywhere, exactly or by
    /// its family's wildcard, is taken literally.
    #[test]
    fn config_naming_a_schedule_action_is_taken_literally() {
        for named in ["schedule.manage", "schedule.*"] {
            let mut config = AccessControlConfig {
                rules: vec![
                    rule("send-all", &["agent.send"]),
                    rule("schedulers", &[named]),
                ],
                ..AccessControlConfig::default()
            };
            assert!(
                !normalize_access_config_for_schedule_actions(&mut config),
                "{named}"
            );
            assert_eq!(config.rules[0].actions, vec!["agent.send".to_string()]);
            assert_eq!(validate_access_config(&config), Ok(()), "{named}");
        }
    }

    #[test]
    fn config_round_trips_through_toml() {
        let config = AccessControlConfig {
            enabled: true,
            approvers: Default::default(),
            admins: vec!["root@example.test".to_string()],
            groups: BTreeMap::from([(
                "ops".to_string(),
                AccessGroup {
                    description: Some("Operations".to_string()),
                    members: vec!["alice@example.test".to_string()],
                },
            )]),
            rules: vec![AccessRule {
                id: "ops-see-all".to_string(),
                description: Some("ops see everything".to_string()),
                effect: AccessEffect::Allow,
                groups: vec!["ops".to_string()],
                actions: vec!["agent.view".to_string()],
                ..AccessRule::default()
            }],
        };
        let toml = toml::to_string_pretty(&config).expect("serialize");
        let parsed: AccessControlConfig = toml::from_str(&toml).expect("parse");
        assert_eq!(parsed, config);
    }

    #[test]
    fn approver_bindings_validate_ids_holders_and_groups() {
        let with = |id: &str, holders: AccessApprover| AccessControlConfig {
            approvers: BTreeMap::from([(id.to_string(), holders)]),
            ..AccessControlConfig::default()
        };
        let subject = |name: &str| AccessApprover {
            subjects: vec![name.to_string()],
            ..AccessApprover::default()
        };
        assert_eq!(
            validate_access_config(&with("person:alice", subject("alice@x"))),
            Ok(())
        );
        assert_eq!(
            validate_access_config(&with("", subject("alice@x"))),
            Err(AccessConfigError::EmptyApproverId)
        );
        assert_eq!(
            validate_access_config(&with(" person:alice", subject("alice@x"))),
            Err(AccessConfigError::PaddedApproverId(
                " person:alice".to_string()
            ))
        );
        assert_eq!(
            validate_access_config(&with("person:alice", AccessApprover::default())),
            Err(AccessConfigError::ApproverWithoutHolders(
                "person:alice".to_string()
            ))
        );
        assert_eq!(
            validate_access_config(&with(
                "role:release",
                AccessApprover {
                    groups: vec!["missing".to_string()],
                    ..AccessApprover::default()
                }
            )),
            Err(AccessConfigError::UnknownApproverGroup {
                approver: "role:release".to_string(),
                group: "missing".to_string(),
            })
        );
        let toml_text = "[approvers.\"role:release\"]\nsubjects = [\"carol@x\"]\n";
        let parsed: AccessControlConfig = toml::from_str(toml_text).expect("parse");
        assert_eq!(parsed.approvers["role:release"].subjects, vec!["carol@x"]);
    }

    /// A rule stored before rules could list mobs has no `mobs`, reads as a
    /// rule of the default mob, and is written back byte for byte: a
    /// configuration that names no mob is not rewritten.
    #[test]
    fn member_keyed_access_rule_stored_without_mobs_is_the_default_mobs() {
        let stored = r#"enabled = true
admins = ["root@example.test"]

[[rules]]
id = "ops-view"
effect = "allow"
groups = ["ops"]
actions = ["agent.view"]
agents = ["alice"]

[groups.ops]
members = ["bob@example.test"]
"#;
        let config: AccessControlConfig = toml::from_str(stored).expect("stored config parses");
        let rule = &config.rules[0];
        assert!(rule.mobs.is_empty());
        assert!(rule.selects_mob(&crate::access::AccessResourceMob::default()));
        assert!(rule.selects_mob(&crate::access::AccessResourceMob::Default(Some("launch"))));
        assert!(!rule.selects_mob(&crate::access::AccessResourceMob::Other("second")));
        let written = toml::to_string(&config).expect("config serializes");
        assert!(
            !written.contains("mobs"),
            "a rule of the default mob is written without `mobs`: {written}"
        );
        assert_eq!(
            toml::from_str::<AccessControlConfig>(&written).expect("round trip"),
            config
        );

        let with_mobs = stored.replace(
            "agents = [\"alice\"]",
            "agents = [\"alice\"]\nmobs = [\"second\"]",
        );
        let config: AccessControlConfig = toml::from_str(&with_mobs).expect("mobs parse");
        assert_eq!(config.rules[0].mobs, vec!["second".to_string()]);
        validate_access_config(&config).expect("a rule that lists a mob is valid");
        assert!(config.rules[0].has_resource_selector());
        let written = toml::to_string(&config).expect("config serializes");
        assert_eq!(
            toml::from_str::<AccessControlConfig>(&written).expect("round trip"),
            config
        );
    }
}
