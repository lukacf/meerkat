//! Console ingress types and JSON request/response structures.

use super::*;
use crate::access::{AccessController, AccessView, AgentResourceAttributes};
use crate::auth::session_fence::ConsoleSessionFences;
use crate::rpc::META_CONTRACT_VERSION;
use crate::unobserved::{UnobservedFacts, UnobservedReason};
use meerkat_authorization::publication::LocalPublicationStamp;
use meerkat_core::approval::consent::{ConsentEligibility, ConsentIneligible};

// The record's test probe runs inside an observation of a Console human.
#[cfg(test)]
use crate::auth::session_fence::FenceProbeStage;

/// Console-facing view of a single mob member.
///
/// Narrow projection of meerkat's roster enriched with cached diagnostics
/// such as the current bridge session id when the console read model has one.
/// Wire field names match the console JSON — `agent_identity`, `role`,
/// `state` — so the admin UI reads them unchanged from the live snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleMember {
    pub agent_identity: String,
    pub role: String,
    pub state: String,
    #[serde(default)]
    pub model_capabilities: ConsoleModelCapabilities,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub wired_to: Vec<String>,
    /// The member's console labels. `source_mob_id` names the mob of a
    /// member that sits in a mob other than the console's own: the gateway's
    /// walk of its mobs writes it and discards a value a roster row carries
    /// under it. A host that builds a snapshot of its own and sets
    /// `source_mob_id` on a member says the same of it: its row then offers
    /// no respawn, reset, run stop or side chat fork.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub labels: std::collections::BTreeMap<String, String>,
    /// Machine-owned liveness projection (meerkat 0.7.29+, ask 14):
    /// `{run_state, in_flight_work, last_progress_at_ms, last_progress_event,
    /// health}`. Kept as raw wire JSON — the console reads it, meta does
    /// not interpret it. `None` when the member has no snapshot (final
    /// members, or rosters over the progress projection cap).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleModelCapabilities {
    #[serde(default)]
    pub image_input: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleRestJsonRequest {
    pub method: String,
    pub path: String,
    pub auth: Option<ConsoleAccessRequest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleRestJsonResponse {
    pub status: u16,
    pub body: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleAgentLiveSnapshot {
    pub agent_id: String,
    pub member_id: String,
    pub label: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default)]
    pub model_capabilities: ConsoleModelCapabilities,
    /// Missing means activity is unavailable; explicit null means known quiet.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_response_phase"
    )]
    pub response_phase: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watched: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "alertLevel"
    )]
    pub alert_level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degraded: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "degradedReason"
    )]
    pub degraded_reason: Option<String>,
}

// The wire contract distinguishes missing (unknown), null (quiet), and a phase.
#[allow(clippy::option_option)]
fn deserialize_response_phase<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ConsoleLiveSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_id: Option<String>,
    /// Whether the mob runs, as its owner answered for this snapshot;
    /// `None` when nothing observed it (`unobserved` names it). Never
    /// defaulted: an absent answer is not a running mob.
    pub running: Option<bool>,
    pub loaded_modules: Vec<String>,
    #[serde(default)]
    pub agents: Vec<ConsoleAgentLiveSnapshot>,
    pub members: Vec<ConsoleMember>,
    pub has_mob_runtime: bool,
    /// The snapshot's facts that hold no observation
    /// ([`crate::unobserved`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unobserved: Option<UnobservedFacts>,
    /// Each listed identity's newest console activity, in milliseconds since
    /// the epoch, keyed by console identity: the console frame log's newest
    /// frame of the identity acting. Advisory: an identity without an entry
    /// has no known activity. Reading it enters no member, so it wakes none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub last_activity_ms: BTreeMap<String, u64>,
    /// Display metadata by projected member. Only emitted on the wire
    /// rows that pass access filtering, never as an independent directory.
    #[serde(skip)]
    pub(crate) presentation_groups: BTreeMap<String, String>,
    /// The id of the mob whose members the topology shows, when one mob is
    /// known: a runtime's console serves its own mob, and a shared console
    /// one registered runtime's mob. The experience carries it as
    /// `topology.live_snapshot.mob_id`, and the console names the topology's
    /// team from it. `None` names no team: a shared console over several
    /// runtimes or none, or a snapshot whose host sets none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mob_id: Option<String>,
    /// Every mob the snapshot lists: its own mob ([`Self::mob_id`]), each mob
    /// a member created, nested under that member's mob at any depth, and
    /// each mob whose record leaves its creator undecided, at the top
    /// level. A mob the host created is a mob of its own and is not among
    /// them. A mob is listed only
    /// through members the snapshot lists ([`ConsoleMob`]): one with no
    /// listed member is absent, whatever is nested under it. The experience
    /// carries the list as `topology.live_snapshot.mobs`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mobs: Vec<ConsoleMob>,
}

/// One mob a console lists ([`ConsoleLiveSnapshot::mobs`]): its own mob, a
/// mob a member created (nested under that member's mob), or a mob whose
/// record leaves its creator undecided. The mob's definition names no
/// title, so its id is its name; the
/// console puts it in words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ConsoleMob {
    pub mob_id: String,
    /// The mob it is nested under: the mob of the member that created it,
    /// or, where the reader is listed no member of that mob, the nearest mob
    /// above it the reader is listed. `None` for a top-level mob.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_mob_id: Option<String>,
    /// The console identity of the member that created the mob, while the
    /// snapshot lists that member to the reader; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_identity: Option<String>,
    pub state: ConsoleMobState,
    /// How many of the mob's members the snapshot lists.
    pub member_count: usize,
}

/// Whether a listed mob runs, as its lifecycle is observed without asking
/// its actor. Readers treat a value they do not know as [`Self::Unknown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ConsoleMobState {
    /// The mob runs.
    Running,
    /// The mob does not run: stopped, completed or failed.
    Stopped,
    /// Nothing observed whether it runs, or a state this build does not know.
    #[serde(other)]
    Unknown,
}

impl ConsoleMob {
    pub(crate) fn new(
        mob_id: String,
        parent_mob_id: Option<String>,
        host_identity: Option<String>,
        state: ConsoleMobState,
    ) -> Self {
        Self {
            mob_id,
            parent_mob_id,
            host_identity,
            state,
            member_count: 0,
        }
    }
}

impl ConsoleMobState {
    /// The state of a mob whose running is `running`, as
    /// [`ConsoleLiveSnapshot::running`] reports it.
    pub(crate) fn of_running(running: Option<bool>) -> Self {
        match running {
            Some(true) => Self::Running,
            Some(false) => Self::Stopped,
            None => Self::Unknown,
        }
    }
}

fn console_member_console_identity(member: &ConsoleMember) -> &str {
    crate::member_comms_id::durable_identity_label(&member.labels)
        .unwrap_or(member.agent_identity.as_str())
}

/// Whether `member` is a member of a mob other than the console's own: the
/// console's walk wrote its mob on it as `source_mob_id` (and discards that
/// label from a member of the console's own mob).
fn console_member_is_nested(member: &ConsoleMember) -> bool {
    member.labels.contains_key("source_mob_id")
}

/// The name a console shows for `member`: its `display_name` label, else
/// its own name. A member of a nested mob is shown under its name, never
/// under the identity that holds its mob.
pub(crate) fn console_member_display_name(member: &ConsoleMember) -> String {
    member
        .labels
        .get("display_name")
        .cloned()
        .unwrap_or_else(|| {
            crate::console_member_ref::member_name_in_mob(
                &member.agent_identity,
                member.labels.get("source_mob_id").map(String::as_str),
            )
            .to_string()
        })
}

/// Name, on the member row or topology node `entry` of `member`, the mob
/// whose door it was read on and the member it is of: `mob_id` is the
/// snapshot's own mob, `member_mob_id` the mob the member sits in
/// ([`ConsoleLiveSnapshot::member_mob_id`]) and `member_name` its name
/// there. A request names the member with these three as they stand. They
/// are the gateway's own facts of where its walk read the member, never a
/// name or a label a roster row carries.
fn name_entry_member(
    entry: &mut Value,
    live_snapshot: &ConsoleLiveSnapshot,
    member: &ConsoleMember,
) {
    if let Some(door) = live_snapshot.mob_id.as_deref() {
        entry["mob_id"] = serde_json::json!(door);
    }
    if let Some(mob_id) = live_snapshot.member_mob_id(member) {
        entry["member_mob_id"] = serde_json::json!(mob_id);
    }
    entry["member_name"] = serde_json::json!(crate::console_member_ref::member_name_in_mob(
        console_member_console_identity(member),
        member.labels.get("source_mob_id").map(String::as_str),
    ));
}

impl ConsoleLiveSnapshot {
    pub fn new(
        runtime_id: Option<String>,
        running: Option<bool>,
        loaded_modules: Vec<String>,
        agents: Vec<ConsoleAgentLiveSnapshot>,
        members: Vec<ConsoleMember>,
        has_mob_runtime: bool,
    ) -> Self {
        let mut seen = BTreeSet::new();
        let mut deduped_modules = Vec::new();
        for module_id in loaded_modules {
            if seen.insert(module_id.clone()) {
                deduped_modules.push(module_id);
            }
        }
        let mut seen_agents = BTreeSet::new();
        let mut deduped_agents = Vec::new();
        for agent in agents {
            if seen_agents.insert(agent.agent_id.clone()) {
                deduped_agents.push(agent);
            }
        }
        Self {
            runtime_id,
            running,
            loaded_modules: deduped_modules,
            agents: deduped_agents,
            members,
            has_mob_runtime,
            unobserved: running
                .is_none()
                .then(|| UnobservedFacts::new(UnobservedReason::NotObserved, &["running"])),
            last_activity_ms: BTreeMap::new(),
            presentation_groups: BTreeMap::new(),
            mob_id: None,
            mobs: Vec::new(),
        }
    }

    /// The snapshot naming the mob whose members its topology shows
    /// ([`Self::mob_id`]).
    #[must_use]
    pub(crate) fn with_mob_id(mut self, mob_id: Option<String>) -> Self {
        self.mob_id = mob_id;
        self
    }

    /// The snapshot listing `mobs` ([`Self::mobs`]), uncounted: a caller
    /// narrows them to the members the snapshot lists
    /// ([`Self::narrow_mobs`]).
    #[must_use]
    pub(crate) fn with_mobs(mut self, mobs: Vec<ConsoleMob>) -> Self {
        self.mobs = mobs;
        self
    }

    /// The mob `member` is a member of: the mob the console's walk read it
    /// from, which the walk writes on the member as `source_mob_id` (it
    /// discards any value a roster row carried under that label), else the
    /// snapshot's own mob.
    pub(crate) fn member_mob_id<'a>(&'a self, member: &'a ConsoleMember) -> Option<&'a str> {
        member
            .labels
            .get("source_mob_id")
            .map(String::as_str)
            .or(self.mob_id.as_deref())
    }

    /// Narrow the mobs, and what names their creators, to the members the
    /// snapshot lists now. Every stage that drops members runs this: the
    /// snapshot's build, the console's visibility policy and each caller's
    /// access.
    ///
    /// - A mob is kept only while the snapshot lists a member of it, and
    ///   counts those members. A mob with no listed member is dropped
    ///   whatever is nested under it: that it exists is told to no reader
    ///   who is listed none of its members.
    /// - A kept mob sits under the nearest kept mob above it, else at the
    ///   top level.
    /// - The member that created a mob is named only while the snapshot
    ///   lists that member: otherwise the mob's `host_identity` is cleared,
    ///   and so are the `delegate_host_identity` label of the mob's members
    ///   and the creator among their peers.
    pub(crate) fn narrow_mobs(&mut self) {
        let listed: BTreeSet<String> = self
            .members
            .iter()
            .map(|member| member.agent_identity.clone())
            .collect();
        for member in &mut self.members {
            if member
                .labels
                .get("delegate_host_identity")
                .is_some_and(|host| !listed.contains(host))
                && let Some(host) = member.labels.remove("delegate_host_identity")
            {
                member.wired_to.retain(|peer| *peer != host);
            }
        }
        if self.mobs.is_empty() {
            return;
        }
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for member in &self.members {
            if let Some(mob_id) = self.member_mob_id(member) {
                *counts.entry(mob_id.to_string()).or_default() += 1;
            }
        }
        let parents: BTreeMap<String, Option<String>> = self
            .mobs
            .iter()
            .map(|mob| (mob.mob_id.clone(), mob.parent_mob_id.clone()))
            .collect();
        self.mobs
            .retain(|mob| counts.get(&mob.mob_id).is_some_and(|count| *count > 0));
        for mob in &mut self.mobs {
            mob.member_count = counts.get(&mob.mob_id).copied().unwrap_or(0);
            // The nearest kept mob above it: a parent that lists no member
            // is skipped, and a parent chain that loops ends at the top.
            let mut seen = BTreeSet::from([mob.mob_id.clone()]);
            let mut parent = mob.parent_mob_id.take();
            while let Some(candidate) = parent {
                if !seen.insert(candidate.clone()) {
                    break;
                }
                if counts.get(&candidate).is_some_and(|count| *count > 0) {
                    mob.parent_mob_id = Some(candidate);
                    break;
                }
                parent = parents.get(&candidate).cloned().flatten();
            }
            if mob
                .host_identity
                .as_deref()
                .is_some_and(|host| !listed.contains(host))
            {
                mob.host_identity = None;
            }
        }
    }

    /// The snapshot with each identity's last console activity
    /// ([`Self::last_activity_ms`]).
    #[must_use]
    pub(crate) fn with_last_activity_ms(mut self, last_activity_ms: BTreeMap<String, u64>) -> Self {
        self.last_activity_ms = last_activity_ms;
        self
    }

    /// The console identities this snapshot lists: each member's console
    /// identity and each agent's identity (its member id when it has none),
    /// sorted and without repeats.
    pub(crate) fn listed_identities(&self) -> Vec<String> {
        let mut identities = BTreeSet::new();
        for member in &self.members {
            identities.insert(console_member_console_identity(member).to_string());
        }
        for agent in &self.agents {
            identities.insert(
                agent
                    .identity
                    .clone()
                    .unwrap_or_else(|| agent.member_id.clone()),
            );
        }
        identities.into_iter().collect()
    }
}

/// Applies no session fence; use the routers a [`crate::UnifiedRuntime`] builds,
/// or the `_under_session_fences` variant
/// ([`crate::runtime::validate_console_token_under_session_fences`]).
pub fn handle_console_rest_json_route(
    decisions: &RuntimeDecisionState,
    request: &ConsoleRestJsonRequest,
) -> ConsoleRestJsonResponse {
    handle_console_rest_json_route_with_snapshot(decisions, request, None)
}

/// Applies no session fence; use the routers a [`crate::UnifiedRuntime`] builds,
/// or the `_under_session_fences` variant
/// ([`crate::runtime::validate_console_token_under_session_fences`]).
pub fn handle_console_rest_json_route_with_snapshot(
    decisions: &RuntimeDecisionState,
    request: &ConsoleRestJsonRequest,
    live_snapshot: Option<&ConsoleLiveSnapshot>,
) -> ConsoleRestJsonResponse {
    handle_console_rest_json_route_with_snapshot_and_access(decisions, request, live_snapshot, None)
}

/// Access-aware variant of [`handle_console_rest_json_route_with_snapshot`].
///
/// When an [`AccessController`] is supplied and enabled, the experience
/// projection is filtered per authenticated principal: agents the caller
/// may not view disappear from every section, per-agent affordances are
/// intersected with the caller's grants, and an `access` section describing
/// the caller's standing is appended for the console UI.
///
/// Applies no session fence; use the routers a [`crate::UnifiedRuntime`] builds,
/// or the `_under_session_fences` variant
/// ([`crate::runtime::validate_console_token_under_session_fences`]).
pub fn handle_console_rest_json_route_with_snapshot_and_access(
    decisions: &RuntimeDecisionState,
    request: &ConsoleRestJsonRequest,
    live_snapshot: Option<&ConsoleLiveSnapshot>,
    access: Option<&AccessController>,
) -> ConsoleRestJsonResponse {
    handle_console_rest_json_route_with_snapshot_access_and_memory(
        decisions,
        request,
        live_snapshot,
        access,
        false,
    )
}

/// Memory-panel-aware variant: `memory_panel_available` reports whether the
/// runtime wired a Memory-panel store, so the experience can project the
/// `memory` affordance section (§9.3) the console nav gate consumes.
pub fn handle_console_rest_json_route_with_snapshot_access_and_memory(
    decisions: &RuntimeDecisionState,
    request: &ConsoleRestJsonRequest,
    live_snapshot: Option<&ConsoleLiveSnapshot>,
    access: Option<&AccessController>,
    memory_panel_available: bool,
) -> ConsoleRestJsonResponse {
    handle_console_rest_json_route_with_snapshot_access_memory_and_workgraph(
        decisions,
        request,
        live_snapshot,
        access,
        memory_panel_available,
        false,
    )
}

/// Workgraph-aware variant: `workgraph_available` reports whether the runtime
/// wired a WorkGraph service, so the experience can project the `workgraph`
/// affordance section the console consumes (`available` + ABAC-intersected
/// `can_view`/`can_manage`).
///
/// Applies no session fence; use the routers a [`crate::UnifiedRuntime`] builds,
/// or the `_under_session_fences` variant
/// ([`crate::runtime::validate_console_token_under_session_fences`]).
pub fn handle_console_rest_json_route_with_snapshot_access_memory_and_workgraph(
    decisions: &RuntimeDecisionState,
    request: &ConsoleRestJsonRequest,
    live_snapshot: Option<&ConsoleLiveSnapshot>,
    access: Option<&AccessController>,
    memory_panel_available: bool,
    workgraph_available: bool,
) -> ConsoleRestJsonResponse {
    handle_console_rest_json_route_with_pending_rows(
        decisions,
        &ConsoleSessionFences::detached(),
        request,
        live_snapshot,
        access,
        memory_panel_available,
        workgraph_available,
        &BTreeSet::new(),
    )
}

/// [`handle_console_rest_json_route_with_snapshot_access_memory_and_workgraph`]
/// under the Console's session fence record (a token issued before its
/// principal's fence is refused like an invalid one), for a snapshot whose
/// `pending` identities were walked under an identity binding that has since
/// moved. Access and visibility decide on the walked facts; the experience
/// then renders every record of a pending identity, in every panel, in its
/// withheld shape.
#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_console_rest_json_route_with_pending_rows(
    decisions: &RuntimeDecisionState,
    fences: &ConsoleSessionFences,
    request: &ConsoleRestJsonRequest,
    live_snapshot: Option<&ConsoleLiveSnapshot>,
    access: Option<&AccessController>,
    memory_panel_available: bool,
    workgraph_available: bool,
    pending: &BTreeSet<String>,
) -> ConsoleRestJsonResponse {
    match authorize_console_rest_json_route(decisions, fences, request) {
        Ok(resolved_auth) => render_console_rest_json_route(
            decisions,
            fences,
            request,
            resolved_auth.as_ref(),
            live_snapshot,
            SnapshotRows::OfRosters,
            access,
            None,
            memory_panel_available,
            workgraph_available,
            pending,
            None,
        ),
        Err(refused) => refused,
    }
}

/// The route and credential checks of
/// [`handle_console_rest_json_route_with_pending_rows`], alone: the caller's
/// resolved authentication (`None` where the console does not require it
/// and none was presented), or the response that refuses the request. A
/// caller with reads that only a served request needs runs this first and
/// then [`render_console_rest_json_route`] with its answer.
pub(crate) fn authorize_console_rest_json_route(
    decisions: &RuntimeDecisionState,
    fences: &ConsoleSessionFences,
    request: &ConsoleRestJsonRequest,
) -> Result<Option<ConsoleAccessRequest>, ConsoleRestJsonResponse> {
    let (base_path, query_params) = split_path_and_query(&request.path);
    if request.method != "GET"
        || (base_path != CONSOLE_MODULES_ROUTE && base_path != CONSOLE_EXPERIENCE_ROUTE)
    {
        return Err(ConsoleRestJsonResponse {
            status: 404,
            body: serde_json::json!({"error":"not_found"}),
        });
    }

    let resolved_auth = match resolve_console_auth(decisions, request.auth.as_ref(), &query_params)
        .and_then(|auth| {
            check_query_token_session_fence(decisions, fences, request.auth.as_ref(), &query_params)
                .map(|()| auth)
        }) {
        Ok(auth) => auth,
        Err(error) => {
            return Err(ConsoleRestJsonResponse {
                status: 401,
                body: serde_json::json!({
                    "error":"unauthorized",
                    "reason": console_auth_error_reason(&error),
                }),
            });
        }
    };

    match &resolved_auth {
        Some(auth) => {
            if let Err(error) =
                enforce_console_route_access(&decisions.auth, &decisions.console, auth)
            {
                return Err(ConsoleRestJsonResponse {
                    status: 401,
                    body: serde_json::json!({
                        "error":"unauthorized",
                        "reason": auth_error_reason(&error),
                    }),
                });
            }
        }
        None if decisions.console.require_app_auth => {
            return Err(ConsoleRestJsonResponse {
                status: 401,
                body: serde_json::json!({
                    "error":"unauthorized",
                    "reason":"missing_credentials",
                }),
            });
        }
        None => {}
    }
    Ok(resolved_auth)
}

/// Whether this console can identify a person: it requires sign-in, or it
/// has an access controller, for which it resolves the token a caller
/// volunteers, and a trusted OIDC snapshot a token can verify against
/// ([`validate_trusted_oidc_runtime_config`]). Only on such a console can a
/// member be private to a person. A console that can identify nobody has
/// one anonymous operator and nobody to keep apart. Computed here and
/// nowhere else, from the console's own configuration: every route that
/// takes a view for a caller it did not identify asks this one function
/// what its console is.
pub(crate) fn console_identifies_people(
    decisions: &RuntimeDecisionState,
    access: Option<&AccessController>,
) -> bool {
    decisions.console.require_app_auth
        || (access.is_some()
            && validate_trusted_oidc_runtime_config(&decisions.trusted_oidc).is_ok())
}

/// Whether a person can decide on this console: it can identify a person
/// ([`console_identifies_people`]) and it takes changes. On a console that
/// identifies nobody, or a read-only one, nobody answers what an agent asks
/// a person.
pub(crate) fn console_takes_a_persons_decision(
    decisions: &RuntimeDecisionState,
    access: Option<&AccessController>,
) -> bool {
    console_identifies_people(decisions, access) && !decisions.console.read_only
}

/// Whether this console refuses every caller as it is configured: it
/// requires sign-in and its trusted key set holds no key, so no token can
/// verify ([`crate::gateway_composition::ConsoleAuthPosture`], the one
/// classifier of that). Such a console still counts as one that identifies
/// people ([`console_identifies_people`]), and nothing here changes that:
/// this is for the words a host uses of it, where it says who can answer.
pub(crate) fn console_refuses_every_caller(decisions: &RuntimeDecisionState) -> bool {
    crate::gateway_composition::ConsoleAuthPosture::of(decisions)
        == crate::gateway_composition::ConsoleAuthPosture::ClosedToEveryCaller
}

/// The view of a caller whose request carries no audience the Console
/// resolved (an embedder's own REST route): the view of the subject the
/// route's authentication resolved, or, where sign-in is optional, of the
/// person a token the caller volunteered names. A token is resolved only on
/// a console that can identify a person ([`console_identifies_people`]), and
/// the caller the route did not identify is told by that same answer: kept
/// apart from the console's people there, the one operator on a console
/// that identifies nobody. Invalid tokens fall back to that caller.
pub(crate) fn console_rest_route_view(
    decisions: &RuntimeDecisionState,
    fences: &ConsoleSessionFences,
    request: &ConsoleRestJsonRequest,
    resolved_auth: Option<&ConsoleAccessRequest>,
    access: Option<&AccessController>,
) -> AccessView {
    let (_, query_params) = split_path_and_query(&request.path);
    let identifies_people = console_identifies_people(decisions, access);
    let mut access_subject = resolved_auth.map(|auth| auth.email.clone());
    if access_subject.is_none()
        && identifies_people
        && !decisions.console.require_app_auth
        && let Some(token) = query_params.get("auth_token")
    {
        access_subject = resolve_authorized_console_auth_from_token(decisions, fences, token)
            .map(|auth| auth.email);
    }
    access
        .cloned()
        .unwrap_or_else(AccessController::audience_only)
        .view_for_caller(access_subject.as_deref(), None)
        .on_console(identifies_people)
}

/// Where the member rows of a live snapshot come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SnapshotRows {
    /// Roster rows: each row carries its member's role in its mob and the
    /// member's console labels, the values every route's roster priming
    /// records. The experience records them as its members' access
    /// attributes.
    OfRosters,
    /// Identity records, on a console with no runtime of its own. A record
    /// is what a list serializes of a member: it carries the role under
    /// the label key `role`, where a label of that name would sit, and not
    /// every label the roster priming records. Its rows are no access
    /// attributes: the route's caller primed the cache from the runtimes,
    /// as every other route of such a console does, and a member row is
    /// shown only if the view of its agent allows it too. With no caller
    /// resolved (no audience handed in) nothing primed a cache, there is
    /// no view of an agent to ask, and no member is shown: no member row,
    /// no agent row and no module row.
    OfIdentityRecords,
}

/// The response to a request [`authorize_console_rest_json_route`] accepted,
/// given the authentication it resolved. `audience` is the caller's agent
/// audience when the Console resolved it ([`crate::http_console`]'s routes:
/// the caller owns the agents private to them); without one the experience
/// is decided by a view of the resolved subject that owns no private agent.
/// `members_mob` is the mob whose roster `live_snapshot` is, as a stored
/// record names it (none for the host's default mob): its members are
/// recorded as agents of that mob, and a caller's `audience` for another
/// mob is its view taken for that mob.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_console_rest_json_route(
    decisions: &RuntimeDecisionState,
    fences: &ConsoleSessionFences,
    request: &ConsoleRestJsonRequest,
    resolved_auth: Option<&ConsoleAccessRequest>,
    live_snapshot: Option<&ConsoleLiveSnapshot>,
    rows: SnapshotRows,
    access: Option<&AccessController>,
    audience: Option<&AccessView>,
    memory_panel_available: bool,
    workgraph_available: bool,
    pending: &BTreeSet<String>,
    members_mob: Option<&meerkat_mob::MobId>,
) -> ConsoleRestJsonResponse {
    let (base_path, _) = split_path_and_query(&request.path);
    let view = match audience {
        Some(audience) => audience.clone(),
        None => console_rest_route_view(decisions, fences, request, resolved_auth, access),
    };
    // The access configuration's own view, when one is installed.
    let access_view = access.map(|_| &view);

    let modules: Vec<String> = decisions
        .modules
        .iter()
        .map(|module| module.id.clone())
        .collect();
    let mut live_snapshot = live_snapshot
        .cloned()
        .unwrap_or_else(|| default_console_live_snapshot(decisions));
    // Every caller's experience is decided per agent: a view that enforces
    // nothing still hides the agents private to another person.
    if rows == SnapshotRows::OfRosters {
        prime_access_attributes(&view.controller(), &live_snapshot, members_mob);
    } else if audience.is_none() {
        // Record rows and no caller resolved: closed. The sidebar and the
        // topology fall back to the agent rows and the module rows when
        // no member is left, and in such a snapshot both are the records
        // again: all three are cleared.
        live_snapshot.members.clear();
        live_snapshot.agents.clear();
        live_snapshot.loaded_modules.clear();
    }
    filter_snapshot_for_access(&mut live_snapshot, &view);
    let mut body = if base_path == CONSOLE_EXPERIENCE_ROUTE {
        build_console_experience_contract(&modules, &live_snapshot, &decisions.console, pending)
    } else {
        serde_json::json!({
            "contract_version": META_CONTRACT_VERSION,
            "modules": modules
        })
    };
    if base_path == CONSOLE_EXPERIENCE_ROUTE {
        apply_side_chat_audience_to_experience(&mut body, &view);
        if let Some(view) = access_view {
            apply_access_to_experience(&mut body, view);
        }
    }
    if base_path == CONSOLE_EXPERIENCE_ROUTE {
        apply_memory_to_experience(&mut body, access_view, memory_panel_available);
        apply_workgraph_to_experience(&mut body, access_view, workgraph_available);
    }
    // A side chat's creator shows only to that person and to access admins.
    crate::side_chat::clear_unseen_side_chat_creators(
        &mut body,
        crate::side_chat::SideChatCreatorViewer::new(view.subject(), access_view),
    );
    ConsoleRestJsonResponse { status: 200, body }
}

/// The audience a side chat row names for the caller, in its
/// `side_chat_audience` field: `private_to_you` for the person it is private
/// to, `private_to_creator` for an access admin viewing another person's,
/// and `shared` for a side chat that is private to no one (one opened on a
/// console without sign-in, by a caller who is not a signed-in person, or
/// before side chats were private), which everyone who may see its source
/// sees. Rows that are no side chat carry no field.
fn apply_side_chat_audience_to_experience(body: &mut Value, view: &AccessView) {
    let Some(agents) = body
        .pointer_mut("/agent_sidebar/live_snapshot/agents")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for agent in agents {
        let is_side_chat = agent
            .get("side_chat_of")
            .and_then(Value::as_str)
            .is_some_and(|source| !source.trim().is_empty());
        if !is_side_chat {
            continue;
        }
        let owner = agent
            .get("labels")
            .and_then(|labels| labels.get(crate::access::PRIVATE_TO_LABEL))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|owner| !owner.is_empty());
        let audience = match owner {
            None => "shared",
            Some(owner) if view.private_owner_key() == Some(owner) => "private_to_you",
            Some(_) => "private_to_creator",
        };
        if let Some(row) = agent.as_object_mut() {
            row.insert(
                "side_chat_audience".to_string(),
                serde_json::json!(audience),
            );
        }
    }
}

/// Append the `workgraph` affordance section. `can_view`/`can_manage` are
/// intersected with the caller's grants when access control is enforced and
/// mirror availability otherwise; per-method enforcement still applies to
/// every `meta/workgraph/*` RPC.
fn apply_workgraph_to_experience(
    body: &mut Value,
    view: Option<&AccessView>,
    workgraph_available: bool,
) {
    let (can_view, can_manage) = match view.filter(|view| view.enforced()) {
        Some(view) => (
            workgraph_available && view.allows(crate::access::ACTION_WORKGRAPH_VIEW),
            workgraph_available && view.allows(crate::access::ACTION_WORKGRAPH_MANAGE),
        ),
        None => (workgraph_available, workgraph_available),
    };
    if let Some(object) = body.as_object_mut() {
        object.insert(
            "workgraph".to_string(),
            serde_json::json!({
                "available": workgraph_available,
                "can_view": can_view,
                "can_manage": can_manage,
            }),
        );
    }
}

/// Append the `identity_changes` affordance section the console reads
/// before it offers a change of the mob's long-term agents, and each listed
/// agent's `can_change_identity` and `can_remove_identity` affordances.
///
/// `available` says whether this console serves the writers of
/// `meta/identity/*` to the caller at all: the runtime attached the family
/// and the console is not read-only. `can_create`, `can_change` and
/// `can_remove` are `available` intersected with the caller's grants when
/// access control is enforced (`agent.identity.create`, and
/// `agent.identity.manage` and `agent.identity.remove` on at least one
/// agent), and mirror `available` otherwise; an agent's two affordances are
/// the same two actions judged on that agent. They are advisory: every
/// method is checked again when it is called, and the host's identity
/// policy, which the flags do not read, still decides each change.
pub(crate) fn apply_identity_changes_to_experience(
    body: &mut Value,
    view: Option<&AccessView>,
    available: bool,
    changed_at_run_time: &dyn Fn(&str) -> bool,
) {
    let enforced = view.filter(|view| view.enforced());
    let (can_create, can_change, can_remove) = match enforced {
        Some(view) => (
            available && view.allows(crate::access::ACTION_AGENT_IDENTITY_CREATE),
            available && view.may_perform_anywhere(crate::access::ACTION_AGENT_IDENTITY_MANAGE),
            available && view.may_perform_anywhere(crate::access::ACTION_AGENT_IDENTITY_REMOVE),
        ),
        None => (available, available, available),
    };
    if let Some(agents) = body
        .pointer_mut("/agent_sidebar/live_snapshot/agents")
        .and_then(Value::as_array_mut)
    {
        for agent in agents {
            let identity = agent
                .get("identity")
                .or_else(|| agent.get("member_id"))
                .or_else(|| agent.get("agent_id"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            // An agent its host configures takes no run-time change: the
            // call would be refused `owner_read_only`, so no control is
            // offered for it. The refusal at the call stays the authority.
            let changeable = available && changed_at_run_time(&identity);
            let allowed = |action: &str| {
                changeable && enforced.is_none_or(|view| view.allows_agent(action, &identity))
            };
            let can_change_agent = allowed(crate::access::ACTION_AGENT_IDENTITY_MANAGE);
            let can_remove_agent = allowed(crate::access::ACTION_AGENT_IDENTITY_REMOVE);
            if let Some(affordances) = agent.get_mut("affordances").and_then(Value::as_object_mut) {
                affordances.insert(
                    "can_change_identity".to_string(),
                    Value::Bool(can_change_agent),
                );
                affordances.insert(
                    "can_remove_identity".to_string(),
                    Value::Bool(can_remove_agent),
                );
            }
        }
    }
    if let Some(object) = body.as_object_mut() {
        object.insert(
            "identity_changes".to_string(),
            serde_json::json!({
                "available": available,
                "can_create": can_create,
                "can_change": can_change,
                "can_remove": can_remove,
            }),
        );
    }
}

/// Append the `memory` affordance section (§9.3) the console nav gate
/// consumes. Coarse by design — `can_read` means "some memory read could
/// succeed for this caller", mirroring the capabilities intersection;
/// per-scope enforcement still applies to every panel RPC.
fn apply_memory_to_experience(
    body: &mut Value,
    view: Option<&AccessView>,
    memory_panel_available: bool,
) {
    let (can_read, can_review_quarantine) = match view.filter(|view| view.enforced()) {
        Some(view) => (
            memory_panel_available
                && (view.may_perform_anywhere(crate::access::ACTION_AGENT_MEMORY_READ)
                    || view.may_perform_anywhere(crate::access::ACTION_MOB_MEMORY_READ)
                    || view.may_perform_anywhere(crate::access::ACTION_OPERATOR_MEMORY_READ)),
            memory_panel_available && view.allows(crate::access::ACTION_MEMORY_QUARANTINE_REVIEW),
        ),
        None => (memory_panel_available, memory_panel_available),
    };
    if let Some(object) = body.as_object_mut() {
        object.insert(
            "memory".to_string(),
            serde_json::json!({
                "available": memory_panel_available,
                "can_read": can_read,
                "can_review_quarantine": can_review_quarantine,
            }),
        );
    }
}

/// Feed the controller's attribute cache from a roster snapshot so
/// label/role selectors resolve on surfaces that only carry an identity
/// string (timeline frames, send requests, SSE streams).
///
/// `mob` is the mob whose roster the snapshot is, as a stored record names
/// it: none for the host's default mob. The members are recorded as agents
/// of that mob, where a view taken for that mob reads them: a member of
/// another mob never replaces what the default mob's agent of the same
/// name is recorded as.
fn prime_access_attributes(
    controller: &AccessController,
    snapshot: &ConsoleLiveSnapshot,
    mob: Option<&meerkat_mob::MobId>,
) {
    // Fold the snapshot to one final attribute set per identity, then record
    // each once. Members carry the richer attribute set, so a member's entry
    // replaces the agent entry of the same identity. Recording the agent
    // entry first would change the cached attributes, and publish, twice on
    // every poll of an unchanged roster.
    let mut attributes = std::collections::BTreeMap::new();
    for agent in &snapshot.agents {
        let identity = agent
            .identity
            .clone()
            .unwrap_or_else(|| agent.agent_id.clone());
        attributes.insert(
            identity.clone(),
            AgentResourceAttributes {
                identity,
                agent_id: Some(agent.agent_id.clone()),
                role: agent.role.clone(),
                labels: std::collections::BTreeMap::new(),
            },
        );
    }
    // A member of a nested mob is kept apart from the agents of the walk's
    // own mob, in its mob's own entries: the two can spell one string, and
    // each is recorded. A member is a nested mob's when the walk wrote a
    // mob other than its own on it and its identity is that mob's
    // member's string; any other row is recorded among the walk's own
    // mob's agents, as before. The walk has no namespace to test: it is
    // fed the roster rows of a console with a runtime of its own only,
    // which names its members without one.
    let (nested_members, own_members): (Vec<_>, Vec<_>) = snapshot
        .members
        .iter()
        .map(|member| {
            console_member_access_attributes(&member.agent_identity, &member.role, &member.labels)
        })
        .partition(|attributes| keyed_nested_mob(attributes, snapshot.mob_id.as_deref()).is_some());
    // The walk holds one agent row for every member it lists, a nested
    // mob's included. An agent row that a nested member's row names, by
    // its identity or its agent id, is that member's: it is no agent of
    // the walk's own mob, and nothing is recorded among them for it. A
    // member of the walk's own mob that holds the same string is
    // recorded from its own row, folded in next.
    let nested_names: std::collections::BTreeSet<&str> = nested_members
        .iter()
        .flat_map(|nested| [Some(nested.identity.as_str()), nested.agent_id.as_deref()])
        .flatten()
        .collect();
    attributes.retain(|identity, agent| {
        !nested_names.contains(identity.as_str())
            && !agent
                .agent_id
                .as_deref()
                .is_some_and(|agent_id| nested_names.contains(agent_id))
    });
    attributes.extend(fold_console_member_attributes(own_members));
    // The snapshot is a walk made earlier and kept: a row of it may be older
    // than its agent's end, so it never replaces an entry recorded as ended.
    for attributes in attributes.into_values() {
        match mob {
            None => controller.record_snapshot_agent_attributes(attributes),
            Some(mob) => controller.record_snapshot_agent_attributes_in(mob, attributes),
        }
    }
    for attributes in fold_console_member_attributes(nested_members).into_values() {
        let AgentResourceAttributes {
            identity,
            role,
            labels,
            ..
        } = attributes;
        // The mob is the one the walk wrote, and the name there is what
        // the walk's identity holds after it. A member the door can give
        // no name has no console identity: nothing is recorded for it.
        let Some(nested_mob) = labels
            .get("source_mob_id")
            .map(|mob_id| meerkat_mob::MobId::from(mob_id.as_str()))
        else {
            continue;
        };
        let Some(name) =
            crate::console_member_ref::nested_member_name(&identity, nested_mob.as_str())
        else {
            continue;
        };
        if controller
            .record_snapshot_nested_agent_attributes(
                crate::access::NestedMobRef {
                    under: mob,
                    mob: &nested_mob,
                },
                name,
                role,
                labels,
            )
            .is_err()
        {
            tracing::debug!(
                mob_id = %nested_mob,
                "access priming: a member of a nested mob that the door cannot name is not recorded"
            );
        }
    }
}

/// One final access value per console identity from live members listed as
/// the console lists them, primary members first. A member whose console
/// name an earlier member holds is skipped, as the console shows the first
/// one. A member of a mob other than the primary one (it carries the mob
/// the console's walk wrote, `source_mob_id`) is named by its mob and name
/// ([`crate::console_member_ref`]) and never replaces a primary member's
/// value under the same identity: the two can spell one identity once a
/// runtime's identity namespace is applied, so a caller that records in a
/// namespace folds the namespaced values. Otherwise the last member under
/// an identity wins. The console experience and every route's roster
/// priming fold through this, so they record the same value.
pub(crate) fn fold_console_member_attributes(
    members: impl IntoIterator<Item = AgentResourceAttributes>,
) -> std::collections::BTreeMap<String, AgentResourceAttributes> {
    let mut seen_aliases = std::collections::BTreeSet::new();
    let mut primary_identities = std::collections::BTreeSet::new();
    let mut folded = std::collections::BTreeMap::new();
    for attributes in members {
        if let Some(alias) = attributes.agent_id.as_ref()
            && !seen_aliases.insert(alias.clone())
        {
            continue;
        }
        let nested_member = attributes.labels.contains_key("source_mob_id");
        if nested_member && primary_identities.contains(&attributes.identity) {
            continue;
        }
        if !nested_member {
            primary_identities.insert(attributes.identity.clone());
        }
        folded.insert(attributes.identity.clone(), attributes);
    }
    folded
}

/// The access attributes recorded for a live member: its console identity
/// (the durable identity label, else the runtime alias), the alias, its role
/// and its console labels. Every route that records a live member records
/// this value, so the cached attributes never depend on which route recorded
/// them last.
pub(crate) fn console_member_access_attributes(
    agent_identity: &str,
    role: &str,
    labels: &std::collections::BTreeMap<String, String>,
) -> AgentResourceAttributes {
    AgentResourceAttributes {
        identity: crate::member_comms_id::durable_identity_label(labels)
            .unwrap_or(agent_identity)
            .to_string(),
        agent_id: Some(agent_identity.to_string()),
        role: Some(role.to_string()),
        labels: labels.clone(),
    }
}

/// The nested mob whose own entries the access records keep the member
/// `attributes` describes, a row of a walk whose own mob is `own_mob`:
/// the mob the walk wrote on the row, when it is another mob than the
/// walk's own and the member's identity is the string the door gives a
/// member of that mob (its mob and its name there). None for a member
/// of the walk's own mob, and for a nested mob's member named in another
/// form, which is recorded among the walk's own mob's agents. The walk
/// that records the rows and the listing that decides them ask this one
/// test ([`crate::console_member_ref::keyed_nested_mob`]), and so does
/// the listing of identities.
fn keyed_nested_mob<'a>(
    attributes: &'a AgentResourceAttributes,
    own_mob: Option<&str>,
) -> Option<&'a str> {
    crate::console_member_ref::keyed_nested_mob(&attributes.identity, &attributes.labels, own_mob)
}

fn filter_snapshot_for_access(snapshot: &mut ConsoleLiveSnapshot, view: &AccessView) {
    let had_members = !snapshot.members.is_empty();
    // Each member is judged by the attributes its row carries, then along
    // its lineage, as every agent-scoped check judges it: a member an agent
    // spawned follows its spawner, and a side chat its source. A view that
    // enforces nothing still hides the agents private to another person.
    // A row is also judged by the view of its agent, on the entry the
    // access cache holds. A row built from an identity record is not the
    // member's access attributes ([`SnapshotRows::OfIdentityRecords`]); a
    // roster row is, and its entry was recorded from it, unless the row
    // was walked before its member's end: the entry is then the ended
    // one, and the row is shown to nobody that entry refuses.
    // The cache is taken once for all rows, and nothing here awaits.
    let own_mob = snapshot.mob_id.clone();
    {
        let held = view.over_held_attributes();
        snapshot.members.retain(|member| {
            let attributes = console_member_access_attributes(
                &member.agent_identity,
                &member.role,
                &member.labels,
            );
            // A member of a nested mob is decided below, in the view of
            // its mob.
            if keyed_nested_mob(&attributes, own_mob.as_deref()).is_some() {
                return true;
            }
            held.decide_agent_with_attributes(crate::access::ACTION_AGENT_VIEW, &attributes)
                .is_allow()
                && !held.refuses_view_of_known_agent(&attributes.identity)
        });
    }
    // A member of a nested mob is judged the same way by the view of its
    // mob, where its entry is kept: a member of the snapshot's own mob
    // can hold the same string, and each row is decided by its own
    // member's entry. The cache is taken once for the rows of each
    // nested mob, after the take above was given back.
    let nested_mobs: std::collections::BTreeSet<String> = snapshot
        .members
        .iter()
        .filter_map(|member| {
            let attributes = console_member_access_attributes(
                &member.agent_identity,
                &member.role,
                &member.labels,
            );
            keyed_nested_mob(&attributes, own_mob.as_deref()).map(str::to_string)
        })
        .collect();
    for mob_id in nested_mobs {
        let nested_view = view.in_nested_mob(&meerkat_mob::MobId::from(mob_id.as_str()));
        let held = nested_view.over_held_attributes();
        snapshot.members.retain(|member| {
            let attributes = console_member_access_attributes(
                &member.agent_identity,
                &member.role,
                &member.labels,
            );
            if keyed_nested_mob(&attributes, own_mob.as_deref()) != Some(mob_id.as_str()) {
                return true;
            }
            held.decide_agent_with_attributes(crate::access::ACTION_AGENT_VIEW, &attributes)
                .is_allow()
                && !held.refuses_view_of_known_agent(&attributes.identity)
        });
    }
    // A member's peer list names no member hidden from the caller.
    for member in &mut snapshot.members {
        member.wired_to.retain(|peer| !view.hides_agent(peer));
    }
    snapshot.agents.retain(|agent| {
        let identity = agent.identity.as_deref().unwrap_or(agent.agent_id.as_str());
        view.allows_agent(crate::access::ACTION_AGENT_VIEW, identity)
    });
    // A filtered roster must not lend metadata to the agent-only fallback.
    if had_members && snapshot.members.is_empty() {
        snapshot.presentation_groups.clear();
    }
    // Module IDs double as module-agent sidebar rows when no roster
    // member survives filtering; gate them like any other agent so a
    // fully-denied caller is not shown the module fallback. A configured
    // module's id is no agent the access records hold a row of: one they
    // do not know is judged by its name.
    snapshot
        .loaded_modules
        .retain(|module_id| view.allows_name(crate::access::ACTION_AGENT_VIEW, module_id));
    // A mob is listed to the caller only through members the caller is
    // listed, an access admin included, and its creator is named only to a
    // caller who is listed that member.
    snapshot.narrow_mobs();
}

/// Intersect the projected experience with the caller's grants and append
/// the `access` section the console UI consumes.
fn apply_access_to_experience(body: &mut Value, view: &AccessView) {
    if view.enforced() {
        let mut any_can_send = false;
        let mut any_can_retire = false;
        if let Some(agents) = body
            .pointer_mut("/agent_sidebar/live_snapshot/agents")
            .and_then(Value::as_array_mut)
        {
            for agent in agents {
                let identity = agent
                    .get("identity")
                    .or_else(|| agent.get("member_id"))
                    .or_else(|| agent.get("agent_id"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let can_send =
                    view.allows_agent(crate::access::ACTION_AGENT_SEND, identity.as_str());
                let can_retire =
                    view.allows_agent(crate::access::ACTION_AGENT_RETIRE, identity.as_str());
                let can_respawn =
                    view.allows_agent(crate::access::ACTION_AGENT_RESPAWN, identity.as_str());
                let can_reset =
                    view.allows_agent(crate::access::ACTION_AGENT_RESET, identity.as_str());
                let can_manage_schedules =
                    view.allows_agent(crate::access::ACTION_SCHEDULE_MANAGE, identity.as_str());
                if let Some(affordances) =
                    agent.get_mut("affordances").and_then(Value::as_object_mut)
                {
                    intersect_bool(affordances, "can_send_message", can_send);
                    intersect_bool(affordances, "can_retire", can_retire);
                    intersect_bool(affordances, "can_respawn", can_respawn);
                    // A row that says whether the gateway resets the agent
                    // or stops a run of it says it for this caller: a reset
                    // takes `agent.reset`, a stop what a retirement takes.
                    // A row that does not say stays silent.
                    if affordances.contains_key("can_reset") {
                        intersect_bool(affordances, "can_reset", can_reset);
                    }
                    if affordances.contains_key("can_stop_run") {
                        intersect_bool(affordances, "can_stop_run", can_retire);
                    }
                    // A console schedule change takes `agent.send` and
                    // `schedule.manage` on the agent.
                    let can_send_message = affordances
                        .get("can_send_message")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    affordances.insert(
                        "can_manage_schedules".to_string(),
                        Value::Bool(can_send_message && can_manage_schedules),
                    );
                    any_can_send |= can_send_message;
                    any_can_retire |= affordances
                        .get("can_retire")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                } else {
                    any_can_send |= can_send;
                    any_can_retire |= can_retire;
                }
            }
        }
        if let Some(capabilities) = body
            .get_mut("runtime_capabilities")
            .and_then(Value::as_object_mut)
        {
            intersect_bool(capabilities, "can_send_messages", any_can_send);
            intersect_bool(capabilities, "can_retire_members", any_can_retire);
            // Whether the caller may make members under names of its own
            // choosing (a side chat's): the door's own decision for a spawn
            // under a name no rule lists, which `meta/capabilities` reads
            // for its flag of the same name.
            intersect_bool(
                capabilities,
                "can_spawn_members",
                view.may_spawn_under_a_new_name(),
            );
            intersect_bool(
                capabilities,
                "can_wire_members",
                view.allows(crate::access::ACTION_RUNTIME_ADMIN),
            );
        }
    }
    if let Some(object) = body.as_object_mut() {
        object.insert(
            "access".to_string(),
            serde_json::json!({
                "available": true,
                "enabled": view.enforced(),
                "subject": view.subject(),
                "groups": view.groups().iter().collect::<Vec<_>>(),
                "can_administer": view.can_administer(),
            }),
        );
    }
}

fn intersect_bool(object: &mut serde_json::Map<String, Value>, key: &str, allowed: bool) {
    let current = object.get(key).and_then(Value::as_bool).unwrap_or(false);
    object.insert(key.to_string(), Value::Bool(current && allowed));
}

fn default_console_live_snapshot(decisions: &RuntimeDecisionState) -> ConsoleLiveSnapshot {
    let loaded_modules = decisions
        .modules
        .iter()
        .map(|module| module.id.clone())
        .collect::<Vec<_>>();
    let agents = loaded_modules
        .iter()
        .map(|module_id| ConsoleAgentLiveSnapshot {
            agent_id: module_id.clone(),
            member_id: module_id.clone(),
            label: module_id.clone(),
            kind: "module_agent".to_string(),
            identity: None,
            role: None,
            state: Some("idle".to_string()),
            session_id: None,
            model_capabilities: ConsoleModelCapabilities::default(),
            response_phase: None,
            watched: None,
            alert_level: None,
            degraded: None,
            degraded_reason: None,
        })
        .collect::<Vec<_>>();
    // No live runtime answers for this snapshot: whether a mob runs is
    // unobserved, not inferred from the configured modules.
    ConsoleLiveSnapshot::new(None, None, loaded_modules, agents, Vec::new(), false)
}

/// The `unobserved` marker of a console record (see [`crate::unobserved`]).
fn unobserved_marker(reason: UnobservedReason, fields: &[&str]) -> Value {
    UnobservedFacts::new(reason, fields).to_value()
}

/// Sidebar facts a pending row withholds.
const PENDING_SIDEBAR_WITHHELD_FIELDS: &[&str] = &[
    "state",
    "role",
    "label",
    "group",
    "presentation_group",
    "labels",
    "wired_to",
    "model_capabilities",
    "addressable",
    "watched",
    "alertLevel",
    "degraded",
    "degradedReason",
];

/// identity_status and health_overview facts a pending row withholds.
const PENDING_IDENTITY_STATUS_WITHHELD_FIELDS: &[&str] = &[
    "state",
    "role",
    "display_name",
    "presentation_group",
    "labels",
    "addressability",
    "model_capabilities",
];

/// Topology facts a pending node withholds.
const PENDING_TOPOLOGY_WITHHELD_FIELDS: &[&str] = &[
    "label",
    "role",
    "state",
    "wired_to",
    "addressable",
    "presentation_group",
];

/// The sidebar row of an identity answered pending: its identity binding
/// moved and the read model had not re-collected it by the refresh deadline.
/// It carries only what the owners answer now (the identity runtime's
/// session, the runtime machine's bounded run state and the console frame
/// log's last activity), the identity and the typed marker: state
/// "unknown", fail-closed affordances (no send, no retire; a respawn
/// resolves its target live). Visibility and access already decided on the
/// walked facts, so a policy that matches them still applies.
fn pending_sidebar_record(
    member: &ConsoleMember,
    console_identity: &str,
    response_phase: Option<&Option<String>>,
    last_activity_ms: Option<u64>,
    is_read_only: bool,
    is_aggregate_console: bool,
) -> Value {
    let mut record = serde_json::json!({
        "agent_id": member.agent_identity,
        "member_id": member.agent_identity,
        "identity": console_identity,
        "label": console_identity,
        "kind": "mob_agent",
        "state": "unknown",
        "progress": member.progress,
        "session_id": member.session_id,
        "wired_to": [],
        "labels": { "agent_identity": console_identity },
        "addressable": false,
        "affordances": {
            "addressable": false,
            "can_send_message": false,
            "can_retire": false,
            "can_respawn": !is_read_only && !is_aggregate_console,
            "runtime_mode": if is_aggregate_console { "console_aggregator" } else { "mob_agent" },
        },
        "unobserved": unobserved_marker(
            UnobservedReason::RefreshPending,
            PENDING_SIDEBAR_WITHHELD_FIELDS,
        ),
    });
    if let Some(phase) = response_phase {
        record["response_phase"] = serde_json::json!(phase);
    }
    // The console frame log answers this, not the read model, so a pending
    // row keeps it.
    if let Some(at) = last_activity_ms {
        record["last_activity_ms"] = serde_json::json!(at);
    }
    record
}

/// The topology node of an identity answered pending: its key, state
/// "unknown" and the marker, never its walked label, role or wiring.
fn pending_topology_node(member: &ConsoleMember) -> Value {
    serde_json::json!({
        "identity": member.agent_identity,
        "label": member.agent_identity,
        "state": "unknown",
        "wired_to": [],
        "addressable": false,
        "unobserved": unobserved_marker(
            UnobservedReason::RefreshPending,
            PENDING_TOPOLOGY_WITHHELD_FIELDS,
        ),
    })
}

fn build_console_experience_contract(
    modules: &[String],
    live_snapshot: &ConsoleLiveSnapshot,
    console_policy: &ConsolePolicy,
    pending: &BTreeSet<String>,
) -> Value {
    let console_config = &console_policy.ui;
    let is_read_only = console_policy.read_only;
    let is_aggregate_console = live_snapshot.runtime_id.as_deref() == Some("console-aggregator");
    fn has_extended_agent_contract(agent: &ConsoleAgentLiveSnapshot) -> bool {
        agent.role.is_some()
            || agent.session_id.is_some()
            || agent.model_capabilities != ConsoleModelCapabilities::default()
            || agent.response_phase.is_some()
            || agent.watched.is_some()
            || agent.alert_level.is_some()
            || agent.degraded.is_some()
            || agent.degraded_reason.is_some()
            || agent.kind != "module_agent"
            || agent.member_id != agent.agent_id
            || agent.label != agent.agent_id
    }

    let module_panels = modules
        .iter()
        .map(|module_id| {
            serde_json::json!({
                "panel_id": format!("module.{module_id}"),
                "module_id": module_id,
                "title": format!("{module_id} module"),
                "route": format!("/console/modules/{module_id}"),
                "capabilities": {
                    "can_render": true,
                    "can_subscribe_activity": true,
                }
            })
        })
        .collect::<Vec<_>>();

    // P0 fix: Build sidebar from the full mob roster (members) when a mob
    // runtime is present, so multi-instance profiles (e.g. 5 profiles → 15
    // agents) enumerate every individual agent, not just profile-level IDs.
    // Fall back to loaded_modules for module-only runtimes.
    let has_roster_members = live_snapshot.has_mob_runtime && !live_snapshot.members.is_empty();
    let response_phases: BTreeMap<&str, &Option<String>> = live_snapshot
        .agents
        .iter()
        .filter_map(|agent| {
            agent.response_phase.as_ref().map(|phase| {
                (
                    agent
                        .identity
                        .as_deref()
                        .unwrap_or(agent.member_id.as_str()),
                    phase,
                )
            })
        })
        .collect();
    let sidebar_agents: Vec<Value> = if has_roster_members {
        let mut sorted_members: Vec<&ConsoleMember> = live_snapshot.members.iter().collect();
        sorted_members.sort_by(|a, b| a.agent_identity.cmp(&b.agent_identity));
        sorted_members
                .iter()
                .map(|member| {
                    let console_identity = console_member_console_identity(member);
                    if pending.contains(console_identity) {
                        let mut record = pending_sidebar_record(
                            member,
                            console_identity,
                            response_phases.get(console_identity).copied(),
                            live_snapshot.last_activity_ms.get(console_identity).copied(),
                            is_read_only,
                            is_aggregate_console,
                        );
                        // Every row names its door, its member's mob and
                        // its member's name there.
                        name_entry_member(&mut record, live_snapshot, member);
                        return record;
                    }
                    let label = console_member_display_name(member);
                    let is_active = member.state == "active";
                    let addressable = is_active
                        && member
                        .labels
                        .get("addressable")
                        .map(|v| v != "false")
                        .unwrap_or(true);
                    let can_send_message = addressable && !is_read_only;
                    let watched = member
                        .labels
                        .get("console_watched")
                        .map(|value| value == "true");
                    let alert_level = member
                        .labels
                        .get("console_alert_level")
                        .filter(|value| matches!(value.as_str(), "elevated" | "critical"))
                        .cloned();
                    let degraded = member
                        .labels
                        .get("console_degraded")
                        .map(|value| value == "true");
                    let degraded_reason = member.labels.get("console_degraded_reason").cloned();
                    let singleton = member
                        .labels
                        .get("singleton")
                        .map(|v| v == "true")
                        .unwrap_or(false);
                    let group = member
                        .labels
                        .get("group")
                        .cloned()
                        .unwrap_or_else(|| member.role.clone());
                    // A side chat names its source as the console projected
                    // it from Meerkat's durable fork record
                    // (`crate::side_chat::project_side_chat_lineage`). It is
                    // closed and forked again, never respawned or reset.
                    let side_chat_of = member.labels.get(crate::side_chat::SIDE_CHAT_OF_LABEL);
                    // `meta/respawn`, `meta/reset`, `meta/stop_member_run`
                    // and `meta/fork_member` act on the members of the
                    // console's own mob: a nested mob's member is offered
                    // none of the four.
                    let own_mob_member = !console_member_is_nested(member);
                    let can_restart = own_mob_member
                        && !is_read_only
                        && !is_aggregate_console
                        && side_chat_of.is_none();
                    let mut record = serde_json::json!({
                        "agent_id": member.agent_identity,
                        "member_id": member.agent_identity,
                        "identity": console_identity,
                        "label": label,
                        "kind": "mob_agent",
                        "role": member.role,
                        "state": member.state,
                        "progress": member.progress,
                        "model_capabilities": member.model_capabilities,
                        "session_id": member.session_id,
                        "wired_to": member.wired_to,
                        "labels": member.labels,
                        "group": group,
                        "addressable": addressable,
                        "watched": watched,
                        "alertLevel": alert_level,
                        "degraded": degraded,
                        "degradedReason": degraded_reason,
                        "affordances": {
                            "addressable": addressable,
                            "can_send_message": can_send_message,
                            "can_retire": is_active && !is_read_only && !is_aggregate_console && !singleton,
                            "can_respawn": can_restart,
                            "can_reset": can_restart,
                            // Offered where a retirement is: a console
                            // that reads it alone offers Stop where it
                            // offered it before.
                            "can_stop_run": own_mob_member
                                && is_active
                                && !is_read_only
                                && !is_aggregate_console
                                && !singleton,
                            "can_fork_side_chat": own_mob_member && !is_read_only,
                            "runtime_mode": if is_aggregate_console { "console_aggregator" } else { "mob_agent" },
                        },
                    });
                    if let Some(group) = live_snapshot.presentation_groups.get(&member.agent_identity) {
                        record["presentation_group"] = Value::String(group.clone());
                    }
                    if let Some(phase) = response_phases.get(console_identity) {
                        record["response_phase"] = serde_json::json!(phase);
                    }
                    if let Some(at) = live_snapshot.last_activity_ms.get(console_identity) {
                        record["last_activity_ms"] = serde_json::json!(at);
                    }
                    if let Some(source) = side_chat_of {
                        record["side_chat_of"] = serde_json::json!(source);
                    }
                    name_entry_member(&mut record, live_snapshot, member);
                    record
                })
                .collect()
    } else {
        live_snapshot
            .loaded_modules
            .iter()
            .map(|module_id| {
                serde_json::json!({
                    "agent_id": module_id,
                    "member_id": module_id,
                    "label": module_id,
                    "kind": "module_agent",
                })
            })
            .collect()
    };

    let sidebar_agents: Vec<Value> = if has_roster_members {
        sidebar_agents
    } else if live_snapshot.agents.iter().any(has_extended_agent_contract) {
        live_snapshot
            .agents
            .iter()
            .map(|agent| {
                let mut record = serde_json::Map::new();
                record.insert(
                    "agent_id".to_string(),
                    Value::String(agent.agent_id.clone()),
                );
                record.insert(
                    "member_id".to_string(),
                    Value::String(agent.member_id.clone()),
                );
                record.insert("label".to_string(), Value::String(agent.label.clone()));
                record.insert("kind".to_string(), Value::String(agent.kind.clone()));
                if !pending.contains(agent.identity.as_deref().unwrap_or(&agent.member_id))
                    && let Some(group) = live_snapshot.presentation_groups.get(&agent.agent_id)
                {
                    record.insert(
                        "presentation_group".to_string(),
                        Value::String(group.clone()),
                    );
                }
                if let Some(role) = &agent.role {
                    record.insert("role".to_string(), Value::String(role.clone()));
                }
                if let Some(state) = &agent.state {
                    record.insert("state".to_string(), Value::String(state.clone()));
                }
                if let Some(identity) = &agent.identity {
                    record.insert("identity".to_string(), Value::String(identity.clone()));
                }
                if let Some(session_id) = &agent.session_id {
                    record.insert("session_id".to_string(), Value::String(session_id.clone()));
                }
                record.insert(
                    "model_capabilities".to_string(),
                    serde_json::to_value(&agent.model_capabilities).unwrap_or(Value::Null),
                );
                if let Some(response_phase) = &agent.response_phase {
                    record.insert(
                        "response_phase".to_string(),
                        serde_json::json!(response_phase),
                    );
                }
                if let Some(at) = live_snapshot.last_activity_ms.get(
                    agent
                        .identity
                        .as_deref()
                        .unwrap_or(agent.member_id.as_str()),
                ) {
                    record.insert("last_activity_ms".to_string(), serde_json::json!(at));
                }
                if is_aggregate_console {
                    record.insert("addressable".to_string(), Value::Bool(true));
                    record.insert(
                        "affordances".to_string(),
                        serde_json::json!({
                            "addressable": true,
                            "can_send_message": !is_read_only,
                            "can_retire": false,
                            "can_respawn": false,
                            "runtime_mode": "console_aggregator",
                        }),
                    );
                }
                if let Some(watched) = agent.watched {
                    record.insert("watched".to_string(), Value::Bool(watched));
                }
                if let Some(alert_level) = &agent.alert_level {
                    record.insert("alertLevel".to_string(), Value::String(alert_level.clone()));
                }
                if let Some(degraded) = agent.degraded {
                    record.insert("degraded".to_string(), Value::Bool(degraded));
                }
                if let Some(degraded_reason) = &agent.degraded_reason {
                    record.insert(
                        "degradedReason".to_string(),
                        Value::String(degraded_reason.clone()),
                    );
                }
                Value::Object(record)
            })
            .collect()
    } else {
        sidebar_agents
    };

    let has_mob = live_snapshot.has_mob_runtime && !is_aggregate_console;
    let can_send_messages = !is_read_only && (has_mob || is_aggregate_console);
    let can_spawn_members = !is_read_only && has_mob && !is_aggregate_console;
    let can_wire_members = !is_read_only && has_mob && !is_aggregate_console;
    let can_retire_members = !is_read_only && has_mob && !is_aggregate_console;
    let identity_status_rows = build_identity_status_rows(&sidebar_agents, pending);

    // P3: Build per-profile capability hints from roster data.
    let profile_capabilities: BTreeMap<String, Value> = {
        let mut profiles: BTreeMap<String, (usize, bool, bool)> = BTreeMap::new();
        // A pending identity's role was walked under its moved binding.
        for member in live_snapshot
            .members
            .iter()
            .filter(|member| !pending.contains(console_member_console_identity(member)))
        {
            let entry = profiles
                .entry(member.role.clone())
                .or_insert((0, true, false));
            entry.0 += 1; // instance_count
            // addressable = all instances addressable
            let member_addressable = member
                .labels
                .get("addressable")
                .map(|v| v != "false")
                .unwrap_or(true);
            entry.1 = entry.1 && member_addressable;
            // has_wiring = any instance wired
            entry.2 = entry.2 || !member.wired_to.is_empty();
        }
        profiles
            .into_iter()
            .map(|(profile, (count, addressable, has_wiring))| {
                (
                    profile,
                    serde_json::json!({
                        "instance_count": count,
                        "addressable": addressable,
                        "has_wiring": has_wiring,
                    }),
                )
            })
            .collect()
    };

    let console_title = console_config.title.as_deref().unwrap_or("Mob Console");
    let mut body = serde_json::json!({
        "contract_version": META_CONTRACT_VERSION,
        "runtime_id": live_snapshot.runtime_id,
        "console_config": console_config,
        // HTTP has no authenticated, summary-seeded voice host yet. Generic
        // live/model capabilities must never authorize microphone acquisition.
        "voice": { "available": false },
        "runtime_capabilities": {
            "can_spawn_members": can_spawn_members,
            "can_send_messages": can_send_messages,
            "can_wire_members": can_wire_members,
            "can_retire_members": can_retire_members,
            "available_spawn_modes": if can_spawn_members {
                vec!["module", "role"]
            } else {
                vec!["module"]
            },
            "profile_capabilities": profile_capabilities,
        },
        "base_panel": {
            "panel_id": "console.home",
            "title": console_title,
            "route": CONSOLE_EXPERIENCE_ROUTE,
            "capabilities": {
                "can_render": true,
                "surface": "console",
            }
        },
        "module_panels": module_panels,
        "agent_sidebar": {
            "panel_id": "console.agent_sidebar",
            "title": "Agents",
            "schema_version": "1",
            "refresh": {
                "mode": "poll",
                "interval_ms": 5000,
            },
            "source_method": if is_aggregate_console { "meta/console/list_identities" } else if has_mob { "meta/list_members" } else { "meta/status" },
            "refresh_policy": {
                "mode": "pull",
                "poll_interval_ms": 5000,
            },
            "selection_contract": {
                "selected_agent_id_field": "agent_id",
                "selected_member_id_field": "member_id",
                "emits_scope": "agent",
                "supported_scopes": ["mob", "agent"],
            },
            "list_item_contract": {
                "fields": ["agent_id", "member_id", "identity", "label", "kind", "role", "state", "progress", "model_capabilities", "response_phase", "last_activity_ms", "wired_to", "labels", "group", "presentation_group", "addressable", "affordances", "watched", "alertLevel", "degraded", "degradedReason", "mob_id"],
                "agent_id_field": "agent_id",
                "member_id_field": "member_id",
                "group_by_field": "group",
                "well_known_labels": {
                    "display_name": "human-readable label; overrides member_id in sidebar",
                    "addressable": "set \"false\" to hide send-message actions for internal agents",
                    "singleton": "set \"true\" to prevent retire (e.g. review, summarizer agents)",
                    "group": "sidebar group name; overrides profile-based grouping",
                },
                "refresh_projection": "source_method returns ConsoleMember rows (agent_identity, role, state, model_capabilities, wired_to, labels, optional presentation_group). Keep presentation_group outside labels. For sidebar grouping prefer host selectors, then labels.console_group, presentation_group, and finally the legacy group. Clients must project: agent_id=agent_identity, member_id=agent_identity, identity=labels.agent_identity||agent_identity, label=labels.display_name||agent_identity, group=labels.group||role, addressable=labels.addressable!='false', model_capabilities.image_input default false, affordances derived from labels.singleton and addressable.",
            },
            "live_snapshot": {
                "agents": sidebar_agents,
            }
        },
        "identity_status": {
            "panel_id": "console.identity_status",
            "title": "Identity Status",
            "schema_version": "1",
            "refresh": {
                "mode": "poll",
                "interval_ms": 5000,
            },
            "source_method": if is_aggregate_console { "meta/console/list_identities" } else if has_mob { "meta/list_members" } else { "meta/status" },
            "rows": identity_status_rows,
        },
        "activity_feed": {
            "panel_id": "console.activity_feed",
            "title": "Activity",
            "schema_version": "1",
            "refresh": {
                "mode": "stream",
                "topic": "all_events",
                "update_semantics": "append",
            },
            "transport": "sse",
            "source_route": "/console/timeline/stream",
            "request_contract": {
                "last_event_id_header": "optional Last-Event-ID checkpoint from prior event_id",
            },
            "event_contract": {
                "envelope_fields": ["event_id", "interaction_id", "identity", "event_type", "timestamp_ms", "data"],
                "event_type_path": "event_type",
                "frame_format": "id: <event_id>\\nevent: <event_type>\\ndata: <event_json>\\n\\n",
            },
            "keep_alive": {
                "interval_ms": SSE_KEEP_ALIVE_INTERVAL_MS,
                "event": SSE_KEEP_ALIVE_EVENT_NAME,
                "comment_frame": SSE_KEEP_ALIVE_COMMENT_FRAME,
            },
            "filter_presets": [
                { "id": "all", "label": "All" },
                { "id": "watched-only", "label": "Watched only", "watchedOnly": true },
                { "id": "critical", "label": "Critical", "alertLevels": ["critical"] }
            ],
            "active_preset_id": "all"
        },
        "chat_inspector": {
            "panel_id": "console.chat_inspector",
            "title": "Chat Inspector",
            "schema_version": "1",
            "refresh": {
                "mode": "stream",
                "topic": "selected_identity",
                "update_semantics": "append",
            },
            "send_method": "meta/console/send",
            "observe_route": "/console/timeline/stream",
            "transport": "rpc+sse",
            "request_contract": {
                "identity": "required target identity",
                "content": "required user text to send",
                "origin": "required caller identifier for audit and routing",
            },
            "response_contract": {
                "interaction_id": "per-turn console correlation token",
                "identity": "echoed target identity",
            },
            "event_contract": {
                "envelope_fields": ["event_id", "interaction_id", "identity", "event_type", "timestamp_ms", "data"],
                "event_type_path": "event_type",
                "interaction_id_field": "interaction_id",
            }
        },
        "topology": {
            "panel_id": "console.topology",
            "title": "Topology",
            "schema_version": "1",
            "refresh": {
                "mode": "poll",
                "interval_ms": 5000,
            },
            "source_method": if is_aggregate_console { "meta/console/list_identities" } else { "meta/status" },
            "route_method": if is_aggregate_console { Value::Null } else { serde_json::json!("meta/routing/routes/list") },
            "refresh_policy": {
                "mode": "pull",
                "poll_interval_ms": 5000,
            },
            "graph_contract": {
                "node_id_field": "identity",
                "edge_fields": ["wired_to"],
            },
            "live_snapshot": if live_snapshot.members.is_empty() {
                // Module-only runtime: topology nodes are loaded module IDs.
                serde_json::json!({
                    "nodes": &live_snapshot.loaded_modules,
                    "node_count": live_snapshot.loaded_modules.len(),
                })
            } else {
                // Mob runtime: identity-native topology from members.
                serde_json::json!({
                    "nodes": live_snapshot.members.iter().map(|member| {
                        let is_pending = pending.contains(console_member_console_identity(member));
                        let mut node = if is_pending {
                            pending_topology_node(member)
                        } else {
                            let addressable = member.state == "active" && member
                                .labels
                                .get("addressable")
                                .map(|value| value != "false")
                                .unwrap_or(true);
                            serde_json::json!({
                                "identity": member.agent_identity,
                                "label": console_member_display_name(member),
                                "role": member.role,
                                "state": member.state,
                                "wired_to": member.wired_to,
                                "addressable": addressable,
                            })
                        };
                        if !is_pending && let Some(group) = live_snapshot.presentation_groups.get(&member.agent_identity) {
                            node["presentation_group"] = Value::String(group.clone());
                        }
                        name_entry_member(&mut node, live_snapshot, member);
                        node
                    }).collect::<Vec<_>>(),
                    "node_count": live_snapshot.members.len(),
                })
            }
        },
        "health_overview": {
            "panel_id": "console.health_overview",
            "title": "Health",
            "schema_version": "1",
            "refresh": {
                "mode": "poll",
                "interval_ms": 5000,
            },
            "source_method": if is_aggregate_console { "meta/console/list_identities" } else { "meta/status" },
            "activity_source_method": if is_aggregate_console { Value::Null } else { serde_json::json!(EVENTS_SUBSCRIBE_METHOD) },
            "activity_source_route": if is_aggregate_console { serde_json::json!("/console/timeline/stream") } else { Value::Null },
            "refresh_policy": {
                "mode": "pull_and_stream",
                "poll_interval_ms": 5000,
            },
            "status_contract": {
                "running_field": "running",
                "loaded_modules_field": "loaded_modules",
            },
            "live_snapshot": {
                "running": live_snapshot.running,
                "loaded_modules": &live_snapshot.loaded_modules,
                "loaded_module_count": &live_snapshot.loaded_modules.len(),
                "identities": identity_status_rows,
            }
        },
        "flows": serde_json::json!({
            "panel_id": "console.flows",
            "title": "Flows",
            "schema_version": "1",
            "available": false,
            "reason": "static flow scheduling is not exposed; use the durable schedule service and schedule tools",
        }),
        "session_history": if has_mob {
            serde_json::json!({
                "panel_id": "console.session_history",
                "title": "Session History",
                "schema_version": "1",
                "refresh": {
                    "mode": "poll",
                    "interval_ms": 5000,
                },
                "source_method": "meta/console/query_timeline",
                "transport": "rpc",
                "available": true,
                "request_contract": {
                    "session_id": "required current session id for the identity/member",
                    "offset": "optional message offset from the start of the transcript",
                    "limit": "optional max messages to return",
                },
                "response_contract": {
                    "success": "result is SessionHistoryPage {session_id, message_count, offset, limit, has_more, messages}",
                }
            })
        } else {
            serde_json::json!({
                "panel_id": "console.session_history",
                "title": "Session History",
                "schema_version": "1",
                "refresh": {
                    "mode": "poll",
                    "interval_ms": 5000,
                },
                "available": false,
                "reason": "session history is projected through the console timeline",
            })
        }
    });
    if let Some(unobserved) = &live_snapshot.unobserved {
        body["health_overview"]["live_snapshot"]["unobserved"] = unobserved.to_value();
    }
    // The team the topology shows, by the id of the mob whose members are its
    // nodes. Without it the console names no team.
    if let Some(mob_id) = &live_snapshot.mob_id {
        body["topology"]["live_snapshot"]["mob_id"] = Value::String(mob_id.clone());
    }
    // Every mob the caller may see: the console lists the roster by mob and
    // narrows the topology to the mob the person chooses.
    if !live_snapshot.mobs.is_empty() {
        body["topology"]["live_snapshot"]["mobs"] =
            serde_json::to_value(&live_snapshot.mobs).unwrap_or(Value::Null);
    }
    if let Some(fetch_timeout_ms) = console_policy.fetch_timeout_ms {
        body["console_policy"] = serde_json::json!({
            "fetch_timeout_ms": fetch_timeout_ms,
        });
    }
    if is_read_only && let Some(object) = body.as_object_mut() {
        let policy = object
            .entry("console_policy")
            .or_insert_with(|| serde_json::json!({}));
        policy["read_only"] = Value::Bool(true);
    }
    body
}

fn build_identity_status_rows(sidebar_agents: &[Value], pending: &BTreeSet<String>) -> Vec<Value> {
    sidebar_agents
        .iter()
        .map(|agent| {
            let identity = agent
                .get("identity")
                .and_then(Value::as_str)
                .or_else(|| agent.get("member_id").and_then(Value::as_str))
                .unwrap_or_default();
            let display_name = agent
                .get("label")
                .and_then(Value::as_str)
                .filter(|label| *label != identity);
            let role = agent.get("role").and_then(Value::as_str);
            let state = agent
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let labels = agent
                .get("labels")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            let addressability = if agent
                .get("addressable")
                .and_then(Value::as_bool)
                .unwrap_or(true)
            {
                "addressable"
            } else {
                "internal_only"
            };
            let mut row = serde_json::json!({
                "identity": identity,
                "state": state,
                "addressability": addressability,
                "labels": labels,
            });
            if let Some(display_name) = display_name {
                row["display_name"] = Value::String(display_name.to_string());
            }
            if let Some(role) = role {
                row["role"] = Value::String(role.to_string());
            }
            if let Some(group) = agent.get("presentation_group") {
                row["presentation_group"] = group.clone();
            }
            if let Some(generation) = agent.get("generation").and_then(Value::as_u64) {
                row["generation"] = Value::from(generation);
            }
            // Machine-owned liveness projection (meerkat 0.7.29+, ask 14).
            if let Some(progress) = agent.get("progress").filter(|value| !value.is_null()) {
                row["progress"] = progress.clone();
            }
            if let Some(response_phase) = agent.get("response_phase") {
                row["response_phase"] = response_phase.clone();
            }
            if let Some(at) = agent.get("last_activity_ms").and_then(Value::as_u64) {
                row["last_activity_ms"] = Value::from(at);
            }
            if let Some(model_capabilities) = agent.get("model_capabilities") {
                row["model_capabilities"] = model_capabilities.clone();
            }
            if let Some(session_id) = agent.get("session_id").and_then(Value::as_str) {
                row["session_id"] = Value::String(session_id.to_string());
            }
            if pending.contains(identity) {
                row["unobserved"] = unobserved_marker(
                    UnobservedReason::RefreshPending,
                    PENDING_IDENTITY_STATUS_WITHHELD_FIELDS,
                );
            }
            row
        })
        .collect()
}

fn split_path_and_query(path: &str) -> (&str, BTreeMap<String, String>) {
    let (base, query) = path.split_once('?').unwrap_or((path, ""));
    let mut params = BTreeMap::new();
    for part in query.split('&') {
        if part.is_empty() {
            continue;
        }
        let (k, v) = part.split_once('=').unwrap_or((part, ""));
        if !k.is_empty() {
            params.insert(k.to_string(), v.to_string());
        }
    }
    (base, params)
}

fn resolve_console_auth(
    decisions: &RuntimeDecisionState,
    explicit_auth: Option<&ConsoleAccessRequest>,
    query_params: &BTreeMap<String, String>,
) -> Result<Option<ConsoleAccessRequest>, ConsoleAuthResolutionError> {
    if let Some(auth) = explicit_auth {
        return Ok(Some(auth.clone()));
    }

    if !decisions.console.require_app_auth {
        return Ok(None);
    }

    // Check query-param auth_token (also used as the bearer-header injection
    // point by the HTTP handler — see console_json_handler).
    match query_params.get("auth_token") {
        Some(token) => resolve_console_auth_from_token(decisions, token).map(Some),
        None => Ok(None),
    }
}

/// Extract a bearer token from an `Authorization: Bearer <token>` header value.
pub fn extract_bearer_token_from_header(header_value: &str) -> Option<&str> {
    let token = header_value.strip_prefix("Bearer ")?;
    if token.is_empty() { None } else { Some(token) }
}

/// Validate a bearer token against the console's trusted OIDC config AND
/// the email allowlist / provider policy (via `enforce_console_route_access`).
/// Returns `true` only if the token is valid AND the caller is authorized.
/// Applies no session fence; use the routers a [`crate::UnifiedRuntime`] builds,
/// or the `_under_session_fences` variant
/// ([`crate::runtime::validate_console_token_under_session_fences`]).
pub fn validate_console_token(decisions: &RuntimeDecisionState, token: &str) -> bool {
    validate_console_token_under_session_fences(decisions, &ConsoleSessionFences::detached(), token)
}

/// [`validate_console_token`] under the Console's session fence record: a
/// token issued before its principal's fence or its login's (a sign-out of
/// that login, or of the principal's older logins), or carrying no `iat`
/// once either is set, is not valid.
pub fn validate_console_token_under_session_fences(
    decisions: &RuntimeDecisionState,
    fences: &ConsoleSessionFences,
    token: &str,
) -> bool {
    resolve_authorized_console_auth_from_token(decisions, fences, token).is_some()
}

pub(crate) fn resolve_authorized_console_auth_from_token(
    decisions: &RuntimeDecisionState,
    fences: &ConsoleSessionFences,
    token: &str,
) -> Option<ConsoleAccessRequest> {
    accept_console_token_at(decisions, fences, token, SystemTime::now())
        .map(|verified| verified.access_request())
}

/// A caller the Console resolved from a token it verified and authorized.
#[derive(Clone)]
pub(crate) struct ResolvedConsoleCaller {
    /// The access principal and provider classification the Console's
    /// policy checked.
    pub(crate) auth: ConsoleAccessRequest,
    /// The issuer the token verified against: the Console's trusted OIDC
    /// issuer, as the verification used it.
    pub(crate) issuer: String,
    /// The verified human behind the token, when there is one.
    pub(crate) human: Option<AuthenticatedConsoleHuman>,
    /// The verification the token passed, kept so the caller can be
    /// verified again while it acts.
    pub(crate) verification: ConsoleCallerVerification,
}

/// Resolve the caller of a token the Console verifies and authorizes now,
/// under the Console's session fence record.
pub(crate) fn resolve_authorized_console_caller_from_token(
    decisions: &RuntimeDecisionState,
    fences: &ConsoleSessionFences,
    token: &str,
) -> Option<ResolvedConsoleCaller> {
    resolve_authorized_console_caller_from_token_at(decisions, fences, token, SystemTime::now())
}

/// [`resolve_authorized_console_caller_from_token`] with the verifier's
/// clock read as `now`.
pub(crate) fn resolve_authorized_console_caller_from_token_at(
    decisions: &RuntimeDecisionState,
    fences: &ConsoleSessionFences,
    token: &str,
    now: SystemTime,
) -> Option<ResolvedConsoleCaller> {
    // Taken before the acceptance reads the fence, so a fence the
    // acceptance did not see has moved the record past it.
    let fence_revision = fences.revision();
    let VerifiedConsoleToken {
        caller,
        login: _,
        expires_at_epoch_seconds,
        issued_at_epoch_seconds: _,
        accepted_from_epoch_seconds,
        refused_from_epoch_seconds,
        refused_from,
    } = accept_console_token_at(decisions, fences, token, now)?;
    let verification = ConsoleCallerVerification {
        retained: Arc::new(RetainedConsoleVerification {
            decisions: decisions.clone(),
            fences: fences.clone(),
            fence_revision,
            credential: ConsoleCredential::Login(token.to_string()),
            caller: caller.clone(),
            accepted_from_epoch_seconds,
            refused_from_epoch_seconds,
            refused_from,
        }),
    };
    let ConsoleTokenCaller {
        principal,
        provider,
        issuer,
        human,
    } = caller;
    let human = human.map(|human| AuthenticatedConsoleHuman {
        provider: provider.clone(),
        issuer: issuer.clone(),
        subject: human.subject,
        expires_at_epoch_seconds,
        token_digest: {
            use sha2::Digest as _;
            sha2::Sha256::digest(token.as_bytes()).into()
        },
        login_scope: human.login_scope,
        verification: Some(verification.clone()),
    });
    Some(ResolvedConsoleCaller {
        auth: ConsoleAccessRequest {
            provider,
            email: principal,
        },
        issuer,
        human,
        verification,
    })
}

/// The verification a Console caller's token passed, kept so the caller
/// can be verified again later by the same verifier: by a governed send
/// after its awaits, and by a stream for as long as it stays open. Only the
/// verifier builds one. Ordinary callers retain the accepted token.
/// A personal MCP grant keeps only the verified identity, fence keys
/// and a revocable lease. Neither credential appears in formatting.
#[derive(Clone)]
pub(crate) struct ConsoleCallerVerification {
    retained: Arc<RetainedConsoleVerification>,
}

/// The accepted token, the Console decisions that verified it, the
/// Console's live session fence record, and what that verification found.
struct RetainedConsoleVerification {
    decisions: RuntimeDecisionState,
    /// The record itself, shared with every route: a fence set after the
    /// token was accepted is read at the next verification.
    fences: ConsoleSessionFences,
    /// The record's revision when the acceptance began.
    fence_revision: u64,
    credential: ConsoleCredential,
    caller: ConsoleTokenCaller,
    /// The first whole second since the epoch the verifier accepts the
    /// token in on time.
    accepted_from_epoch_seconds: u64,
    /// The first whole second since the epoch the verifier refuses the
    /// token on its expiry; `None` without `exp`.
    refused_from_epoch_seconds: Option<u64>,
    refused_from: Option<SystemTime>,
}

/// A delegated MCP request retains the verified identity and login fence
/// key, never the original sign-in bearer. Its issuer and verifier belong
/// to one immutable router. Dropping its grant prevents later admissions.
enum ConsoleCredential {
    Login(String),
    ScopedMcp {
        key: String,
        id: String,
        can_decide: bool,
    },
    PersonalMcp {
        verified: Box<VerifiedConsoleToken>,
        active: std::sync::Weak<()>,
    },
}

impl ResolvedConsoleCaller {
    pub(crate) fn accepts_grant(
        decisions: &RuntimeDecisionState,
        grant: &crate::auth::mcp::PersonalGrant,
    ) -> Option<()> {
        let oidc = &decisions.trusted_oidc;
        if decisions.console.read_only
            || oidc.shared_account_tokens
            || grant.provider == AuthProvider::ServiceIdentity
            || grant.subject.trim().is_empty()
            || oidc.audience != grant.audience
            || oidc.require_verified_email != grant.require_verified_email
            || parse_oidc_discovery_json(&oidc.discovery_json).ok()?.issuer != grant.issuer
            || crate::gateway_composition::ConsoleAuthPosture::of(decisions)
                != crate::gateway_composition::ConsoleAuthPosture::Enforced
        {
            return None;
        }
        crate::decisions::enforce_console_route_access(
            &decisions.auth,
            &decisions.console,
            &ConsoleAccessRequest {
                email: grant.principal.clone(),
                provider: grant.provider.clone(),
            },
        )
        .ok()?;
        Some(())
    }

    /// Rebuild the caller of an independent personal credential from a
    /// trusted session record. Only MCP admits these credentials. No signed
    /// login association is claimed, and a deployment that changed its
    /// trust boundary must not adopt a previous issuer's delegations.
    pub(crate) fn scoped_mcp(
        decisions: &RuntimeDecisionState,
        fences: &ConsoleSessionFences,
        grant: &crate::auth::mcp::PersonalGrant,
        key: String,
        digest: [u8; 32],
    ) -> Option<Self> {
        Self::accepts_grant(decisions, grant)?;
        let refused_from = match grant.expires_at {
            Some(expiry) => Some(UNIX_EPOCH.checked_add(std::time::Duration::from_secs(expiry))?),
            None => None,
        };
        let verification = ConsoleCallerVerification {
            retained: Arc::new(RetainedConsoleVerification {
                decisions: decisions.clone(),
                fences: fences.clone(),
                fence_revision: fences.revision(),
                credential: ConsoleCredential::ScopedMcp {
                    key,
                    id: grant.id.clone(),
                    can_decide: grant
                        .permissions
                        .contains(&crate::auth::mcp::Permission::ApprovalsDecide),
                },
                caller: ConsoleTokenCaller {
                    principal: grant.principal.clone(),
                    provider: grant.provider.clone(),
                    issuer: grant.issuer.clone(),
                    human: Some(ConsoleTokenHuman {
                        subject: grant.subject.clone(),
                        login_scope: None,
                    }),
                },
                accepted_from_epoch_seconds: grant.created_at,
                refused_from_epoch_seconds: grant.expires_at,
                refused_from,
            }),
        };
        verification.current_at(SystemTime::now())?;
        Some(Self {
            auth: ConsoleAccessRequest {
                email: grant.principal.clone(),
                provider: grant.provider.clone(),
            },
            issuer: grant.issuer.clone(),
            human: Some(AuthenticatedConsoleHuman {
                provider: grant.provider.clone(),
                issuer: grant.issuer.clone(),
                subject: grant.subject.clone(),
                expires_at_epoch_seconds: grant.expires_at,
                token_digest: digest,
                login_scope: None,
                verification: Some(verification.clone()),
            }),
            verification,
        })
    }

    /// Narrow a freshly verified human login to an expiring MCP grant.
    /// No service, shared, open or delegated caller can issue one.
    pub(crate) fn personal_mcp(
        mut self,
        active: std::sync::Weak<()>,
        digest: [u8; 32],
        now: SystemTime,
    ) -> Option<(Self, u64)> {
        let retained = &*self.verification.retained;
        let ConsoleCredential::Login(token) = &retained.credential else {
            return None;
        };
        if !retained.decisions.console.require_app_auth || retained.decisions.console.read_only {
            return None;
        }
        let human = self.human.as_mut()?;
        let verified = admit_console_token_at(&retained.decisions, &retained.fences, token, now)?;
        let issued = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
        let expires = verified
            .expires_at_epoch_seconds?
            .min(issued.checked_add(3600)?);
        if expires <= issued || verified.caller != retained.caller {
            return None;
        }
        let verification = ConsoleCallerVerification {
            retained: Arc::new(RetainedConsoleVerification {
                decisions: retained.decisions.clone(),
                fences: retained.fences.clone(),
                fence_revision: retained.fence_revision,
                caller: retained.caller.clone(),
                accepted_from_epoch_seconds: issued.max(verified.accepted_from_epoch_seconds),
                refused_from_epoch_seconds: Some(expires),
                refused_from: Some(
                    UNIX_EPOCH.checked_add(std::time::Duration::from_secs(expires))?,
                ),
                credential: ConsoleCredential::PersonalMcp {
                    verified: Box::new(verified),
                    active,
                },
            }),
        };
        human.token_digest = digest;
        human.expires_at_epoch_seconds = Some(expires);
        human.verification = Some(verification.clone());
        self.verification = verification;
        Some((self, expires))
    }
}

/// What a fresh verification of a still-current caller found.
pub(crate) struct CurrentConsoleCaller {
    /// The access principal the Console's access policy keys.
    pub(crate) principal: String,
    /// The first instant the verifier refuses the token; `None` when the
    /// token has no `exp`.
    pub(crate) refused_from: Option<SystemTime>,
}

impl ConsoleCallerVerification {
    pub(crate) fn mcp_token_id(&self) -> Option<&str> {
        match &self.retained.credential {
            ConsoleCredential::ScopedMcp { id, .. } => Some(id),
            _ => None,
        }
    }

    pub(crate) fn login_current(&self) -> bool {
        self.admitted_again_at(SystemTime::now())
    }

    /// The first instant the verifier refuses the token on its expiry, as
    /// the verification that accepted it computed it; `None` when the token
    /// has no `exp` and so never lapses.
    pub(crate) fn refused_from(&self) -> Option<SystemTime> {
        self.retained.refused_from
    }

    /// A receiver that changes after each change to the Console's session
    /// fence record, so a holder asks [`Self::current_at`] again whatever
    /// the token's expiry. It starts out changed when the record moved since
    /// the acceptance began: a fence set between the acceptance and the
    /// holder's start is never missed.
    pub(crate) fn session_fence_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        let mut changes = self.retained.fences.subscribe();
        let moved = *changes.borrow() != self.retained.fence_revision;
        if moved {
            changes.mark_changed();
        }
        changes
    }

    /// Verify the caller again, with the verifier's clock read as `now`.
    /// Reverify ordinary credentials against the original decisions and
    /// require the same identity. A delegated grant uses the identity
    /// verified by this router at issuance and checks its shorter lifetime
    /// and lease. Both paths enforce route access and live session fences.
    pub(crate) fn current_at(&self, now: SystemTime) -> Option<CurrentConsoleCaller> {
        let retained = &*self.retained;
        match &retained.credential {
            ConsoleCredential::Login(token) => {
                let verified =
                    accept_console_token_at(&retained.decisions, &retained.fences, token, now)?;
                if verified.caller != retained.caller {
                    return None;
                }
                Some(CurrentConsoleCaller {
                    principal: verified.caller.principal,
                    refused_from: verified.refused_from,
                })
            }
            ConsoleCredential::ScopedMcp { key, id, .. } => {
                let second = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
                let principal = &retained.caller.principal;
                let fence = retained.fences.not_before(principal);
                let current = retained.fences.read_mcp_grants(|grants| {
                    grants
                        .get(key)
                        .is_some_and(|grant| grant.id == *id && grant.active(second, fence))
                });
                if !current {
                    return None;
                }
                crate::decisions::enforce_console_route_access(
                    &retained.decisions.auth,
                    &retained.decisions.console,
                    &ConsoleAccessRequest {
                        provider: retained.caller.provider.clone(),
                        email: principal.clone(),
                    },
                )
                .ok()?;
                Some(CurrentConsoleCaller {
                    principal: principal.clone(),
                    refused_from: retained.refused_from,
                })
            }
            ConsoleCredential::PersonalMcp { verified, active } => {
                let second = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
                // The grant table owns the only strong reference. Even a
                // concurrent admission must never extend the lease.
                if active.strong_count() == 0
                    || second < retained.accepted_from_epoch_seconds
                    || second >= retained.refused_from_epoch_seconds?
                    || !passes_session_fences(&retained.fences, verified)
                {
                    return None;
                }
                crate::decisions::enforce_console_route_access(
                    &retained.decisions.auth,
                    &retained.decisions.console,
                    &verified.access_request(),
                )
                .ok()?;
                Some(CurrentConsoleCaller {
                    principal: verified.caller.principal.clone(),
                    refused_from: retained.refused_from,
                })
            }
        }
    }

    /// Whether the caller is still current at `now` by the rule of
    /// [`Self::current_at`], without the acceptance's record write: the
    /// same acceptance and the same caller, and nothing written.
    fn admitted_again_at(&self, now: SystemTime) -> bool {
        let retained = &*self.retained;
        // Host consent evidence specifically attests an interactive login.
        // Console approval delegation never extends to host consent.
        let ConsoleCredential::Login(token) = &retained.credential else {
            return false;
        };
        admit_console_token_at(&retained.decisions, &retained.fences, token, now)
            .is_some_and(|verified| verified.caller == retained.caller)
    }

    /// Sign the caller out of the login its token belongs to, with the
    /// verifier's clock read as `now`: the issuer's `sid` when the token
    /// carries one, else the token alone. The caller must still be current
    /// by the rule of [`Self::current_at`]. From then on the Console refuses
    /// every token of that login issued before the later of `now` and the
    /// token's own `iat`, plus the verifier's clock leeway, so the token
    /// that signed out is always refused; a token the issuer signs into the
    /// same login later (a sign-in again) is accepted. The caller's other
    /// logins, and its principal's fence, are untouched.
    pub(crate) fn sign_out_at(
        &self,
        now: SystemTime,
    ) -> Result<ConsoleSignedOut, ConsoleSignOutError> {
        let retained = &*self.retained;
        let ConsoleCredential::Login(token) = &retained.credential else {
            return Err(ConsoleSignOutError::NotCurrent);
        };
        let verified = admit_console_token_at(&retained.decisions, &retained.fences, token, now)
            .filter(|verified| verified.caller == retained.caller)
            .ok_or(ConsoleSignOutError::NotCurrent)?;
        let now = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let not_before = verified
            .issued_at_epoch_seconds
            .map_or(now, |issued_at| issued_at.max(now));
        // A login that is one token refuses nothing more once that token
        // expired; a `sid` login may get tokens for as long as the issuer's
        // own login lasts.
        let token_refused_from = match verified.login.kind {
            ConsoleLoginKind::Session => None,
            ConsoleLoginKind::Token => verified.refused_from_epoch_seconds,
        };
        let not_before_epoch_seconds = retained
            .fences
            .sign_out_login(
                &verified.caller.principal,
                &verified.login.key,
                not_before,
                token_refused_from,
            )
            .map_err(ConsoleSignOutError::Fences)?;
        Ok(ConsoleSignedOut {
            login: verified.login.kind,
            not_before_epoch_seconds,
        })
    }
}

/// A login [`ConsoleCallerVerification::sign_out_at`] signed out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ConsoleSignedOut {
    /// What the login was: the issuer's `sid`, or the token alone.
    pub(crate) login: ConsoleLoginKind,
    /// The login's fence, in seconds since the epoch: its tokens issued
    /// before this instant plus the verifier's clock leeway are refused.
    pub(crate) not_before_epoch_seconds: u64,
}

/// Why a sign-out was refused, or took effect without its durability
/// confirmed
/// ([`ConsoleSessionFencesError::DurabilityUnconfirmed`](crate::auth::session_fence::ConsoleSessionFencesError::DurabilityUnconfirmed)).
#[derive(Debug)]
pub(crate) enum ConsoleSignOutError {
    /// The caller's token no longer passes the Console's acceptance: its
    /// login already ended.
    NotCurrent,
    /// The session fence record refused the sign-out or did not confirm it.
    Fences(crate::auth::session_fence::ConsoleSessionFencesError),
}

impl std::fmt::Debug for ConsoleCallerVerification {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConsoleCallerVerification")
            .field("refused_from", &self.retained.refused_from)
            .finish_non_exhaustive()
    }
}

/// The trust-domain prefix of a Console human's qualified principal: the
/// domain is this prefix followed by the exact verified OIDC issuer.
pub const CONSOLE_HUMAN_TRUST_DOMAIN_PREFIX: &str = "oidc-issuer:";

/// The qualified principal of the Console human a verified OIDC `issuer`
/// and `sub` name: a `Human` whose id is `subject`, in the trust domain
/// [`CONSOLE_HUMAN_TRUST_DOMAIN_PREFIX`] + `issuer`. The one qualification
/// of a Console human ([`AuthenticatedConsoleHuman::principal`]), also for a
/// schedule's recorded human sender.
pub(crate) fn console_human_principal(
    issuer: &str,
    subject: &str,
) -> Result<meerkat_core::PrincipalRef, meerkat_core::PrincipalContractError> {
    let domain =
        meerkat_core::TrustDomainId::new(format!("{CONSOLE_HUMAN_TRUST_DOMAIN_PREFIX}{issuer}"))?;
    meerkat_core::PrincipalRef::in_domain(
        meerkat_core::PrincipalKind::Human,
        subject.to_string(),
        domain,
    )
}

/// A human the Console authenticated from a verified OIDC token: the
/// verified issuer and `sub` (the OIDC stable identifier), the provider
/// classification and the token's expiry and digest.
///
/// Built only from a token the Console verified (signature, issuer,
/// audience, time) and authorized (allowlist and provider policy); there is
/// no other constructor and no serde. A service identity, or a token without
/// a `sub`, yields none. It identifies the caller; it grants nothing.
#[derive(Clone)]
pub struct AuthenticatedConsoleHuman {
    provider: AuthProvider,
    issuer: String,
    subject: String,
    expires_at_epoch_seconds: Option<u64>,
    token_digest: [u8; 32],
    /// The token's signed `sid`, exactly as signed: the issuer's opaque login
    /// association, when it asserts one.
    login_scope: Option<String>,
    /// The verification that accepted the token, retained so the human can
    /// be re-verified after an await ([`Self::current`]); never serialized.
    verification: Option<ConsoleCallerVerification>,
}

/// The verified Console human is no longer current: its retained token no
/// longer verifies under the verifier decisions it was accepted with (for
/// example it expired), or no longer names the same issuer and subject, or
/// the human was not built from a retained verification. An observation
/// ([`ConsoleSessionFences::observe_current_human`]) also refuses a human
/// accepted under another session fence record, an observation a fence
/// change raced, a record whose publication is unavailable, and a wall
/// clock before the epoch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleHumanNotCurrent;

impl std::fmt::Display for ConsoleHumanNotCurrent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the Console human's authentication is not current")
    }
}

impl std::error::Error for ConsoleHumanNotCurrent {}

impl PartialEq for AuthenticatedConsoleHuman {
    fn eq(&self, other: &Self) -> bool {
        self.provider == other.provider
            && self.issuer == other.issuer
            && self.subject == other.subject
            && self.expires_at_epoch_seconds == other.expires_at_epoch_seconds
            && self.token_digest == other.token_digest
            && self.login_scope == other.login_scope
    }
}

impl Eq for AuthenticatedConsoleHuman {}

impl AuthenticatedConsoleHuman {
    pub(crate) fn mcp_token_id(&self) -> Option<&str> {
        self.verification.as_ref()?.mcp_token_id()
    }

    /// Only interactive logins and credentials explicitly delegated for
    /// Console decisions can act as a decider. This does not bypass the
    /// Console's own live checks or qualify for host consent evidence.
    pub(crate) fn may_decide(&self) -> bool {
        self.verification.as_ref().is_some_and(|verification| {
            matches!(
                verification.retained.credential,
                ConsoleCredential::Login(_)
                    | ConsoleCredential::ScopedMcp {
                        can_decide: true,
                        ..
                    }
            )
        })
    }

    /// The provider classification of the verified token.
    pub fn provider(&self) -> &AuthProvider {
        &self.provider
    }

    /// The verified OIDC issuer.
    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    /// The verified OIDC `sub`.
    pub fn subject(&self) -> &str {
        &self.subject
    }

    /// The verified token's `exp`, when it has one.
    pub fn expires_at_epoch_seconds(&self) -> Option<u64> {
        self.expires_at_epoch_seconds
    }

    /// SHA-256 of the exact verified compact token, so a host can record
    /// which authentication observation it bound without retaining the
    /// token.
    pub fn token_digest(&self) -> &[u8; 32] {
        &self.token_digest
    }

    /// The opaque login association the verified issuer signed into the
    /// token (`sid`), exactly as signed; `None` when the token carries none
    /// or a malformed one (not a string, or blank). It is an issuer
    /// assertion within that issuer's namespace: not identity (see
    /// [`Self::principal`]), not a permission, and not a verdict that the
    /// login is current. A host that requires the association resolves it
    /// within its own issuer and subject, and refuses its absence; a token
    /// without one can still be a valid authenticated human.
    pub fn login_scope(&self) -> Option<&str> {
        self.login_scope.as_deref()
    }

    /// What a record keeps of the login this human authenticated in:
    /// `sha256:` and the lowercase hex SHA-256 of the signed login
    /// association ([`Self::login_scope`]), or, for a token that carries
    /// none, of its unpadded base64url digest (one login per token). It
    /// names neither the login nor the token.
    pub(crate) fn login_scope_digest(&self) -> String {
        use base64::Engine as _;
        use sha2::{Digest as _, Sha256};
        let scope = match &self.login_scope {
            Some(scope) => scope.clone(),
            None => base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(self.token_digest),
        };
        format!("sha256:{:x}", Sha256::digest(scope.as_bytes()))
    }

    /// The host authentication scope of an event this human made: the
    /// signed login association ([`Self::login_scope`]), or, for a token
    /// that carries none, its unpadded base64url digest (one login per
    /// token). Its digest is [`Self::login_scope_digest`]; a record keeps
    /// that digest and never the scope.
    pub(crate) fn authentication_scope(
        &self,
    ) -> meerkat_core::approval::consent::HostAuthenticationScope {
        use base64::Engine as _;
        meerkat_core::approval::consent::HostAuthenticationScope::new(match &self.login_scope {
            Some(scope) => scope.clone(),
            None => base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(self.token_digest),
        })
    }

    /// The human's qualified principal: a `Human` whose id is the verified
    /// `sub`, in the trust domain of the verified issuer
    /// ([`CONSOLE_HUMAN_TRUST_DOMAIN_PREFIX`] + issuer). This is the one
    /// qualification of a Console human, for the original it sends and the
    /// approvals it gives; it is never an alias of another domain's
    /// principal.
    pub fn principal(
        &self,
    ) -> Result<meerkat_core::PrincipalRef, meerkat_core::PrincipalContractError> {
        console_human_principal(&self.issuer, &self.subject)
    }

    /// Re-verify this human now, after any await, by the rule every Console
    /// caller kept for later is held to: the retained token must still
    /// verify under the verifier decisions it was accepted with (signature,
    /// issuer, audience, expiry, and that snapshot's allowlist and provider
    /// policy) and still name the same principal, provider, issuer, subject
    /// and login association. Returns the access principal (the email the
    /// Console's access policy keys) for a separate check against the live
    /// access policy. It does not observe a replaced login, nor replacement
    /// verifier, JWKS, allowlist or provider decisions made after the token
    /// was accepted. The digest and expiry alone are attribution, not
    /// current authorization.
    pub fn current(&self) -> Result<String, ConsoleHumanNotCurrent> {
        self.current_at(SystemTime::now())
    }

    /// [`Self::current`] with the verifier's clock read as `now`.
    pub(crate) fn current_at(&self, now: SystemTime) -> Result<String, ConsoleHumanNotCurrent> {
        self.verification
            .as_ref()
            .and_then(|verification| verification.current_at(now))
            .map(|current| current.principal)
            .ok_or(ConsoleHumanNotCurrent)
    }

    #[cfg(test)]
    pub(crate) fn for_test(issuer: &str, subject: &str) -> Self {
        Self {
            provider: AuthProvider::GenericOidc,
            issuer: issuer.to_string(),
            subject: subject.to_string(),
            expires_at_epoch_seconds: None,
            token_digest: [0; 32],
            login_scope: None,
            verification: None,
        }
    }
}

impl std::fmt::Debug for AuthenticatedConsoleHuman {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthenticatedConsoleHuman")
            .field("provider", &self.provider)
            .field("issuer", &self.issuer)
            .field("login_scope", &self.login_scope.is_some())
            .finish_non_exhaustive()
    }
}

/// Evidence that one Console human was current when it was observed under
/// one session fence record, for a host's human consent eligibility: the
/// human, the window of whole seconds the Console's verifier accepts its
/// token in on time, and a stamp of the record's own publication. Only
/// [`ConsoleSessionFences::observe_current_human`] builds it; it is not
/// serialized and cannot be altered.
///
/// As [`ConsentEligibility`] it samples the wall clock once, compares the
/// sampled second with the window twice and then loads the record's
/// publication once: no lock, allocation, I/O or callback. It passes only
/// when the sampled second lies in the window and no fence change of the
/// record began or committed since the observation; the human's
/// [`AuthenticatedConsoleHuman::current`] then accepts it at the sampled
/// instant too. It says nothing about any later instant: the window may
/// close right after the sample.
///
/// It is bound to the record it was observed under and to the verifier
/// decisions the human was accepted with. Replacing the record, the
/// verifier or the login does not invalidate it, so a host that can
/// replace one invalidates its own eligibility publication before the
/// replacement is visible. It proves authentication only, never the live
/// access policy, the host's eligibility policy or that the host's login is
/// still live: a host returns it only in conjunction with its own evidence
/// of those.
#[derive(Clone)]
pub struct CurrentConsoleHumanEvidence {
    human: AuthenticatedConsoleHuman,
    accepted_from_epoch_seconds: u64,
    refused_from_epoch_seconds: Option<u64>,
    stamp: LocalPublicationStamp,
}

impl CurrentConsoleHumanEvidence {
    /// The human this evidence was observed for, with the verification that
    /// accepted it: a host binds its
    /// [`principal`](AuthenticatedConsoleHuman::principal) and the exact
    /// login or token scope it names for it to the approver.
    pub fn human(&self) -> &AuthenticatedConsoleHuman {
        &self.human
    }

    /// The first whole second since the epoch the Console's verifier accepts
    /// the human's token in on time: its `nbf` less the verifier's 30 second
    /// clock leeway, or 0 when it has no `nbf`.
    pub fn accepted_from_epoch_seconds(&self) -> u64 {
        self.accepted_from_epoch_seconds
    }

    /// The first whole second since the epoch the Console's verifier refuses
    /// the human's token on time: its `exp` plus the 30 second clock leeway,
    /// plus one. `None` when the token has no `exp` (only a fence ends it)
    /// or that second is not representable.
    pub fn refused_from_epoch_seconds(&self) -> Option<u64> {
        self.refused_from_epoch_seconds
    }

    /// [`ConsentEligibility::check_current`] with the wall clock sampled as
    /// `now`: the time read first, the publication read last.
    pub(crate) fn check_current_at(&self, now: SystemTime) -> Result<(), ConsentIneligible> {
        let now = now
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ConsentIneligible)?
            .as_secs();
        if now < self.accepted_from_epoch_seconds
            || self
                .refused_from_epoch_seconds
                .is_some_and(|refused_from| now >= refused_from)
        {
            return Err(ConsentIneligible);
        }
        self.stamp.check_current().map_err(|_| ConsentIneligible)
    }
}

impl ConsentEligibility for CurrentConsoleHumanEvidence {
    fn check_current(&self) -> Result<(), ConsentIneligible> {
        self.check_current_at(SystemTime::now())
    }
}

impl std::fmt::Debug for CurrentConsoleHumanEvidence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CurrentConsoleHumanEvidence")
            .field("human", &self.human)
            .field(
                "accepted_from_epoch_seconds",
                &self.accepted_from_epoch_seconds,
            )
            .field(
                "refused_from_epoch_seconds",
                &self.refused_from_epoch_seconds,
            )
            .finish_non_exhaustive()
    }
}

impl ConsoleSessionFences {
    /// Observe that `human` is current now under this very record, by the
    /// rule [`AuthenticatedConsoleHuman::current`] applies, and return
    /// evidence a human consent decision checks again when it commits.
    ///
    /// The observation verifies the human's retained token again (signature,
    /// issuer, audience, `exp` and `nbf` within the verifier's leeway, the
    /// route policy it was accepted with, the same caller, and this record's
    /// fences for its principal and for its login, a sign-out included)
    /// under this record's publication, and writes nothing. It does no I/O;
    /// it may allocate.
    ///
    /// Refused ([`ConsoleHumanNotCurrent`]) when the human is not current or
    /// was not built from a retained verification, when it was accepted
    /// under another record (even one opened over the same file), when a
    /// fence change of this record raced the observation, when the record's
    /// publication is unavailable (a revocation panicked while it published)
    /// and when the wall clock reads before the epoch.
    ///
    /// The record to observe under is the one the Console verifies tokens
    /// against: take it from the resolver a host's routes receive
    /// ([`crate::ConsoleViewerResolver::session_fences`]).
    pub fn observe_current_human(
        &self,
        human: &AuthenticatedConsoleHuman,
    ) -> Result<CurrentConsoleHumanEvidence, ConsoleHumanNotCurrent> {
        self.observe_current_human_at(human, SystemTime::now())
    }

    /// [`Self::observe_current_human`] with the wall clock read as `now`.
    pub(crate) fn observe_current_human_at(
        &self,
        human: &AuthenticatedConsoleHuman,
        now: SystemTime,
    ) -> Result<CurrentConsoleHumanEvidence, ConsoleHumanNotCurrent> {
        let verification = human.verification.as_ref().ok_or(ConsoleHumanNotCurrent)?;
        let retained = &*verification.retained;
        if !retained.fences.is_same_record(self) {
            return Err(ConsoleHumanNotCurrent);
        }
        // The verifier reads a clock before the epoch as the epoch; the
        // evidence refuses it.
        now.duration_since(UNIX_EPOCH)
            .map_err(|_| ConsoleHumanNotCurrent)?;
        let (current, stamp) = self
            .publication()
            .observe(|| {
                let current = verification.admitted_again_at(now);
                self.human_observed();
                current
            })
            .map_err(|_| ConsoleHumanNotCurrent)?;
        if !current {
            return Err(ConsoleHumanNotCurrent);
        }
        Ok(CurrentConsoleHumanEvidence {
            human: human.clone(),
            accepted_from_epoch_seconds: retained.accepted_from_epoch_seconds,
            refused_from_epoch_seconds: retained.refused_from_epoch_seconds,
            stamp,
        })
    }

    /// Where an observation of a Console human stands after its
    /// re-verification and before its publication stamp is validated: a
    /// test probe of the record runs here.
    fn human_observed(&self) {
        #[cfg(test)]
        self.run_probe(FenceProbeStage::HumanObserved);
    }
}

fn resolve_console_auth_from_token(
    decisions: &RuntimeDecisionState,
    token: &str,
) -> Result<ConsoleAccessRequest, ConsoleAuthResolutionError> {
    verify_console_token_at(decisions, token, SystemTime::now())
        .map(|verified| verified.access_request())
}

/// The session fence check of the REST routes' query-parameter token: when
/// the request resolved through a token (no explicit caller, on a console
/// that requires sign-in), that token must also pass its principal's session
/// fence and its login's, read from the record as it is now.
fn check_query_token_session_fence(
    decisions: &RuntimeDecisionState,
    fences: &ConsoleSessionFences,
    explicit_auth: Option<&ConsoleAccessRequest>,
    query_params: &BTreeMap<String, String>,
) -> Result<(), ConsoleAuthResolutionError> {
    if explicit_auth.is_some() || !decisions.console.require_app_auth {
        return Ok(());
    }
    let Some(token) = query_params.get("auth_token") else {
        return Ok(());
    };
    let verified = verify_console_token_at(decisions, token, SystemTime::now())?;
    if passes_session_fences(fences, &verified) {
        Ok(())
    } else {
        Err(ConsoleAuthResolutionError::SessionRevoked)
    }
}

/// The clock skew, in seconds, the Console's verifier allows on a token's
/// `exp` and `nbf`.
const CONSOLE_TOKEN_LEEWAY_SECONDS: u64 = 30;

/// The first whole second since the epoch the Console's verifier refuses a
/// token that expires at `exp` (seconds since the epoch). Validation refuses
/// `exp < now - leeway` on whole seconds, so it accepts the token through
/// second `exp + leeway` and refuses it from the next. `None` when that
/// second is not representable: the verifier never refuses the token on
/// time.
fn console_token_refused_from_epoch_seconds(exp: u64) -> Option<u64> {
    exp.checked_add(CONSOLE_TOKEN_LEEWAY_SECONDS)?
        .checked_add(1)
}

/// The first instant the Console's verifier refuses a token that expires at
/// `exp`: [`console_token_refused_from_epoch_seconds`] as an instant. `None`
/// when that instant is not representable.
fn console_token_refused_from(exp: u64) -> Option<SystemTime> {
    UNIX_EPOCH.checked_add(Duration::from_secs(
        console_token_refused_from_epoch_seconds(exp)?,
    ))
}

/// The first whole second since the epoch the Console's verifier accepts a
/// token that is not valid before `nbf` (seconds since the epoch) in.
/// Validation refuses `nbf > now + leeway` on whole seconds, so it accepts
/// the token from second `nbf - leeway`; from the epoch without `nbf`.
fn console_token_accepted_from_epoch_seconds(nbf: Option<u64>) -> u64 {
    nbf.map_or(0, |nbf| nbf.saturating_sub(CONSOLE_TOKEN_LEEWAY_SECONDS))
}

/// Whether a token issued at `issued_at` (its `iat`, seconds since the
/// epoch) passes a session fence `not_before`: its principal's, or its
/// login's. With no fence every token passes. Under a fence a token passes
/// only when it says it was issued at least the verifier's clock leeway
/// after the fence: an issuer whose clock runs up to that much ahead cannot
/// mint a token before the fence that passes it. A token without `iat`
/// never passes a fence.
fn session_fence_admits(not_before: Option<u64>, issued_at: Option<u64>) -> bool {
    match not_before {
        None => true,
        Some(not_before) => issued_at
            .is_some_and(|issued_at| issued_at >= session_fence_first_accepted_iat(not_before)),
    }
}

/// The earliest `iat` a token passes a session fence set at `not_before`
/// with: the fence plus the verifier's clock leeway.
pub(crate) fn session_fence_first_accepted_iat(not_before: u64) -> u64 {
    not_before.saturating_add(CONSOLE_TOKEN_LEEWAY_SECONDS)
}

/// Who a Console token verified as. A later verification of the same token
/// must find the same caller for it to stay current.
#[derive(Clone, PartialEq)]
struct ConsoleTokenCaller {
    /// The access principal: the email, or the `sub` where the issuer may
    /// leave the email out.
    principal: String,
    provider: AuthProvider,
    /// The issuer the token verified against.
    issuer: String,
    /// The Console human, when the token names one.
    human: Option<ConsoleTokenHuman>,
}

/// The verified `sub` and signed login association of a Console human.
#[derive(Clone, PartialEq)]
struct ConsoleTokenHuman {
    subject: String,
    login_scope: Option<String>,
}

/// What one verification of a Console token found.
struct VerifiedConsoleToken {
    caller: ConsoleTokenCaller,
    /// The login the token belongs to, which its login's fence is read for.
    login: ConsoleLogin,
    expires_at_epoch_seconds: Option<u64>,
    /// The token's `iat`, which its principal's and its login's session
    /// fences are compared with.
    issued_at_epoch_seconds: Option<u64>,
    /// The first whole second since the epoch the verifier accepts the
    /// token in on time (from its `nbf`).
    accepted_from_epoch_seconds: u64,
    /// The first whole second since the epoch the verifier refuses the
    /// token on its expiry.
    refused_from_epoch_seconds: Option<u64>,
    /// The first instant the verifier refuses the token on its expiry.
    refused_from: Option<SystemTime>,
}

impl VerifiedConsoleToken {
    fn access_request(&self) -> ConsoleAccessRequest {
        ConsoleAccessRequest {
            provider: self.caller.provider.clone(),
            email: self.caller.principal.clone(),
        }
    }
}

/// The login a Console token belongs to: the issuer's signed `sid` when the
/// token carries a non-blank one, every token the issuer signs into that
/// login, else the token alone, as its issuer signed it. The session fence
/// record keys it by `key`, a digest that names neither the `sid` nor the
/// token.
#[derive(Clone)]
struct ConsoleLogin {
    key: String,
    kind: ConsoleLoginKind,
}

/// What a Console login is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConsoleLoginKind {
    /// The issuer's login association (`sid`).
    Session,
    /// A token without `sid`: a login of its own.
    Token,
}

impl ConsoleLogin {
    /// The login of `token`, verified against `issuer`, whose signed `sid`
    /// is `session_id`. A token without `sid` is keyed by what its issuer
    /// signed, its JWS signing input (header and claims), never by its
    /// signature: an ES256 signature `(r, s)` also verifies as `(r, n - s)`,
    /// and both encodings are the same token.
    fn of(issuer: &str, session_id: Option<&str>, token: &str) -> Self {
        use sha2::{Digest, Sha256};
        let (kind, login) = match session_id.filter(|sid| !sid.trim().is_empty()) {
            Some(sid) => (
                ConsoleLoginKind::Session,
                serde_json::json!(["session", issuer, sid]),
            ),
            None => {
                let signed = token.rsplit_once('.').map_or(token, |(signed, _)| signed);
                (
                    ConsoleLoginKind::Token,
                    serde_json::json!(["token", issuer, signed]),
                )
            }
        };
        let digest = Sha256::digest(
            serde_json::json!(["meta-console-login-v1", login])
                .to_string()
                .as_bytes(),
        );
        Self {
            key: format!("console-login:v1:{digest:x}"),
            kind,
        }
    }
}

/// The Console's acceptance of a token, with its clock read as `now`: the
/// token verifies, the Console's route policy (allowlist and provider
/// policy) admits the caller it names, and the token passes that caller's
/// session fence and its login's, read from the record as it is now. A
/// token caller is accepted here at its request, and every time it is
/// verified again while it acts. An accepted token without `exp` lists its
/// principal as non-expiring in the record.
fn accept_console_token_at(
    decisions: &RuntimeDecisionState,
    fences: &ConsoleSessionFences,
    token: &str,
    now: SystemTime,
) -> Option<VerifiedConsoleToken> {
    let verified = admit_console_token_at(decisions, fences, token, now)?;
    if verified.expires_at_epoch_seconds.is_none() {
        fences.note_non_expiring(&verified.caller.principal);
    }
    Some(verified)
}

/// [`accept_console_token_at`] without its record write: the same
/// acceptance, which writes nothing, so an observation that must not write
/// can run it.
fn admit_console_token_at(
    decisions: &RuntimeDecisionState,
    fences: &ConsoleSessionFences,
    token: &str,
    now: SystemTime,
) -> Option<VerifiedConsoleToken> {
    let verified = verify_console_token_at(decisions, token, now).ok()?;
    crate::decisions::enforce_console_route_access(
        &decisions.auth,
        &decisions.console,
        &verified.access_request(),
    )
    .ok()?;
    passes_session_fences(fences, &verified).then_some(verified)
}

/// Whether a verified token passes the Console's session fence record as
/// it is now: its principal's fence and the fence of its login, each by the
/// rule of [`session_fence_admits`].
fn passes_session_fences(fences: &ConsoleSessionFences, verified: &VerifiedConsoleToken) -> bool {
    let principal = verified.caller.principal.as_str();
    let issued_at = verified.issued_at_epoch_seconds;
    session_fence_admits(fences.not_before(principal), issued_at)
        && session_fence_admits(
            fences.login_not_before(principal, &verified.login.key),
            issued_at,
        )
}

/// Verify a Console token against the trusted OIDC configuration, with the
/// verifier's clock read as `now`: signature, issuer, audience, and `exp`
/// and `nbf` within [`CONSOLE_TOKEN_LEEWAY_SECONDS`].
fn verify_console_token_at(
    decisions: &RuntimeDecisionState,
    token: &str,
    now: SystemTime,
) -> Result<VerifiedConsoleToken, ConsoleAuthResolutionError> {
    if decisions.trusted_oidc.audience.trim().is_empty() {
        return Err(ConsoleAuthResolutionError::InvalidTrustedOidcConfig);
    }

    let discovery = parse_oidc_discovery_json(&decisions.trusted_oidc.discovery_json)
        .map_err(|_| ConsoleAuthResolutionError::InvalidTrustedOidcConfig)?;
    let jwks = parse_jwks_json(&decisions.trusted_oidc.jwks_json)
        .map_err(|_| ConsoleAuthResolutionError::InvalidTrustedOidcConfig)?;
    let header =
        inspect_jwt_header(token).map_err(|_| ConsoleAuthResolutionError::InvalidTokenHeader)?;

    if header.alg == "HS256"
        && !hs256_allowed_for_development_issuer(&discovery.issuer, &discovery.jwks_uri)
    {
        return Err(ConsoleAuthResolutionError::Hs256NotAllowed);
    }

    let key = select_jwk_for_token(&jwks, header.kid.as_deref(), &header.alg)
        .map_err(|_| ConsoleAuthResolutionError::JwksKeyNotFound)?;
    let verification_key = build_jwt_verification_key(key, &header.alg)
        .map_err(|_| ConsoleAuthResolutionError::InvalidJwksKeyMaterial)?;

    let now_epoch_seconds = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let claims = validate_jwt_with_verification_key(
        token,
        &verification_key,
        &JwtClaimsValidationConfig {
            issuer: Some(discovery.issuer.clone()),
            audience: Some(decisions.trusted_oidc.audience.clone()),
            now_epoch_seconds,
            leeway_seconds: CONSOLE_TOKEN_LEEWAY_SECONDS,
        },
    )
    .map_err(|_| ConsoleAuthResolutionError::InvalidToken)?;

    let principal = if decisions.trusted_oidc.require_verified_email {
        // A public issuer mints tokens for unverified addresses too, and the
        // allowlist compares addresses: require the claim and never let a
        // `sub` stand in for one.
        let email = claims
            .email
            .ok_or(ConsoleAuthResolutionError::MissingTokenIdentity)?;
        if claims.email_verified != Some(true) {
            return Err(ConsoleAuthResolutionError::EmailNotVerified);
        }
        email
    } else {
        claims
            .email
            .clone()
            .or(claims.subject.clone())
            .ok_or(ConsoleAuthResolutionError::MissingTokenIdentity)?
    };
    let provider =
        if claims.actor_type.as_deref() == Some("service") || principal.starts_with("svc:") {
            AuthProvider::ServiceIdentity
        } else {
            match claims.provider.as_deref() {
                Some("google_oauth") => AuthProvider::GoogleOAuth,
                Some("github_oauth") => AuthProvider::GitHubOAuth,
                Some("generic_oidc") => AuthProvider::GenericOidc,
                _ => AuthProvider::GenericOidc,
            }
        };
    // The login is every caller's, a human's or not: a sign-out ends it.
    let login = ConsoleLogin::of(&discovery.issuer, claims.session_id.as_deref(), token);
    // Only a verified human `sub`, taken from the accepted claims (never
    // from the email-first access principal above), under a nonempty
    // verified issuer, is a Console human; a service identity never is,
    // whatever claims it carries.
    let human = match (&provider, claims.subject) {
        (AuthProvider::ServiceIdentity, _) | (_, None) => None,
        // A shared-account issuer's `sub` names an account many people may
        // hold, never one person.
        _ if decisions.trusted_oidc.shared_account_tokens => None,
        (_, Some(subject)) if subject.trim().is_empty() => None,
        _ if discovery.issuer.trim().is_empty() => None,
        (_, Some(subject)) => Some(ConsoleTokenHuman {
            subject,
            // Exactly as signed; a blank one is no usable association.
            login_scope: claims.session_id.filter(|scope| !scope.trim().is_empty()),
        }),
    };

    Ok(VerifiedConsoleToken {
        caller: ConsoleTokenCaller {
            principal,
            provider,
            issuer: discovery.issuer,
            human,
        },
        login,
        expires_at_epoch_seconds: claims.expires_at_epoch_seconds,
        issued_at_epoch_seconds: claims.issued_at_epoch_seconds,
        accepted_from_epoch_seconds: console_token_accepted_from_epoch_seconds(
            claims.not_before_epoch_seconds,
        ),
        refused_from_epoch_seconds: claims
            .expires_at_epoch_seconds
            .and_then(console_token_refused_from_epoch_seconds),
        refused_from: claims
            .expires_at_epoch_seconds
            .and_then(console_token_refused_from),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ConsoleAuthResolutionError {
    InvalidTrustedOidcConfig,
    InvalidTokenHeader,
    JwksKeyNotFound,
    InvalidJwksKeyMaterial,
    InvalidToken,
    MissingTokenIdentity,
    Hs256NotAllowed,
    EmailNotVerified,
    /// The token was issued before its principal's session fence, or before
    /// its login's.
    SessionRevoked,
}

fn console_auth_error_reason(error: &ConsoleAuthResolutionError) -> &'static str {
    match error {
        ConsoleAuthResolutionError::InvalidTrustedOidcConfig => "invalid_trusted_oidc_config",
        ConsoleAuthResolutionError::InvalidTokenHeader => "invalid_token_header",
        ConsoleAuthResolutionError::JwksKeyNotFound => "jwks_key_not_found",
        ConsoleAuthResolutionError::InvalidJwksKeyMaterial => "invalid_jwks_key_material",
        ConsoleAuthResolutionError::InvalidToken => "invalid_token",
        ConsoleAuthResolutionError::MissingTokenIdentity => "missing_token_identity",
        ConsoleAuthResolutionError::Hs256NotAllowed => "hs256_not_allowed",
        ConsoleAuthResolutionError::EmailNotVerified => "email_not_verified",
        ConsoleAuthResolutionError::SessionRevoked => "session_revoked",
    }
}

fn hs256_allowed_for_development_issuer(issuer: &str, jwks_uri: &str) -> bool {
    match (extract_uri_host(issuer), extract_uri_host(jwks_uri)) {
        (Some(issuer_host), Some(jwks_host)) => {
            is_development_host(issuer_host) && is_development_host(jwks_host)
        }
        _ => false,
    }
}

fn extract_uri_host(uri: &str) -> Option<&str> {
    let after_scheme = uri.split_once("://").map_or(uri, |(_, rest)| rest);
    let authority_with_path = after_scheme.split('/').next()?;
    let authority = authority_with_path
        .rsplit('@')
        .next()
        .unwrap_or(authority_with_path);
    if authority.is_empty() {
        return None;
    }

    if let Some(stripped) = authority.strip_prefix('[') {
        let (ipv6_host, _) = stripped.split_once(']')?;
        return if ipv6_host.is_empty() {
            None
        } else {
            Some(ipv6_host)
        };
    }

    let host = authority
        .split_once(':')
        .map_or(authority, |(hostname, _)| hostname);
    if host.is_empty() { None } else { Some(host) }
}

fn is_development_host(host: &str) -> bool {
    let lowercase = host.to_ascii_lowercase();
    lowercase == "localhost"
        || lowercase == "127.0.0.1"
        || lowercase == "::1"
        || lowercase.ends_with(".localhost")
}

fn auth_error_reason(error: &DecisionPolicyError) -> &'static str {
    match error {
        DecisionPolicyError::AuthProviderMismatch => "provider_mismatch",
        DecisionPolicyError::AuthProviderNotSupported => "provider_not_supported",
        DecisionPolicyError::EmailNotAllowlisted => "email_not_allowlisted",
        DecisionPolicyError::InvalidServiceIdentity => "invalid_service_identity",
        DecisionPolicyError::ServiceIdentityNotAllowlisted => "service_identity_not_allowlisted",
        _ => "policy_denied",
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used)]
mod last_activity_tests {
    use super::*;
    use crate::decisions::ConsolePolicy;
    use serde_json::Value;
    use std::collections::{BTreeMap, BTreeSet};

    fn member(identity: &str) -> ConsoleMember {
        ConsoleMember {
            agent_identity: identity.to_string(),
            role: "analyst".to_string(),
            state: "active".to_string(),
            model_capabilities: ConsoleModelCapabilities::default(),
            runtime_mode: None,
            session_id: None,
            wired_to: Vec::new(),
            labels: BTreeMap::new(),
            progress: None,
        }
    }

    fn rows_by_identity(rows: &Value) -> BTreeMap<String, Value> {
        rows.as_array()
            .expect("rows")
            .iter()
            .map(|row| {
                (
                    row["identity"].as_str().expect("identity").to_string(),
                    row.clone(),
                )
            })
            .collect()
    }

    /// The experience renders each identity's last activity where it renders
    /// the identity's other facts: the sidebar row and the identity_status and
    /// health rows. An identity without one carries none, which reads unknown.
    /// A pending row keeps it: the console frame log answers it, not the read
    /// model whose facts a pending row withholds.
    #[test]
    fn experience_rows_carry_last_activity_and_leave_unknown_absent() {
        let snapshot = ConsoleLiveSnapshot::new(
            Some("mob-a".to_string()),
            Some(true),
            Vec::new(),
            Vec::new(),
            vec![member("router"), member("delivery"), member("moved")],
            true,
        )
        .with_last_activity_ms(BTreeMap::from([
            ("router".to_string(), 1_700_000_000_000),
            ("moved".to_string(), 1_700_000_000_500),
        ]));
        assert_eq!(
            snapshot.listed_identities(),
            vec![
                "delivery".to_string(),
                "moved".to_string(),
                "router".to_string()
            ],
        );

        let pending = BTreeSet::from(["moved".to_string()]);
        let body =
            build_console_experience_contract(&[], &snapshot, &ConsolePolicy::default(), &pending);
        for path in [
            "/agent_sidebar/live_snapshot/agents",
            "/identity_status/rows",
            "/health_overview/live_snapshot/identities",
        ] {
            let rows = rows_by_identity(body.pointer(path).expect(path));
            let last_activity = |identity: &str| {
                rows.get(identity)
                    .map(|row| row.get("last_activity_ms").cloned())
            };
            assert_eq!(
                last_activity("router"),
                Some(Some(Value::from(1_700_000_000_000_u64))),
                "{path}"
            );
            assert_eq!(last_activity("delivery"), Some(None), "{path}");
            assert_eq!(
                last_activity("moved"),
                Some(Some(Value::from(1_700_000_000_500_u64))),
                "{path}"
            );
        }
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[allow(clippy::expect_used)]
mod topology_mob_tests {
    use super::*;
    use crate::decisions::ConsolePolicy;
    use serde_json::Value;
    use std::collections::{BTreeMap, BTreeSet};

    fn member(identity: &str) -> ConsoleMember {
        ConsoleMember {
            agent_identity: identity.to_string(),
            role: "analyst".to_string(),
            state: "active".to_string(),
            model_capabilities: ConsoleModelCapabilities::default(),
            runtime_mode: None,
            session_id: None,
            wired_to: Vec::new(),
            labels: BTreeMap::new(),
            progress: None,
        }
    }

    /// The experience names the mob its topology shows by the snapshot's
    /// own mob id, at `topology.live_snapshot.mob_id`, with members or
    /// without, and leaves it out when the snapshot names none: the runtime
    /// id never stands in for it.
    #[test]
    fn topology_names_its_mob_only_from_the_snapshot_mob_id() {
        let snapshot = |members: Vec<ConsoleMember>| {
            ConsoleLiveSnapshot::new(
                Some("runtime-7".to_string()),
                Some(true),
                Vec::new(),
                Vec::new(),
                members,
                true,
            )
        };
        let mob_id = |snapshot: &ConsoleLiveSnapshot| {
            build_console_experience_contract(
                &[],
                snapshot,
                &ConsolePolicy::default(),
                &BTreeSet::new(),
            )
            .pointer("/topology/live_snapshot/mob_id")
            .cloned()
        };
        for members in [Vec::new(), vec![member("router")]] {
            let named = snapshot(members.clone()).with_mob_id(Some("ops-team".to_string()));
            assert_eq!(mob_id(&named), Some(Value::from("ops-team")));
            assert_eq!(mob_id(&snapshot(members)), None);
        }
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used)]
mod identity_changes_flag_tests {
    use super::*;
    use crate::access::{
        ACTION_AGENT_IDENTITY_CREATE, ACTION_AGENT_IDENTITY_MANAGE, AccessControlConfig, AccessRule,
    };

    fn experience() -> Value {
        serde_json::json!({
            "agent_sidebar": {"live_snapshot": {"agents": [
                {"identity": "scout", "affordances": {"can_send_message": true}},
                {"identity": "ledger", "affordances": {"can_send_message": true}},
            ]}},
        })
    }

    fn affordance(body: &Value, agent: usize, flag: &str) -> Value {
        body["agent_sidebar"]["live_snapshot"]["agents"][agent]["affordances"][flag].clone()
    }

    /// The `identity_changes` section says whether the console serves
    /// changes of agents to the caller and which of them its grants admit:
    /// everything while access control is not enforced, nothing while the
    /// family is not served, and with access control enforced exactly what
    /// the caller's rules grant, per agent for the two per-agent flags.
    #[test]
    fn the_identity_changes_flags_follow_availability_and_the_callers_grants() {
        let mut open = experience();
        apply_identity_changes_to_experience(&mut open, None, true, &|_| true);
        assert_eq!(
            open["identity_changes"],
            serde_json::json!({
                "available": true, "can_create": true, "can_change": true, "can_remove": true,
            })
        );
        assert_eq!(
            affordance(&open, 0, "can_change_identity"),
            Value::Bool(true)
        );
        assert_eq!(
            affordance(&open, 0, "can_remove_identity"),
            Value::Bool(true)
        );

        let mut unserved = experience();
        apply_identity_changes_to_experience(&mut unserved, None, false, &|_| true);
        assert_eq!(
            unserved["identity_changes"],
            serde_json::json!({
                "available": false, "can_create": false, "can_change": false,
                "can_remove": false,
            })
        );
        assert_eq!(
            affordance(&unserved, 1, "can_change_identity"),
            Value::Bool(false)
        );

        let controller = AccessController::new(AccessControlConfig {
            enabled: true,
            admins: vec!["root@example.test".to_string()],
            rules: vec![
                AccessRule {
                    id: "creates".to_string(),
                    actions: vec![ACTION_AGENT_IDENTITY_CREATE.to_string()],
                    ..AccessRule::default()
                },
                AccessRule {
                    id: "manages-scout".to_string(),
                    actions: vec![ACTION_AGENT_IDENTITY_MANAGE.to_string()],
                    agents: vec!["scout".to_string()],
                    ..AccessRule::default()
                },
            ],
            ..AccessControlConfig::default()
        })
        .expect("controller");
        let view = controller.view_for_subject(Some("person@example.test"));
        let mut enforced = experience();
        apply_identity_changes_to_experience(&mut enforced, Some(&view), true, &|_| true);
        assert_eq!(
            enforced["identity_changes"],
            serde_json::json!({
                "available": true, "can_create": true, "can_change": true, "can_remove": false,
            })
        );
        assert_eq!(
            affordance(&enforced, 0, "can_change_identity"),
            Value::Bool(true)
        );
        assert_eq!(
            affordance(&enforced, 1, "can_change_identity"),
            Value::Bool(false)
        );
        assert_eq!(
            affordance(&enforced, 0, "can_remove_identity"),
            Value::Bool(false)
        );
        assert_eq!(
            affordance(&enforced, 0, "can_send_message"),
            Value::Bool(true),
            "the other affordances are untouched"
        );

        // An agent its host configures is offered no control, whatever the
        // caller's grants: its change would only be refused.
        let mut configured = experience();
        apply_identity_changes_to_experience(&mut configured, None, true, &|name| name == "ledger");
        assert_eq!(
            affordance(&configured, 0, "can_change_identity"),
            Value::Bool(false)
        );
        assert_eq!(
            affordance(&configured, 0, "can_remove_identity"),
            Value::Bool(false)
        );
        assert_eq!(
            affordance(&configured, 1, "can_change_identity"),
            Value::Bool(true)
        );
        assert_eq!(
            affordance(&configured, 1, "can_remove_identity"),
            Value::Bool(true)
        );
        assert_eq!(
            configured["identity_changes"]["can_change"],
            Value::Bool(true),
            "the console still serves changes"
        );
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[allow(clippy::expect_used)]
mod access_priming_tests {
    use super::*;
    use crate::access::{ACTION_AGENT_VIEW, AccessControlConfig, AccessEffect, AccessRule};
    use meerkat_authorization::publication::LocalAuthorizationPublication;
    use std::collections::BTreeMap;

    fn agent(identity: &str, role: &str) -> ConsoleAgentLiveSnapshot {
        ConsoleAgentLiveSnapshot {
            agent_id: identity.to_string(),
            member_id: identity.to_string(),
            label: identity.to_string(),
            kind: "member".to_string(),
            identity: Some(identity.to_string()),
            role: Some(role.to_string()),
            state: None,
            session_id: None,
            model_capabilities: ConsoleModelCapabilities::default(),
            response_phase: None,
            watched: None,
            alert_level: None,
            degraded: None,
            degraded_reason: None,
        }
    }

    fn member(identity: &str, role: &str, tier: &str) -> ConsoleMember {
        ConsoleMember {
            agent_identity: identity.to_string(),
            role: role.to_string(),
            state: "active".to_string(),
            model_capabilities: ConsoleModelCapabilities::default(),
            runtime_mode: None,
            session_id: None,
            wired_to: Vec::new(),
            labels: BTreeMap::from([
                ("agent_identity".to_string(), identity.to_string()),
                ("profile_name".to_string(), role.to_string()),
                ("tier".to_string(), tier.to_string()),
            ]),
            progress: None,
        }
    }

    #[test]
    fn presentation_groups_do_not_change_group_label_access() {
        let controller = AccessController::new(AccessControlConfig {
            enabled: true,
            admins: vec!["root@example.test".to_string()],
            rules: vec![
                AccessRule {
                    id: "everyone-views".to_string(),
                    actions: vec![ACTION_AGENT_VIEW.to_string()],
                    agents: vec!["*".to_string()],
                    ..AccessRule::default()
                },
                AccessRule {
                    id: "deny-secret".to_string(),
                    effect: AccessEffect::Deny,
                    actions: vec![ACTION_AGENT_VIEW.to_string()],
                    match_labels: BTreeMap::from([("group".to_string(), "secret".to_string())]),
                    ..AccessRule::default()
                },
            ],
            ..AccessControlConfig::default()
        })
        .expect("controller");
        let member_in = |name: &str, group: &str| {
            let mut row = member(name, "worker", "public");
            row.labels.insert("group".to_string(), group.to_string());
            row
        };
        let mut snapshot = ConsoleLiveSnapshot::new(
            None,
            Some(true),
            Vec::new(),
            Vec::new(),
            vec![member_in("scout", "public"), member_in("hidden", "secret")],
            true,
        );
        snapshot.presentation_groups = BTreeMap::from([
            ("scout".to_string(), "secret".to_string()),
            ("hidden".to_string(), "public".to_string()),
        ]);
        prime_access_attributes(&controller, &snapshot, None);
        filter_snapshot_for_access(&mut snapshot, &controller.view_for_subject(None));
        assert_eq!(snapshot.members.len(), 1);
        let rows = |pending: &BTreeSet<String>| {
            build_console_experience_contract(&[], &snapshot, &ConsolePolicy::default(), pending)
        };
        let body = rows(&BTreeSet::new());
        let refresh = rows(&BTreeSet::from(["scout".to_string()]));
        for path in [
            "/agent_sidebar/live_snapshot/agents/0",
            "/identity_status/rows/0",
            "/health_overview/live_snapshot/identities/0",
            "/topology/live_snapshot/nodes/0",
        ] {
            let row = body.pointer(path).expect(path);
            assert_eq!(row["identity"], "scout", "{path}");
            assert_eq!(row["presentation_group"], "secret", "{path}");
            assert!(row["labels"].get("presentation_group").is_none(), "{path}");
            assert!(
                refresh
                    .pointer(path)
                    .expect(path)
                    .get("presentation_group")
                    .is_none(),
                "{path}"
            );
        }
        let sidebar = &body["agent_sidebar"]["live_snapshot"]["agents"][0];
        assert_eq!(sidebar["labels"]["group"], "public");
        assert_eq!(sidebar["group"], "public");
    }

    /// A roster that names an identity both as an agent and as a member
    /// changes no access fact however often the console polls it unchanged:
    /// the member's richer attributes are what is recorded, an agent-only
    /// identity keeps its own, and a changed member label publishes once.
    #[test]
    fn repeated_polls_of_an_unchanged_snapshot_publish_no_access_change() {
        let controller = AccessController::new(AccessControlConfig {
            enabled: true,
            admins: vec!["root@example.test".to_string()],
            rules: vec![
                AccessRule {
                    id: "everyone-views".to_string(),
                    actions: vec![ACTION_AGENT_VIEW.to_string()],
                    agents: vec!["*".to_string()],
                    ..AccessRule::default()
                },
                AccessRule {
                    id: "deny-secret".to_string(),
                    effect: AccessEffect::Deny,
                    actions: vec![ACTION_AGENT_VIEW.to_string()],
                    match_labels: BTreeMap::from([("tier".to_string(), "secret".to_string())]),
                    ..AccessRule::default()
                },
            ],
            ..AccessControlConfig::default()
        })
        .expect("controller");
        let publication = LocalAuthorizationPublication::new();
        controller
            .join_authorization_publication(publication.clone())
            .expect("first join");
        let mut snapshot = ConsoleLiveSnapshot {
            runtime_id: None,
            running: Some(true),
            loaded_modules: Vec::new(),
            agents: vec![agent("scout", "worker"), agent("solo", "worker")],
            members: vec![member("scout", "worker", "public")],
            has_mob_runtime: true,
            unobserved: None,
            last_activity_ms: BTreeMap::new(),
            presentation_groups: BTreeMap::new(),
            mob_id: None,
            mobs: Vec::new(),
        };
        // The first poll records the roster.
        prime_access_attributes(&controller, &snapshot, None);
        let quiet = publication.observe(|| ()).expect("quiet publication").1;
        for _ in 0..3 {
            prime_access_attributes(&controller, &snapshot, None);
        }
        assert!(
            quiet.check_current().is_ok(),
            "an unchanged snapshot publishes no access change"
        );
        let view = controller.view_for_subject(None);
        assert!(
            view.knows_agent("solo"),
            "an agent-only identity keeps its attributes"
        );
        assert!(view.allows_agent(ACTION_AGENT_VIEW, "scout"));

        snapshot.members[0]
            .labels
            .insert("tier".to_string(), "secret".to_string());
        prime_access_attributes(&controller, &snapshot, None);
        assert!(
            quiet.check_current().is_err(),
            "a changed member label publishes"
        );
        let changed = publication.observe(|| ()).expect("quiet publication").1;
        prime_access_attributes(&controller, &snapshot, None);
        assert!(
            changed.check_current().is_ok(),
            "the next poll of the changed snapshot publishes nothing"
        );
        assert!(
            !controller
                .view_for_subject(None)
                .allows_agent(ACTION_AGENT_VIEW, "scout"),
            "the member's richer attributes stay recorded"
        );
    }

    /// The snapshot is a walk made earlier and kept. A member that ended
    /// after the walk is recorded as ended by a priming that reads the
    /// roster; a poll with the stale snapshot does not record it whole
    /// again and publishes nothing. Seated again under its name, the member
    /// stays decided as ended here until a priming that reads the roster
    /// records it whole; from then on the snapshot's row is recorded again.
    #[test]
    fn a_poll_of_a_stale_snapshot_never_records_an_ended_member_whole_again() {
        let controller = AccessController::new(AccessControlConfig {
            enabled: true,
            admins: vec!["root@example.test".to_string()],
            rules: vec![
                AccessRule {
                    id: "everyone-views".to_string(),
                    actions: vec![ACTION_AGENT_VIEW.to_string()],
                    agents: vec!["*".to_string()],
                    ..AccessRule::default()
                },
                AccessRule {
                    id: "deny-secret".to_string(),
                    effect: AccessEffect::Deny,
                    actions: vec![ACTION_AGENT_VIEW.to_string()],
                    match_labels: BTreeMap::from([("tier".to_string(), "secret".to_string())]),
                    ..AccessRule::default()
                },
            ],
            ..AccessControlConfig::default()
        })
        .expect("controller");
        let publication = LocalAuthorizationPublication::new();
        controller
            .join_authorization_publication(publication.clone())
            .expect("first join");
        let mut snapshot = ConsoleLiveSnapshot {
            runtime_id: None,
            running: Some(true),
            loaded_modules: Vec::new(),
            agents: vec![agent("scout", "worker")],
            members: vec![member("scout", "worker", "public")],
            has_mob_runtime: true,
            unobserved: None,
            last_activity_ms: BTreeMap::new(),
            presentation_groups: BTreeMap::new(),
            mob_id: None,
            mobs: Vec::new(),
        };
        let shown = || {
            controller
                .view_for_subject(None)
                .allows_agent(ACTION_AGENT_VIEW, "scout")
        };
        prime_access_attributes(&controller, &snapshot, None);
        assert!(shown(), "the living member, by its row");

        // The member ends: a priming that reads the roster records what
        // outlives it. Its labels are not known, so the deny on a label
        // cannot be ruled out for it.
        controller.record_ended_agent_attributes(AgentResourceAttributes {
            identity: "scout".to_string(),
            agent_id: None,
            role: None,
            labels: BTreeMap::new(),
        });
        assert!(!shown(), "ended: the deny on a label is not ruled out");
        let quiet = publication.observe(|| ()).expect("quiet publication").1;
        prime_access_attributes(&controller, &snapshot, None);
        assert!(
            !shown(),
            "a row of the stale snapshot does not record the ended member whole again"
        );
        assert!(
            quiet.check_current().is_ok(),
            "a poll of the stale snapshot publishes no access change"
        );

        // Seated again: a priming that reads the roster records the member
        // whole, and the snapshot's rows are recorded over that entry again.
        let seated = member("scout", "worker", "public");
        controller.record_agent_attributes(console_member_access_attributes(
            &seated.agent_identity,
            &seated.role,
            &seated.labels,
        ));
        assert!(shown(), "seated again and read from the roster: by its row");
        snapshot.members[0]
            .labels
            .insert("tier".to_string(), "secret".to_string());
        prime_access_attributes(&controller, &snapshot, None);
        assert!(
            !shown(),
            "an entry that is not of an ended member is replaced by the snapshot's row"
        );
    }

    /// The sidebar keeps a member row by the row's own attributes and by
    /// the view of its agent on the entry the access records hold. A row
    /// whose agent the records do not hold yet is kept by the row alone: a
    /// live member is not dropped for a record that was not read yet. A row
    /// whose agent is recorded as ended (the row was walked before the
    /// member's end) is dropped for a caller the ended entry refuses.
    #[test]
    fn a_member_row_is_kept_by_its_row_until_its_agent_is_recorded_and_dropped_once_recorded_as_ended()
     {
        let controller = AccessController::new(AccessControlConfig {
            enabled: true,
            admins: vec!["root@example.test".to_string()],
            rules: vec![
                AccessRule {
                    id: "everyone-views".to_string(),
                    actions: vec![ACTION_AGENT_VIEW.to_string()],
                    agents: vec!["*".to_string()],
                    ..AccessRule::default()
                },
                AccessRule {
                    id: "deny-secret".to_string(),
                    effect: AccessEffect::Deny,
                    actions: vec![ACTION_AGENT_VIEW.to_string()],
                    match_labels: BTreeMap::from([("tier".to_string(), "secret".to_string())]),
                    ..AccessRule::default()
                },
            ],
            ..AccessControlConfig::default()
        })
        .expect("controller");
        let snapshot = || ConsoleLiveSnapshot {
            runtime_id: None,
            running: Some(true),
            loaded_modules: Vec::new(),
            agents: Vec::new(),
            members: vec![member("scout", "worker", "public")],
            has_mob_runtime: true,
            unobserved: None,
            last_activity_ms: BTreeMap::new(),
            presentation_groups: BTreeMap::new(),
            mob_id: None,
            mobs: Vec::new(),
        };
        let listed = || {
            let mut snapshot = snapshot();
            filter_snapshot_for_access(&mut snapshot, &controller.view_for_subject(None));
            snapshot.members.len()
        };
        assert!(!controller.view_for_subject(None).knows_agent("scout"));
        assert_eq!(
            listed(),
            1,
            "the records do not hold the agent yet: the row alone keeps it"
        );
        prime_access_attributes(&controller, &snapshot(), None);
        assert_eq!(listed(), 1, "recorded from the row: the row is kept");
        controller.record_ended_agent_attributes(AgentResourceAttributes {
            identity: "scout".to_string(),
            agent_id: None,
            role: None,
            labels: BTreeMap::new(),
        });
        prime_access_attributes(&controller, &snapshot(), None);
        assert_eq!(
            listed(),
            0,
            "recorded as ended, and the deny on a label is not ruled out for it: the stale row is \
             dropped"
        );
    }

    /// A kept walk's row of a member of another mob of the host never takes
    /// the place of an entry recorded as ended in that mob, as it never does
    /// for a member of the default mob. The second mob's `scout` is recorded
    /// as ended: a deny keyed on a label cannot be ruled out for it, so a
    /// caller the deny applies to is refused its view in that mob. The
    /// experience of that mob then records its snapshot's row of `scout`,
    /// a row walked before the member's end: the caller is still refused.
    /// Neither record makes the default mob know an agent of that name.
    #[test]
    fn a_kept_row_of_another_mobs_member_never_takes_the_place_of_its_ended_entry() {
        let controller = AccessController::new(AccessControlConfig {
            enabled: true,
            admins: vec!["root@example.test".to_string()],
            rules: vec![
                AccessRule {
                    id: "everyone-views-in-every-mob".to_string(),
                    actions: vec![ACTION_AGENT_VIEW.to_string()],
                    agents: vec!["*".to_string()],
                    mobs: vec!["*".to_string()],
                    ..AccessRule::default()
                },
                AccessRule {
                    id: "deny-secret".to_string(),
                    effect: AccessEffect::Deny,
                    actions: vec![ACTION_AGENT_VIEW.to_string()],
                    match_labels: BTreeMap::from([("tier".to_string(), "secret".to_string())]),
                    ..AccessRule::default()
                },
            ],
            ..AccessControlConfig::default()
        })
        .expect("controller");
        let second = meerkat_mob::MobId::from("second");
        let snapshot = ConsoleLiveSnapshot {
            runtime_id: None,
            running: Some(true),
            loaded_modules: Vec::new(),
            agents: Vec::new(),
            members: vec![member("scout", "worker", "public")],
            has_mob_runtime: true,
            unobserved: None,
            last_activity_ms: BTreeMap::new(),
            presentation_groups: BTreeMap::new(),
            mob_id: None,
            mobs: Vec::new(),
        };
        let shown_in_the_second_mob = || {
            controller
                .view_for_subject(None)
                .in_mob(&second)
                .can_view_agent("scout")
        };
        controller.record_ended_agent_attributes_in(
            &second,
            AgentResourceAttributes {
                identity: "scout".to_string(),
                agent_id: None,
                role: None,
                labels: BTreeMap::new(),
            },
        );
        assert!(
            !shown_in_the_second_mob(),
            "recorded as ended in the second mob: the deny on a label is not ruled out for it"
        );
        prime_access_attributes(&controller, &snapshot, Some(&second));
        assert!(
            !shown_in_the_second_mob(),
            "the kept row does not take the place of the ended entry in the second mob"
        );
        assert!(
            !controller.view_for_subject(None).knows_agent("scout"),
            "the default mob knows no agent of that name by either record"
        );
    }

    /// A member of a nested mob never replaces the value of a member of the
    /// console's own mob under one identity. A runtime's identity namespace
    /// can make the two spell one identity; the member of the console's own
    /// mob, listed first, keeps its role and its labels. Two members of the
    /// console's own mob under one identity fold as before (the last wins),
    /// and a nested member under an identity of its own is recorded.
    #[test]
    fn a_nested_member_never_replaces_a_primary_member_of_its_namespaced_identity() {
        let attributes = |identity: &str, alias: &str, role: &str, nested_in: Option<&str>| {
            AgentResourceAttributes {
                identity: identity.to_string(),
                agent_id: Some(alias.to_string()),
                role: Some(role.to_string()),
                labels: nested_in
                    .map(|mob_id| ("source_mob_id".to_string(), mob_id.to_string()))
                    .into_iter()
                    .collect(),
            }
        };
        let folded = fold_console_member_attributes([
            attributes("ops/clerk", "ops/rt:clerk:1", "worker", None),
            attributes("ops/scribe", "ops/rt:scribe:1", "worker", None),
            attributes("ops/scribe", "ops/rt:scribe:2", "editor", None),
            attributes("ops/clerk", "ops/clerk", "auditor", Some("ops")),
            attributes("ops/usher", "ops/usher", "greeter", Some("ops")),
        ]);
        let role = |identity: &str| {
            folded
                .get(identity)
                .and_then(|attributes| attributes.role.clone())
        };
        assert_eq!(
            role("ops/clerk").as_deref(),
            Some("worker"),
            "the member of the console's own mob keeps its value"
        );
        assert!(
            folded
                .get("ops/clerk")
                .is_some_and(|attributes| !attributes.labels.contains_key("source_mob_id")),
            "no label of the nested member lands on it"
        );
        assert_eq!(role("ops/scribe").as_deref(), Some("editor"));
        assert_eq!(role("ops/usher").as_deref(), Some("greeter"));
    }

    /// A kept walk that holds a member of a nested mob records it in that
    /// mob's own entries. A member of the walk's own mob whose name is the
    /// string the door gives the nested member keeps its own entry, and
    /// each of the two is decided by its own row. No agent of the walk's
    /// own mob is recorded under a nested member's string, also not from
    /// the agent row the walk holds for every member it lists: right
    /// after the walk that mob holds no agent under such a string, the
    /// member is hidden from another person on the plain view, and a
    /// roster projection of that mob, which replaces that mob's agents,
    /// leaves the nested member's entry. An agent row carries no mob:
    /// one that a nested member's row names, by its identity or its
    /// agent id, is taken for that member's, and one that no such row
    /// names is an agent of the walk's own mob, as before.
    #[test]
    fn a_walk_records_a_nested_mobs_member_in_that_mobs_own_entries() {
        let private_to = crate::access::PRIVATE_TO_LABEL;
        let controller = AccessController::audience_only();
        let nested_member = |name: &str, owner: &str| {
            let mut row = member(&format!("pair-team/{name}"), "worker", "public");
            // The console's walk writes the mob of a nested mob's member,
            // and such a member is no identity of the walk's own runtime.
            row.labels.remove("agent_identity");
            row.labels
                .insert("source_mob_id".to_string(), "pair-team".to_string());
            row.labels.insert(private_to.to_string(), owner.to_string());
            row
        };
        let mut own = member("pair-team/helper", "worker", "public");
        own.labels
            .insert(private_to.to_string(), "person:bob".to_string());
        let snapshot = ConsoleLiveSnapshot {
            runtime_id: None,
            running: Some(true),
            loaded_modules: Vec::new(),
            // One agent row for every string the walk lists a member
            // under, a member of its own mob first.
            agents: vec![
                agent("pair-team/helper", "worker"),
                agent("plain", "worker"),
                agent("pair-team/solo", "worker"),
            ],
            members: vec![
                own,
                member("plain", "worker", "public"),
                nested_member("helper", "person:alice"),
                nested_member("solo", "person:alice"),
            ],
            has_mob_runtime: true,
            unobserved: None,
            last_activity_ms: BTreeMap::new(),
            presentation_groups: BTreeMap::new(),
            mob_id: None,
            mobs: Vec::new(),
        };
        prime_access_attributes(&controller, &snapshot, None);
        let team = meerkat_mob::MobId::from("pair-team");
        let view_of = |person: &str| {
            controller.view_for_caller(Some(person), Some(&format!("person:{person}")))
        };
        let (alice, bob) = (view_of("alice"), view_of("bob"));
        assert!(
            alice.hides_agent("pair-team/helper") && !bob.hides_agent("pair-team/helper"),
            "the member of the walk's own mob is decided by its own row"
        );
        assert!(
            !alice.knows_own_agent("pair-team/solo")
                && !alice.hides_agent("pair-team/solo")
                && bob.hides_agent("pair-team/solo"),
            "right after the walk no agent of its own mob holds the nested member's string, \
             and the plain view reads the nested member under it"
        );
        for name in ["helper", "solo"] {
            let (owners, others) = (alice.in_nested_mob(&team), bob.in_nested_mob(&team));
            assert!(
                owners.knows_agent(name) && !owners.hides_agent(name) && others.hides_agent(name),
                "the nested mob's member {name} is decided by its own row"
            );
        }
        assert!(
            alice.knows_agent("plain"),
            "the fixture: the walk recorded the plain member of its own mob"
        );
        controller.replace_agent_attributes([AgentResourceAttributes {
            identity: "another".to_string(),
            agent_id: None,
            role: None,
            labels: BTreeMap::new(),
        }]);
        assert!(
            !alice.knows_agent("plain"),
            "the fixture: the projection replaced the agents of the walk's own mob"
        );
        assert!(
            alice.knows_agent("pair-team/solo") && bob.hides_agent("pair-team/solo"),
            "no agent of the walk's own mob was recorded under the nested member's string"
        );
    }

    /// A kept walk never brings back as a whole member a nested member
    /// that was recorded as ended: the walk still lists it, with its
    /// agent row, and the member is refused under a rule that what is
    /// known of it cannot rule out, in the view of its mob and in the
    /// plain view.
    #[test]
    fn a_walk_never_records_an_ended_nested_member_whole_again() {
        let config = AccessControlConfig {
            enabled: true,
            admins: vec!["root@example.test".to_string()],
            rules: vec![
                AccessRule {
                    id: "everyone-views".to_string(),
                    actions: vec![ACTION_AGENT_VIEW.to_string()],
                    agents: vec!["*".to_string()],
                    ..AccessRule::default()
                },
                AccessRule {
                    id: "deny-secret".to_string(),
                    effect: AccessEffect::Deny,
                    actions: vec![ACTION_AGENT_VIEW.to_string()],
                    match_labels: BTreeMap::from([("tier".to_string(), "secret".to_string())]),
                    ..AccessRule::default()
                },
            ],
            ..AccessControlConfig::default()
        };
        let team = meerkat_mob::MobId::from("pair-team");
        let mut solo = member("pair-team/solo", "worker", "public");
        solo.labels.remove("agent_identity");
        solo.labels
            .insert("source_mob_id".to_string(), "pair-team".to_string());
        let snapshot = ConsoleLiveSnapshot {
            runtime_id: None,
            running: Some(true),
            loaded_modules: Vec::new(),
            agents: vec![agent("pair-team/solo", "worker")],
            members: vec![solo],
            has_mob_runtime: true,
            unobserved: None,
            last_activity_ms: BTreeMap::new(),
            presentation_groups: BTreeMap::new(),
            mob_id: None,
            mobs: Vec::new(),
        };
        let seated = AccessController::new(config.clone()).expect("controller");
        prime_access_attributes(&seated, &snapshot, None);
        assert!(
            seated
                .view_for_subject(None)
                .allows_agent(ACTION_AGENT_VIEW, "pair-team/solo"),
            "the fixture: the walk's row of a seated nested member is viewed"
        );
        let ended = AccessController::new(config).expect("controller");
        ended
            .record_ended_nested_agent_attributes(
                crate::access::NestedMobRef {
                    under: None,
                    mob: &team,
                },
                "solo",
                BTreeMap::new(),
            )
            .expect("the door can name the member");
        prime_access_attributes(&ended, &snapshot, None);
        let view = ended.view_for_subject(None);
        assert_eq!(
            (
                view.in_nested_mob(&team).knows_agent("solo"),
                view.in_nested_mob(&team)
                    .allows_agent(ACTION_AGENT_VIEW, "solo"),
                view.allows_agent(ACTION_AGENT_VIEW, "pair-team/solo"),
            ),
            (true, false, false),
            "the ended nested member is known in its mob's entries and viewed as a whole \
             member neither in the view of its mob nor in the plain view"
        );
    }

    /// The facts a kept walk takes a row for a nested mob's member by:
    /// the walk wrote a mob other than its own on the row, and the row's
    /// identity is that mob's member's string. A row that carries the
    /// walk's own mob, and a row whose identity is not a member's string
    /// of the mob it carries, are agents of the walk's own mob, as
    /// before, and no nested mob holds them.
    #[test]
    fn a_walk_takes_a_row_for_a_nested_members_by_its_mob_and_its_string() {
        let controller = AccessController::audience_only();
        let carrying = |identity: &str, mob_id: &str| {
            let mut row = member(identity, "worker", "public");
            row.labels
                .insert("source_mob_id".to_string(), mob_id.to_string());
            row
        };
        let snapshot = ConsoleLiveSnapshot {
            runtime_id: None,
            running: Some(true),
            loaded_modules: Vec::new(),
            agents: Vec::new(),
            members: vec![
                carrying("own", "launch"),
                carrying("launch/slashed", "launch"),
                carrying("odd", "pair-team"),
            ],
            has_mob_runtime: true,
            unobserved: None,
            last_activity_ms: BTreeMap::new(),
            presentation_groups: BTreeMap::new(),
            mob_id: Some("launch".to_string()),
            mobs: Vec::new(),
        };
        prime_access_attributes(&controller, &snapshot, None);
        let view = controller.view_for_subject(None);
        for identity in ["own", "launch/slashed", "odd"] {
            assert!(
                view.knows_own_agent(identity),
                "{identity} is an agent of the walk's own mob"
            );
        }
        for (mob_id, name) in [
            ("launch", "slashed"),
            ("launch", "own"),
            ("pair-team", "odd"),
        ] {
            assert!(
                !view
                    .in_nested_mob(&meerkat_mob::MobId::from(mob_id))
                    .knows_agent(name),
                "no nested mob {mob_id} holds a member {name}"
            );
        }
    }
}
