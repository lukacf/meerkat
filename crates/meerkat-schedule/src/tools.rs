use crate::{
    CreateScheduleRequest, DeliveryReceipt, MisfirePolicy, MissingTargetPolicy, MobTargetBinding,
    Occurrence, OccurrenceFailureClass, OccurrenceFilter, OccurrenceId, OccurrenceOrdinal,
    OccurrencePhase, OverlapPolicy, RuntimeDeliveryOutcome, Schedule, ScheduleConfig,
    ScheduleDomainError, ScheduleEnded, ScheduleId, SchedulePhase, ScheduleRevision,
    ScheduleService, ScheduleStoreError, ScheduledMobAction, ScheduledSessionAction,
    SessionTargetBinding, TargetBinding, TriggerSpec, UpdateScheduleRequest,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use meerkat_core::error::ToolError;
use meerkat_core::types::SessionId;
use meerkat_core::types::{ToolCallView, ToolDef, ToolProvenance, ToolResult, ToolSourceKind};
use meerkat_core::{AgentToolDispatcher, ToolDispatchOutcome, ToolUnavailableReason};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;

pub const INVALID_ARGUMENTS: i32 = -32602;
const INTERNAL_ERROR: i32 = -32000;
pub const NOT_FOUND: i32 = -32004;
pub const CAPABILITY_UNAVAILABLE: i32 = -32001;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScheduleToolError {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl ScheduleToolError {
    fn invalid_arguments(message: impl Into<String>) -> Self {
        Self {
            code: INVALID_ARGUMENTS,
            message: message.into(),
            data: None,
        }
    }

    fn internal(message: impl Into<String>) -> Self {
        Self {
            code: INTERNAL_ERROR,
            message: message.into(),
            data: None,
        }
    }
}

/// Arguments of `meerkat_schedule_list`: one page of schedule summaries,
/// optionally only the schedules in one phase or naming one target id.
#[derive(Debug, Deserialize)]
struct ListArgs {
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    phase: Option<SchedulePhase>,
    #[serde(default)]
    target_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ScheduleIdArgs {
    schedule_id: String,
}

/// Arguments of `meerkat_schedule_occurrences`. Only `schedule_id` is
/// required; with nothing else set the tool returns the first page of the
/// schedule's occurrences as summaries.
#[derive(Debug, Deserialize)]
struct OccurrencesArgs {
    schedule_id: String,
    #[serde(default)]
    occurrence_id: Option<String>,
    #[serde(default)]
    due_after_utc: Option<String>,
    #[serde(default)]
    due_before_utc: Option<String>,
    #[serde(default)]
    phase: Option<OccurrencePhase>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    view: Option<OccurrencesView>,
}

impl OccurrencesArgs {
    /// The view the reply renders: the one asked for, else summaries for a
    /// page and the whole occurrence for an `occurrence_id` read. A page of
    /// whole occurrences carries every target body, so it is opt-in.
    fn view(&self) -> OccurrencesView {
        self.view.unwrap_or(if self.occurrence_id.is_some() {
            OccurrencesView::Full
        } else {
            OccurrencesView::Summary
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OccurrencesView {
    Full,
    Summary,
}

/// The page size of `meerkat_schedule_list` and of every
/// `meerkat_schedule_occurrences` list reply without `limit`.
const DEFAULT_PAGE: usize = 50;
/// The largest page either tool returns in one call.
const MAX_PAGE: usize = 200;
/// Version tag of the opaque occurrence page cursor.
const OCCURRENCE_CURSOR_PREFIX: &str = "c1";
/// Version tag of the opaque schedule page cursor.
const SCHEDULE_CURSOR_PREFIX: &str = "s1";
/// Characters of a schedule's action text a list summary carries.
const ACTION_HEAD_CHARS: usize = 160;
/// Characters of a schedule's name a list summary carries.
const SUMMARY_NAME_CHARS: usize = 200;
/// Characters of a failure or runtime outcome detail an occurrence summary
/// carries.
const DETAIL_HEAD_CHARS: usize = 160;
/// Characters of a target id (a session, identity, mob, member, flow or host
/// runnable name) a summary keeps.
const SUMMARY_ID_CHARS: usize = 200;
/// Serialized bytes of a trigger a schedule summary keeps whole. A larger
/// trigger (a calendar that lists thousands of values, for one) is named by
/// its type and timezone, with its serialized length.
const SUMMARY_TRIGGER_BYTES: usize = 1_024;
/// The target fields a summary keeps: what kind of target it is (the first
/// two, `target_kind` and `type`) and which session, identity, mob, member,
/// flow or host runnable it names. Everything else (the action, prompt,
/// helper options, materialization spec, flow and runnable params) is payload
/// and stays out of a summary.
const SUMMARY_TARGET_KEYS: &[&str] = &[
    "target_kind",
    "type",
    "session_id",
    "bound_session_id",
    "identity",
    "mob_id",
    "member_id",
    "source_member_id",
    "flow_id",
    "runnable",
];

/// The fields of a serialized target that `meerkat_schedule_list`'s
/// `target_id` filter compares: every id a target can name, which is every
/// field a summary keeps after its two kind fields. Read from
/// [`SUMMARY_TARGET_KEYS`], so the filter matches each id a summary shows and
/// nothing else.
const TARGET_ID_KEYS: &[&str] = SUMMARY_TARGET_KEYS.split_at(2).1;

#[derive(Debug, Deserialize)]
struct UpdateScheduleArgs {
    schedule_id: String,
    #[serde(flatten)]
    update: UpdateScheduleRequest,
}

/// The names of the schedule tools [`schedule_tools_list`] defines.
pub fn schedule_tool_names() -> &'static [&'static str] {
    &[
        "meerkat_schedule_create",
        "meerkat_schedule_get",
        "meerkat_schedule_list",
        "meerkat_schedule_update",
        "meerkat_schedule_pause",
        "meerkat_schedule_resume",
        "meerkat_schedule_delete",
        "meerkat_schedule_occurrences",
    ]
}

/// The schedule tools as a caller with no schedule service in hand lists
/// them. The create and the update schema name no `condition` here: a
/// condition can be named only where a host registered one, which a
/// dispatcher over that host's service knows and offers
/// ([`ScheduleToolDispatcher`], [`crate::ScheduleToolSurface`]).
pub fn schedule_tools_list() -> Vec<Value> {
    schedule_tools_list_offering(false)
}

/// The schedule tools. `condition` says whether the create and the update
/// schema offer the `condition` member: only where a host answers for
/// conditions, since everywhere else the service refuses each name.
fn schedule_tools_list_offering(condition: bool) -> Vec<Value> {
    let write_schema = |schema: Value| {
        if condition {
            offering_a_condition(schema)
        } else {
            schema
        }
    };
    vec![
        tool_descriptor(
            "meerkat_schedule_create",
            concat!(
                "Create a realm-scoped schedule: trigger, target, and delivery policies. ",
                "Use this for reminders, recurring automation, follow-ups, monitors, ",
                "and wakeups. For authoring guidance, load the schedule-workflow ",
                "companion skill when available.",
                " Answers a short receipt (schedule_id, the phase and revision after the write, what changed, next_occurrence_ordinal, and target: the kind and ids of the target as it is stored, which can differ in form from the one written) or, with answer: \"full\", the whole schedule as meerkat_schedule_get reads it. A call that names no answer gets the receipt from an agent's tool call and the whole schedule from a host's direct call.",
            ),
            write_schema(create_schedule_schema()),
        ),
        tool_descriptor(
            "meerkat_schedule_get",
            "Fetch a single schedule by schedule_id. Returns the full schedule object including its current phase (active/paused/deleted), trigger, target with its whole action, policies, revision number, and timestamps. Use this to inspect a schedule after creation, to confirm an update took effect, or to read the action a meerkat_schedule_list summary shortens.",
            schedule_id_schema("The schedule_id to fetch."),
        ),
        tool_descriptor(
            "meerkat_schedule_list",
            concat!(
                "List the schedules in the active realm, one page at a time: active and paused ",
                "schedules in creation order; deleted schedules are not listed (their occurrence ",
                "history stays readable with meerkat_schedule_occurrences). Use this to discover ",
                "existing schedules before creating duplicates. Each row is a summary: schedule_id, ",
                "name, phase, revision, trigger (only its type and timezone when it is very large), ",
                "the target's kind and ids (each cut to 200 characters), the first 160 characters ",
                "of the action text (action_head; action_chars is the text's full length) and the ",
                "created and updated times, and ended (its reason and time) for a schedule that ",
                "has ended. Read a schedule's full action, policies and options with ",
                "meerkat_schedule_get. limit sets the page size (default 50, at most 200: a larger limit ",
                "returns 200); pass the reply's opaque page.next_cursor as cursor to continue after its ",
                "last row. phase (active or paused) and target_id (an id the schedule's target ",
                "names, such as its session, identity, mob, member, flow or runnable id) list only ",
                "the matching schedules; a cursor continues the same filtered listing.",
            ),
            list_schema(),
        ),
        tool_descriptor(
            "meerkat_schedule_update",
            "Update a live schedule by schedule_id. Only the fields you provide are changed; omitted fields keep their current values. The trigger and target must use the same JSON shapes as meerkat_schedule_create. Updating the trigger replans future occurrences. The schedule's revision goes up by one only when the update changes the stored trigger, target, misfire_policy, overlap_policy, missing_target_policy, expires_at_utc or overdue; an update of only the name, the description, the labels, the planning horizon, read_at_wake, condition or successor keeps the revision, and so do a pause and a resume. Answers a short receipt (schedule_id, the phase and revision after the write, what changed, next_occurrence_ordinal, and, when the update sets the target, target: the kind and ids of the target as it is stored) or, with answer: \"full\", the whole schedule as meerkat_schedule_get reads it. A call that names no answer gets the receipt from an agent's tool call and the whole schedule from a host's direct call.",
            write_schema(update_schedule_schema()),
        ),
        tool_descriptor(
            "meerkat_schedule_pause",
            "Pause an active schedule. While paused, no new occurrences will fire. Already in-flight occurrences continue to completion. Use meerkat_schedule_resume to re-activate. Answers a short receipt (schedule_id, the phase and revision after the write, what changed, next_occurrence_ordinal) or, with answer: \"full\", the whole schedule as meerkat_schedule_get reads it. A call that names no answer gets the receipt from an agent's tool call and the whole schedule from a host's direct call.",
            schedule_mutation_id_schema("The schedule_id to pause."),
        ),
        tool_descriptor(
            "meerkat_schedule_resume",
            "Resume a paused schedule, returning it to active phase. Future occurrences will be planned and fired according to the trigger. Answers a short receipt (schedule_id, the phase and revision after the write, what changed, next_occurrence_ordinal) or, with answer: \"full\", the whole schedule as meerkat_schedule_get reads it. A call that names no answer gets the receipt from an agent's tool call and the whole schedule from a host's direct call.",
            schedule_mutation_id_schema("The schedule_id to resume."),
        ),
        tool_descriptor(
            "meerkat_schedule_delete",
            "Permanently delete a schedule. The schedule transitions to phase=deleted and no further occurrences will fire. Historical occurrence records are preserved and can still be queried with meerkat_schedule_occurrences. This is irreversible -- a deleted schedule cannot be resumed. Answers a short receipt (schedule_id, the phase and revision after the write, what changed, next_occurrence_ordinal) or, with answer: \"full\", the whole schedule as meerkat_schedule_get reads it. A call that names no answer gets the receipt from an agent's tool call and the whole schedule from a host's direct call.",
            schedule_mutation_id_schema("The schedule_id to delete."),
        ),
        tool_descriptor(
            "meerkat_schedule_occurrences",
            concat!(
                "List occurrences (planned and historical) for a schedule. Each occurrence has a phase: ",
                "pending (not yet due), claimed (picked up by driver), dispatching (delivery in progress), ",
                "awaiting_completion, completed, skipped, misfired, superseded, or delivery_failed. Use this ",
                "to verify a schedule is firing correctly, diagnose misfires, or check delivery history. ",
                "Every list reply is one page of summaries in due order: limit sets its size (default ",
                "50, at most 200: a larger limit returns 200) and the reply's opaque page.next_cursor ",
                "continues after its last row. A summary carries the occurrence's ids, phase, due time, ",
                "attempts, last receipt, the target's kind and ids (each cut to 200 characters), and ",
                "the first 160 characters of a runtime outcome or failure detail; view=full returns ",
                "each occurrence whole, with its ",
                "trigger and target once. occurrence_id returns that one occurrence whole with all of ",
                "its delivery receipts (not found if it belongs to another schedule; view=summary ",
                "shortens it); due_after_utc / due_before_utc (inclusive, RFC 3339 with any offset) and ",
                "phase filter the rows. A receipt with stage ",
                "completed records that delivery finished, not the outcome of the work the target did; a ",
                "missing or null materialized_session_id means the runtime session is unknown.",
            ),
            occurrences_schema(),
        ),
    ]
}

/// The two forms of the schedule tool list a dispatcher over a schedule
/// service serves: without the `condition` member, and with it for as long
/// as a host answers for conditions on that service.
pub(crate) struct OfferedScheduleTools {
    plain: Arc<[Arc<ToolDef>]>,
    with_condition: Arc<[Arc<ToolDef>]>,
}

impl OfferedScheduleTools {
    pub(crate) fn new() -> Self {
        let tool_defs = |condition: bool| -> Arc<[Arc<ToolDef>]> {
            schedule_tools_list_offering(condition)
                .into_iter()
                .map(|tool| {
                    Arc::new(ToolDef {
                        audience: Default::default(),
                        name: tool["name"].as_str().unwrap_or_default().into(),
                        description: tool["description"].as_str().unwrap_or_default().to_string(),
                        input_schema: tool["inputSchema"].clone(),
                        provenance: Some(ToolProvenance {
                            kind: ToolSourceKind::Schedule,
                            source_id: "schedule".into(),
                            artifact: None,
                        }),
                    })
                })
                .collect::<Vec<_>>()
                .into()
        };
        Self {
            plain: tool_defs(false),
            with_condition: tool_defs(true),
        }
    }

    /// The list `service` offers now. Read at each call: a host attaches
    /// its conditions after the tools were built, and the service holds it
    /// only for as long as the host lives.
    pub(crate) fn offered_by(&self, service: &ScheduleService) -> &Arc<[Arc<ToolDef>]> {
        if service.condition_host().is_some() {
            &self.with_condition
        } else {
            &self.plain
        }
    }

    /// Whether `name` is a schedule tool. The two forms hold the same
    /// names.
    pub(crate) fn names(&self, name: &str) -> bool {
        self.plain.iter().any(|tool| tool.name == name)
    }
}

pub struct ScheduleToolDispatcher {
    service: ScheduleService,
    tool_defs: OfferedScheduleTools,
}

impl ScheduleToolDispatcher {
    pub fn new(service: ScheduleService) -> Self {
        Self {
            service,
            tool_defs: OfferedScheduleTools::new(),
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for ScheduleToolDispatcher {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::clone(self.tool_defs.offered_by(&self.service))
    }

    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        meerkat_core::ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        self.dispatch_with_context(call, &meerkat_core::ToolDispatchContext::default())
            .await
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        if !self.tool_defs.names(call.name) {
            return Err(ToolError::not_found(call.name));
        }

        let arguments = call_arguments(&call)?;
        refuse_write_out_of_reach(&self.service, call.name, &arguments, context).await?;
        // An agent's tool dispatch: a write that names no answer answers its
        // receipt.
        let result = run_schedule_tools_call(
            &self.service,
            call.name,
            &arguments,
            MutationAnswer::Receipt,
        )
        .await
        .map_err(|failure| map_schedule_tool_dispatch_error(call.name, failure))?;

        Ok(ToolResult::new(call.id.to_string(), result.to_string(), false).into())
    }
}

/// The denial code of a schedule create or update whose target is not a peer
/// the writing agent can schedule for ([`crate::ScheduleWriteJudge`]).
pub const SCHEDULE_TARGET_NOT_A_PEER: &str = "schedule_target_not_a_peer";

/// The refusal of a schedule write whose target is out of the writer's
/// reach. One sentence for every such target (a member the writer cannot
/// message, a name no member holds, a mob no host holds): it names nothing
/// of the target, so it tells the writer nothing of who exists.
pub fn schedule_target_not_a_peer(tool_name: &str) -> ToolError {
    ToolError::policy_denied(meerkat_core::ToolConsequenceDenial::new(
        SCHEDULE_TARGET_NOT_A_PEER,
        format!(
            "{tool_name} refused: the target is not a peer this agent can schedule for. An \
             agent schedules for itself, or for a member of its own mob it is wired to"
        ),
    ))
}

/// The denial code of a session's schedule write that would have the host
/// create a session at the fire, where neither the host's statements about
/// the writer nor the host's configuration admit it.
pub const SCHEDULE_SESSION_CREATION_NOT_ALLOWED: &str = "schedule_session_creation_not_allowed";

/// The refusal of a session's schedule write whose target is a session
/// created on demand.
pub fn schedule_session_creation_not_allowed(tool_name: &str) -> ToolError {
    ToolError::policy_denied(meerkat_core::ToolConsequenceDenial::new(
        SCHEDULE_SESSION_CREATION_NOT_ALLOWED,
        format!(
            "{tool_name} refused: this agent's schedule cannot create a session. A schedule \
             that creates a session on demand is written by the host, or by an agent of a \
             host whose configuration allows it"
        ),
    ))
}

/// The denial code of a session's schedule write whose create spec carries
/// a member a session's turn may not write
/// ([`crate::SessionMaterializationSpec::turn_refusal`]).
pub const SCHEDULE_SESSION_SPEC_NOT_ALLOWED: &str = "schedule_session_spec_not_allowed";

/// The refusal of a session's schedule write for a member of its create
/// spec. The session a schedule creates is the host's to name and to place:
/// the sentence names the member, and the call can be made again without
/// it.
pub fn schedule_session_spec_not_allowed(
    tool_name: &str,
    refusal: &crate::SessionSpecRefusal,
) -> ToolError {
    ToolError::policy_denied(meerkat_core::ToolConsequenceDenial::new(
        SCHEDULE_SESSION_SPEC_NOT_ALLOWED,
        format!(
            "{tool_name} refused: {refusal}. A session a schedule creates is named and placed \
             by the host; write the schedule again without that member"
        ),
    ))
}

/// The refusal of a session's schedule write whose target spawns or forks
/// a helper: the code of a schedule that creates a session
/// ([`SCHEDULE_SESSION_CREATION_NOT_ALLOWED`]), with the helper's sentence.
fn schedule_helper_creation_not_allowed(tool_name: &str) -> ToolError {
    ToolError::policy_denied(meerkat_core::ToolConsequenceDenial::new(
        SCHEDULE_SESSION_CREATION_NOT_ALLOWED,
        format!(
            "{tool_name} refused: this agent's schedule cannot create a helper. A schedule \
             that spawns or forks a helper is written by an agent that holds the mob \
             tools, by the host, or by an agent of a host whose configuration allows it"
        ),
    ))
}

/// The refusal of a schedule write, by a session that is no member of a
/// mob its host holds, whose target is a session other than its own: the
/// code of a schedule that creates a session
/// ([`SCHEDULE_SESSION_CREATION_NOT_ALLOWED`]), with the other session's
/// sentence, which names the host's allowance.
fn schedule_other_session_not_allowed(tool_name: &str) -> ToolError {
    ToolError::policy_denied(meerkat_core::ToolConsequenceDenial::new(
        SCHEDULE_SESSION_CREATION_NOT_ALLOWED,
        format!(
            "{tool_name} refused: this agent's schedule cannot send into another session. \
             An agent schedules into its own session; a schedule into another session by \
             id is written by the host, or by an agent of a host whose configuration sets \
             tools.agent_schedules_may_create_sessions"
        ),
    ))
}

/// Whether a schedule aimed at `target` sends into a session, named by id,
/// that is not `writer`'s own.
fn names_another_session(target: &TargetBinding, writer: &SessionId) -> bool {
    matches!(
        target,
        TargetBinding::Session(binding)
            if matches!(
                binding.as_ref(),
                SessionTargetBinding::ExactSession { session_id, .. }
                    | SessionTargetBinding::ResumableSession { session_id, .. }
                    if session_id != writer
            )
    )
}

/// Whether a schedule aimed at `target` has the host create a helper when
/// it fires.
fn creates_a_helper(target: &TargetBinding) -> bool {
    matches!(
        target,
        TargetBinding::Mob(binding)
            if matches!(
                binding.as_ref(),
                MobTargetBinding::SpawnHelper { .. } | MobTargetBinding::ForkHelper { .. }
            )
    )
}

/// Whether a schedule aimed at `target` has the host create a session when
/// it fires.
fn creates_a_session(target: &TargetBinding) -> bool {
    matches!(
        target,
        TargetBinding::Session(binding)
            if matches!(
                binding.as_ref(),
                SessionTargetBinding::MaterializeOnDemandSession { .. }
            )
    )
}

/// Whether the dispatch carries the host's own statements that the writing
/// session is under no restriction a session the host creates would not be
/// under: its build is the host's default build (stated by the composition
/// that built its tools), and no live layer narrows its tools at this round
/// (stated by the agent loop). A statement that is absent is unknown, and
/// unknown is not admitted. Neither is a value of the call.
fn writer_is_unrestricted(context: &meerkat_core::ToolDispatchContext) -> bool {
    context.host_default_build_stated() && context.live_tool_narrowing() == Some(false)
}

/// What a session's turn may write with the schedule tools, asked before a
/// create, an update or a resume runs. A call that belongs to no session's
/// turn is the host's own and is not asked.
///
/// A SCHEDULE THAT CREATES A SESSION. A target that is a session created on
/// demand has the host build a fresh session at the fire, as the host
/// builds a session by default and not as the writer's was built. A create
/// of one, any
/// update of a schedule that has such a target afterwards (its name or its
/// prompt alone included) and the resume of a paused one are refused
/// ([`schedule_session_creation_not_allowed`]) unless the dispatch carries
/// the host's statements that the writer is under no restriction the
/// created session would not be under ([`writer_is_unrestricted`]), or the
/// host allows it by name
/// ([`ScheduleService::allow_agent_session_creation`]).
///
/// THE MEMBERS OF A CREATE SPEC. A writer that is admitted still does not
/// name or place the session the host creates: the spec of such a target,
/// the one the call writes or the one the schedule holds, carries no comms
/// name, no realm but the writer's own as the composition that built the
/// writer's tools states it
/// ([`meerkat_core::ToolDispatchContext::session_realm_stated`]) and only
/// where that is the realm the schedule's service stands in
/// ([`crate::SessionMaterializationSpec::realm_refusal`]), no instance id,
/// no backend and no config generation, and no
/// label, peer-metadata label or app-context key the host reserves
/// ([`crate::SessionMaterializationSpec::turn_refusal`]), nor a label this
/// host keeps for itself ([`ScheduleService::reserve_session_label`]). The
/// same calls are refused for it ([`schedule_session_spec_not_allowed`]),
/// under the host's allowance too: the allowance admits the writer, not the
/// members.
///
/// A SCHEDULE THAT CREATES A HELPER. A target that spawns or forks a
/// helper has the host create a helper at the fire, from the role the
/// schedule names. The same calls are refused with the same code unless
/// the dispatch carries the host's statement that the writer's build
/// mounts the mob tools
/// ([`meerkat_core::ToolDispatchContext::mob_tools_held_stated`]), or the
/// host allows it by the same name. It is asked after the writer's reach,
/// so a helper in a mob out of the writer's reach is answered as before. A
/// writer that holds the mob tools still names the helper's role freely:
/// the helper is held to the writer's tool access policy, not to the
/// writer's other bounds.
///
/// A SCHEDULE INTO ANOTHER SESSION. A session target that names, by id, a
/// session other than the writer's own has the host send into that session
/// at the fire. Where the writer is no member of a mob the host holds (the
/// host attached no judge, or its judge answers
/// [`crate::ScheduleWriteVerdict::NotAMember`]), the same calls are refused
/// with the same code ([`schedule_other_session_not_allowed`]) unless the
/// dispatch carries the host's statements that the writer is under no
/// restriction ([`writer_is_unrestricted`]), or the host allows it by the
/// same name. A member's write is answered by its reach alone, as before,
/// and a session's schedule into its own session is not asked.
///
/// THE WRITER'S REACH. The host's judge, if it attached one, is asked about
/// a create or update: refused when the writer could not message whom the
/// schedule's target names after the call (the target the call writes,
/// else, for an update, the one the schedule holds). A resume asks the
/// judge only who the writer is, and only for a schedule into another
/// session by a writer those statements do not cover; a judge that cannot
/// answer then is answered as temporarily unavailable.
///
/// The call is read here exactly as the tools read it, so what is judged is
/// what would be written: an update whose `target` is absent or null writes
/// no target and is judged on the schedule's own, and arguments the tools
/// would refuse (a `target` that does not read among them) are refused here
/// with the tools' own answer, never passed on unjudged. An update of an id
/// no schedule holds is the tools' own refusal too, and so is one of a
/// schedule the host keeps as its own
/// ([`ScheduleService::is_host_owned`]). An update of a deleted
/// schedule is not judged: nothing fires from it, and what the tools answer
/// about its record stays theirs.
pub(crate) async fn refuse_write_out_of_reach(
    service: &ScheduleService,
    name: &str,
    arguments: &Value,
    context: &meerkat_core::ToolDispatchContext,
) -> Result<(), ToolError> {
    let resume = name == "meerkat_schedule_resume";
    if name != "meerkat_schedule_create" && name != "meerkat_schedule_update" && !resume {
        return Ok(());
    }
    let Some(writer) = context.origin_session_id() else {
        return Ok(());
    };
    let tools_own_refusal =
        |error: ScheduleToolError| map_schedule_tool_dispatch_error(name, error.into());
    let target = if name == "meerkat_schedule_create" {
        let request: CreateScheduleRequest =
            parse_args(name, arguments).map_err(tools_own_refusal)?;
        request.target
    } else {
        let (schedule_id, written) = if resume {
            let args: ScheduleIdArgs = parse_args(name, arguments).map_err(tools_own_refusal)?;
            (args.schedule_id, None)
        } else {
            let args: UpdateScheduleArgs =
                parse_args(name, arguments).map_err(tools_own_refusal)?;
            (args.schedule_id, args.update.target)
        };
        let schedule_id = parse_schedule_id(&schedule_id).map_err(tools_own_refusal)?;
        // The host's own schedule reads here as an id that names nothing:
        // it is not judged, and the tools answer as they do for such an id.
        let stored = match service.get_at_callers_door(&schedule_id).await {
            Ok(schedule) if schedule.phase == SchedulePhase::Deleted => return Ok(()),
            Ok(schedule) => schedule.target,
            Err(ScheduleDomainError::Store(ScheduleStoreError::ScheduleNotFound { .. })) => {
                return Ok(());
            }
            // What the schedule is aimed at cannot be read now: never let
            // through as "in reach" or as "creates no session".
            Err(_) => {
                return Err(ToolError::unavailable(
                    name,
                    ToolUnavailableReason::TemporarilyUnavailable,
                ));
            }
        };
        written.unwrap_or(stored)
    };
    if creates_a_session(&target)
        && !writer_is_unrestricted(context)
        && !service.agent_session_creation_allowed()
    {
        return Err(schedule_session_creation_not_allowed(name));
    }
    // A writer that may have the host create a session still does not name
    // or place it: the spec is held to what a session's turn may write, to
    // the realm the schedule's service stands in (a realm the writer may
    // name is still no realm the host builds this schedule's session in
    // unless it is the schedule's own), and to the labels this host keeps
    // for itself.
    if let Some(refusal) = target.session_creation_spec().and_then(|create| {
        create
            .turn_refusal(context.session_realm_stated())
            .or_else(|| create.realm_refusal(service.realm().as_ref()))
            .or_else(|| service.reserved_session_label_in(create))
    }) {
        return Err(schedule_session_spec_not_allowed(name, &refusal));
    }
    // A helper target is asked about after the writer's reach, so a target
    // out of the writer's reach is answered as it was before this rule.
    let helper_refused = creates_a_helper(&target)
        && !context.mob_tools_held_stated()
        && !service.agent_session_creation_allowed();
    let within_reach = || {
        if helper_refused {
            Err(schedule_helper_creation_not_allowed(name))
        } else {
            Ok(())
        }
    };
    // A schedule into another session, by a writer the host's statements
    // do not cover: refused where the writer is no member, asked below.
    let another_session_refused = names_another_session(&target, writer)
        && !writer_is_unrestricted(context)
        && !service.agent_session_creation_allowed();
    let no_members_write = || {
        if another_session_refused {
            Err(schedule_other_session_not_allowed(name))
        } else {
            within_reach()
        }
    };
    let Some(judge) = service.write_judge() else {
        return no_members_write();
    };
    // A resume writes no target: the judge of the writer's reach is asked
    // about a create and an update, as before. A resume asks the judge
    // only who the writer is, and only where that decides the answer.
    if resume && !another_session_refused {
        return within_reach();
    }
    match judge.judge_schedule_write(writer, &target).await {
        crate::ScheduleWriteVerdict::NotAMember => no_members_write(),
        crate::ScheduleWriteVerdict::Unavailable => Err(ToolError::unavailable(
            name,
            ToolUnavailableReason::TemporarilyUnavailable,
        )),
        _ if resume => within_reach(),
        crate::ScheduleWriteVerdict::Accepted => within_reach(),
        crate::ScheduleWriteVerdict::OutOfReach => Err(schedule_target_not_a_peer(name)),
    }
}

/// A schedule tool call's arguments as JSON.
fn call_arguments(call: &ToolCallView<'_>) -> Result<Value, ToolError> {
    serde_json::from_str(call.args.get()).map_err(|error| {
        ToolError::invalid_arguments(
            call.name,
            format!("invalid schedule tool-call arguments JSON: {error}"),
        )
    })
}

/// `meerkat_schedule_list` over only the schedules `keep` admits, for a host
/// that hides some of the realm's schedules from its agents. The page is the
/// tool's own: `keep` is applied before the creation order, the cursor and
/// the page cut, so a page is as full as the admitted schedules allow, a
/// cursor continues over admitted schedules only, and every row is the same
/// bounded summary [`ScheduleToolDispatcher`] returns. The arguments are
/// checked and refused exactly as the tool refuses them.
pub async fn dispatch_schedule_list_where(
    service: &ScheduleService,
    call: ToolCallView<'_>,
    keep: &(dyn Fn(&Schedule) -> bool + Send + Sync),
) -> Result<ToolDispatchOutcome, ToolError> {
    let arguments = call_arguments(&call)?;
    let args: ListArgs = parse_args(call.name, &arguments)
        .map_err(|error| map_schedule_tool_dispatch_error(call.name, error.into()))?;
    let result = list_schedule_summaries(service, &args, keep)
        .await
        .map_err(|failure| map_schedule_tool_dispatch_error(call.name, failure))?;
    Ok(ToolResult::new(call.id.to_string(), result.to_string(), false).into())
}

/// Resolves the agent-facing `current_session` shortcut into a persisted target.
pub trait CurrentSessionScheduleTargetResolver: Send + Sync {
    fn resolve_current_session_target(
        &self,
        current_session_id: &SessionId,
        action: ScheduledSessionAction,
    ) -> TargetBinding;
}

#[derive(Debug, Default)]
pub struct DefaultCurrentSessionScheduleTargetResolver;

impl CurrentSessionScheduleTargetResolver for DefaultCurrentSessionScheduleTargetResolver {
    fn resolve_current_session_target(
        &self,
        current_session_id: &SessionId,
        action: ScheduledSessionAction,
    ) -> TargetBinding {
        TargetBinding::session(SessionTargetBinding::ResumableSession {
            session_id: current_session_id.clone(),
            action,
        })
    }
}

/// Session-scoped adapter for agent-facing schedule tools.
///
/// The durable schedule model intentionally stores concrete durable targets.
/// This adapter is only an authoring convenience: it lets an agent say
/// `current_session`, then asks the host resolver which target should be
/// persisted. The default resolver preserves the historical
/// `resumable_session(session_id)` behavior.
pub struct CurrentSessionScheduleToolDispatcher {
    inner: Arc<dyn AgentToolDispatcher>,
    current_session_id: SessionId,
    target_resolver: Arc<dyn CurrentSessionScheduleTargetResolver>,
    /// The CREATING session's effective tool access policy.
    ///
    /// Scheduled spawn/fork-helper targets fire later under host authority,
    /// where MobMachine spawn admission cannot see the creator — without
    /// creation-time containment a call-level-gated agent could schedule a
    /// helper that escapes its own policy. When set, helper targets created
    /// or updated through this dispatcher inherit exactly this policy
    /// (absent/`inherit` specs are stamped; a diverging explicit spec is
    /// denied).
    creator_tool_access_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
    /// Whether the composition that built these tools found the session's
    /// build to be the host's default build
    /// ([`Self::with_host_default_build`]).
    host_default_build: bool,
    /// Whether the composition that built these tools mounted the mob
    /// tools for the session ([`Self::with_mob_tools_held`]).
    mob_tools_held: bool,
    /// The realm the session's build stands in, as the composition that
    /// built these tools states it ([`Self::with_writer_realm`]).
    writer_realm: Option<meerkat_core::RealmId>,
    /// The definitions built for the wrapped tools' definitions of the
    /// latest listing ([`ShownDefinitions`]).
    shown_definitions: ShownDefinitions,
}

/// The definitions a [`CurrentSessionScheduleToolDispatcher`] has built from
/// the wrapped tools' own, for the wrapped definitions of its latest
/// listing.
///
/// A shown definition is read from the wrapped definition and from nothing
/// else ([`current_session_tool_def`]), so it is built once for a wrapped
/// definition and listed for as long as the wrapped tools list that same
/// definition. Each entry holds the wrapped definition it was built from,
/// which is how the next listing recognises it: while the entry lives no
/// other definition can be that object.
///
/// A listing whose wrapped definitions are not the kept ones, one for one,
/// builds from the ones it does not know and keeps the entries of what it
/// listed and no other: nothing is kept of a wrapped definition that is
/// listed no more. The entries go with the dispatcher.
#[derive(Default)]
struct ShownDefinitions {
    of_latest_listing: std::sync::Mutex<Vec<ShownDefinition>>,
}

struct ShownDefinition {
    /// The wrapped tools' definition `shown` was built from.
    wrapped: Arc<ToolDef>,
    shown: Arc<ToolDef>,
}

impl ShownDefinitions {
    /// The definitions shown for the entries of `wrapped`, in their order.
    fn shown_for(&self, wrapped: &[meerkat_core::ToolCatalogEntry]) -> Vec<Arc<ToolDef>> {
        let mut kept = self
            .of_latest_listing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let as_kept = kept.len() == wrapped.len()
            && kept
                .iter()
                .zip(wrapped)
                .all(|(known, entry)| Arc::ptr_eq(&known.wrapped, &entry.tool));
        if !as_kept {
            let listed: Vec<ShownDefinition> = wrapped
                .iter()
                .map(|entry| {
                    let shown = kept
                        .iter()
                        .find(|known| Arc::ptr_eq(&known.wrapped, &entry.tool))
                        .map_or_else(
                            || Arc::new(current_session_tool_def(entry.tool.as_ref())),
                            |known| Arc::clone(&known.shown),
                        );
                    ShownDefinition {
                        wrapped: Arc::clone(&entry.tool),
                        shown,
                    }
                })
                .collect();
            *kept = listed;
        }
        kept.iter().map(|known| Arc::clone(&known.shown)).collect()
    }
}

impl CurrentSessionScheduleToolDispatcher {
    pub fn new(inner: Arc<dyn AgentToolDispatcher>, current_session_id: SessionId) -> Self {
        Self::new_with_resolver(
            inner,
            current_session_id,
            Arc::new(DefaultCurrentSessionScheduleTargetResolver),
        )
    }

    pub fn new_with_resolver(
        inner: Arc<dyn AgentToolDispatcher>,
        current_session_id: SessionId,
        target_resolver: Arc<dyn CurrentSessionScheduleTargetResolver>,
    ) -> Self {
        Self {
            inner,
            current_session_id,
            target_resolver,
            creator_tool_access_policy: None,
            host_default_build: false,
            mob_tools_held: false,
            writer_realm: None,
            shown_definitions: ShownDefinitions::default(),
        }
    }

    /// Say which realm the session these tools are built for stands in.
    /// Only the composition that builds the session says so, from the
    /// build itself (the facade's agent factory). The tools then state it
    /// on every dispatch of that session's turn
    /// ([`meerkat_core::ToolDispatchContext::with_session_realm_stated`]),
    /// where the write of a schedule that creates a session asks whether a
    /// realm its spec names is the writer's own. Not said is unknown, and
    /// a spec that names a realm is then refused.
    #[must_use]
    pub fn with_writer_realm(mut self, writer_realm: Option<meerkat_core::RealmId>) -> Self {
        self.writer_realm = writer_realm;
        self
    }

    /// Say whether the session these tools are built for is built as the
    /// host builds a session by default: under no restriction a session the
    /// host creates with nothing set would not be under. Only the
    /// composition that builds the session says so, from the build itself
    /// (the facade's agent factory). The tools then state it on every
    /// dispatch of that session's turn
    /// ([`meerkat_core::ToolDispatchContext::with_host_default_build_stated`]),
    /// where the write of a schedule that creates a session asks for it.
    /// Not said is unknown, and such a write is refused.
    #[must_use]
    pub fn with_host_default_build(mut self, host_default_build: bool) -> Self {
        self.host_default_build = host_default_build;
        self
    }

    /// Say whether the session these tools are built for holds the mob
    /// tools: the composition that builds the session mounted them for
    /// it. The tools then state it on every dispatch of that session's
    /// turn
    /// ([`meerkat_core::ToolDispatchContext::with_mob_tools_held_stated`]),
    /// where the write of a schedule that spawns or forks a helper asks
    /// for it. Not said is unknown, and such a write is refused.
    #[must_use]
    pub fn with_mob_tools_held(mut self, mob_tools_held: bool) -> Self {
        self.mob_tools_held = mob_tools_held;
        self
    }

    /// Carry the creating session's effective tool access policy so scheduled
    /// helper targets stay contained by it (see the field docs).
    #[must_use]
    pub fn with_creator_tool_access_policy(
        mut self,
        policy: Option<meerkat_core::ops::ToolAccessPolicy>,
    ) -> Self {
        self.creator_tool_access_policy = policy;
        self
    }

    /// The dispatch context a create or update reaches the wrapped tools
    /// with: the call's own, naming this dispatcher's session as the turn's
    /// where the call's names none. The session is the one the tools were
    /// built for, never a value of the call, so the host's judge of the
    /// write ([`crate::ScheduleWriteJudge`]) knows the writer on every
    /// dispatch path.
    fn writer_context(
        &self,
        context: &meerkat_core::ToolDispatchContext,
    ) -> meerkat_core::ToolDispatchContext {
        let context = match context.origin_session_id() {
            Some(_) => context.clone(),
            None => context.clone().with_runtime_identity(
                self.current_session_id.clone(),
                context.interaction_lineage_id(),
            ),
        };
        self.stating_the_build(&context)
    }

    /// The dispatch context a call that is neither a create nor an update
    /// reaches the wrapped tools with. A resume is judged as a write, so
    /// it names this dispatcher's session as its writer exactly as a
    /// create and an update do ([`Self::writer_context`]); every other
    /// call carries only this composition's word about the build.
    fn passed_on_context(
        &self,
        name: &str,
        context: &meerkat_core::ToolDispatchContext,
    ) -> meerkat_core::ToolDispatchContext {
        if name == "meerkat_schedule_resume" {
            self.writer_context(context)
        } else {
            self.stating_the_build(context)
        }
    }

    /// `context` with this composition's word about the build and no
    /// other: the statement is about the session these tools were built
    /// for, is made for no other session's turn, and one that arrives
    /// with the call is not kept. Every call the wrapper passes on goes
    /// through here, so a resume is judged on the same word as a create.
    fn stating_the_build(
        &self,
        context: &meerkat_core::ToolDispatchContext,
    ) -> meerkat_core::ToolDispatchContext {
        let own_turn = context.origin_session_id() == Some(&self.current_session_id);
        let context = context
            .clone()
            .without_host_default_build_stated()
            .with_mob_tools_held_stated(own_turn && self.mob_tools_held)
            .with_session_realm_stated(if own_turn {
                self.writer_realm.clone()
            } else {
                None
            });
        if self.host_default_build && own_turn {
            return context.with_host_default_build_stated();
        }
        context
    }

    fn rewrite_call_arguments(
        &self,
        call: &ToolCallView<'_>,
    ) -> Result<Box<serde_json::value::RawValue>, ToolError> {
        let args: Value = serde_json::from_str(call.args.get()).map_err(|error| {
            ToolError::invalid_arguments(
                call.name,
                format!("invalid schedule tool-call arguments JSON: {error}"),
            )
        })?;
        let rewritten = rewrite_current_session_target(
            args,
            &self.current_session_id,
            self.target_resolver.as_ref(),
        )
        .map_err(|error| ToolError::invalid_arguments(call.name, error))?;
        let rewritten = enforce_creator_tool_access_policy(
            rewritten,
            self.creator_tool_access_policy.as_ref(),
            call.name,
        )?;
        serde_json::value::RawValue::from_string(rewritten.to_string()).map_err(|error| {
            ToolError::invalid_arguments(
                call.name,
                format!("failed to encode rewritten schedule arguments: {error}"),
            )
        })
    }
}

/// Enforce the creating session's tool access policy on scheduled mob
/// spawn/fork-helper targets.
///
/// An ungated creator (`None`) passes through unchanged. For a gated creator,
/// a helper target's `options.tool_access_policy` must resolve to EXACTLY the
/// creator's policy: absent or `inherit` specs are stamped with it, an equal
/// explicit spec passes, and any diverging explicit spec is denied — the
/// scheduled spawn fires later under host authority, so creation is the only
/// seam where the creator's containment can be applied.
fn enforce_creator_tool_access_policy(
    mut args: Value,
    creator: Option<&meerkat_core::ops::ToolAccessPolicy>,
    tool_name: &str,
) -> Result<Value, ToolError> {
    let Some(creator) = creator else {
        return Ok(args);
    };
    let Some(target) = args
        .as_object_mut()
        .and_then(|object| object.get_mut("target"))
        .and_then(Value::as_object_mut)
    else {
        return Ok(args);
    };
    if target.get("target_kind").and_then(Value::as_str) != Some("mob") {
        return Ok(args);
    }
    let is_helper_target = matches!(
        target.get("type").and_then(Value::as_str),
        Some("spawn_helper" | "fork_helper")
    );
    if !is_helper_target {
        return Ok(args);
    }
    if matches!(creator, meerkat_core::ops::ToolAccessPolicy::Inherit) {
        // A creator policy of `Inherit` at this seam is a wiring fault (the
        // spawn chain resolves Inherit before the session is built); refusing
        // helper targets outright is the only fail-closed option.
        return Err(ToolError::access_denied(tool_name));
    }
    let creator_value = serde_json::to_value(creator).map_err(|error| {
        ToolError::execution_failed(format!(
            "tool '{tool_name}' failed to encode the creator tool access policy: {error}"
        ))
    })?;
    let options = target
        .entry("options")
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(options) = options.as_object_mut() else {
        // Malformed options are the schedule service's typed parse error to
        // surface; do not mask it here.
        return Ok(args);
    };
    match options.get("tool_access_policy") {
        None | Some(Value::Null) => {
            options.insert("tool_access_policy".to_string(), creator_value);
        }
        Some(existing) => {
            let requested: meerkat_core::ops::ToolAccessPolicy =
                serde_json::from_value(existing.clone()).map_err(|error| {
                    ToolError::invalid_arguments(
                        tool_name,
                        format!("invalid scheduled helper tool_access_policy: {error}"),
                    )
                })?;
            match requested {
                meerkat_core::ops::ToolAccessPolicy::Inherit => {
                    options.insert("tool_access_policy".to_string(), creator_value);
                }
                explicit if &explicit == creator => {}
                _ => {
                    return Err(ToolError::access_denied(tool_name));
                }
            }
        }
    }
    Ok(args)
}

fn map_schedule_plan_rewrite_error(
    tool_name: &str,
    error: ToolError,
) -> meerkat_core::ToolExecutionResolutionError {
    match error {
        ToolError::NotFound { .. } => meerkat_core::ToolExecutionResolutionError::NotFound {
            tool_name: tool_name.to_string(),
        },
        ToolError::Unavailable { reason, .. } => {
            meerkat_core::ToolExecutionResolutionError::Unavailable {
                tool_name: tool_name.to_string(),
                reason,
            }
        }
        ToolError::AccessDenied { .. } => {
            meerkat_core::ToolExecutionResolutionError::AccessDenied {
                tool_name: tool_name.to_string(),
            }
        }
        ToolError::InvalidArguments { reason, .. } => {
            meerkat_core::ToolExecutionResolutionError::InvalidArguments {
                tool_name: tool_name.to_string(),
                reason,
            }
        }
        other => meerkat_core::ToolExecutionResolutionError::InvalidArguments {
            tool_name: tool_name.to_string(),
            reason: format!("schedule call rewrite failed before dispatch: {other}"),
        },
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for CurrentSessionScheduleToolDispatcher {
    async fn resolve_tool_application(
        &self,
        source_tool: &str,
        request: &meerkat_core::ToolApplicationRequest,
        invocation: &serde_json::Value,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<meerkat_core::tool_application::ToolApplicationResolution, ToolError> {
        let catalog = self.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == source_tool)
            .ok_or_else(|| ToolError::not_found(source_tool))?;
        if let Some(reason) = entry.callability.unavailable_reason() {
            return Err(ToolError::unavailable(source_tool, reason));
        }
        self.inner
            .resolve_tool_application(source_tool, request, invocation, context)
            .await
    }

    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.tool_catalog()
            .iter()
            .filter(|entry| entry.callability.is_callable())
            .map(|entry| Arc::clone(&entry.tool))
            .collect::<Vec<_>>()
            .into()
    }

    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        self.inner.tool_catalog_capabilities()
    }

    fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        let wrapped = self.inner.tool_catalog();
        let shown = self.shown_definitions.shown_for(&wrapped);
        wrapped
            .iter()
            .zip(shown)
            .map(|(entry, tool)| {
                let mut rewritten = entry.clone();
                rewritten.tool = tool;
                rewritten
            })
            .collect::<Vec<_>>()
            .into()
    }

    fn pending_catalog_sources(&self) -> Arc<[String]> {
        self.inner.pending_catalog_sources()
    }

    fn execution_binding_fingerprint(
        &self,
        tool_name: &str,
    ) -> Result<
        meerkat_core::EphemeralToolBindingFingerprint,
        meerkat_core::ToolExecutionResolutionError,
    > {
        let catalog = self.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == tool_name)
            .ok_or_else(|| meerkat_core::ToolExecutionResolutionError::NotFound {
                tool_name: tool_name.to_string(),
            })?;
        Ok(
            meerkat_core::ephemeral_tool_catalog_binding_fingerprint(entry)
                .with_live_authority(0, 0)
                .with_dependency(&self.inner.execution_binding_fingerprint(tool_name)?),
        )
    }

    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        dispatch_context: &meerkat_core::ToolDispatchContext,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
    ) -> Result<meerkat_core::ResolvedToolExecutionPlan, meerkat_core::ToolExecutionResolutionError>
    {
        let catalog = self.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == call.name)
            .ok_or_else(|| meerkat_core::ToolExecutionResolutionError::NotFound {
                tool_name: call.name.to_string(),
            })?;
        if let Some(reason) = entry.callability.unavailable_reason() {
            return Err(meerkat_core::ToolExecutionResolutionError::Unavailable {
                tool_name: call.name.to_string(),
                reason,
            });
        }

        if call.name != "meerkat_schedule_create" && call.name != "meerkat_schedule_update" {
            return self
                .inner
                .resolve_execution_plan(call, dispatch_context, resolution_context);
        }

        let rewritten_raw = self
            .rewrite_call_arguments(&call)
            .map_err(|error| map_schedule_plan_rewrite_error(call.name, error))?;
        self.inner.resolve_execution_plan(
            ToolCallView {
                id: call.id,
                name: call.name,
                args: &rewritten_raw,
            },
            dispatch_context,
            resolution_context,
        )
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        self.dispatch_with_context(call, &meerkat_core::ToolDispatchContext::default())
            .await
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        let catalog = self.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == call.name)
            .ok_or_else(|| ToolError::not_found(call.name))?;
        if let Some(reason) = entry.callability.unavailable_reason() {
            return Err(ToolError::unavailable(call.name, reason));
        }

        if call.name != "meerkat_schedule_create" && call.name != "meerkat_schedule_update" {
            return self
                .inner
                .dispatch_with_context(call, &self.passed_on_context(call.name, context))
                .await;
        }

        let rewritten_raw = self.rewrite_call_arguments(&call)?;
        let context = self.writer_context(context);
        self.inner
            .dispatch_with_context(
                ToolCallView {
                    id: call.id,
                    name: call.name,
                    args: &rewritten_raw,
                },
                &context,
            )
            .await
    }

    async fn dispatch_resolved_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &meerkat_core::ToolDispatchContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        let catalog = self.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == call.name)
            .ok_or_else(|| ToolError::not_found(call.name))?;
        if let Some(reason) = entry.callability.unavailable_reason() {
            return Err(ToolError::unavailable(call.name, reason));
        }

        if call.name != "meerkat_schedule_create" && call.name != "meerkat_schedule_update" {
            return self
                .inner
                .dispatch_resolved_with_context(
                    call,
                    &self.passed_on_context(call.name, context),
                    plan,
                )
                .await;
        }

        let rewritten_raw = self.rewrite_call_arguments(&call)?;
        let context = self.writer_context(context);
        self.inner
            .dispatch_resolved_with_context(
                ToolCallView {
                    id: call.id,
                    name: call.name,
                    args: &rewritten_raw,
                },
                &context,
                plan,
            )
            .await
    }
}

pub async fn handle_schedule_tools_call(
    service: &ScheduleService,
    name: &str,
    arguments: &Value,
) -> Result<Value, ScheduleToolError> {
    // The direct call of a host surface (`schedule/call`, `POST /schedule/call`,
    // the MCP server's `tools/call`): a write that names no answer answers
    // the whole schedule, as it did before a write could answer a receipt.
    run_schedule_tools_call(service, name, arguments, MutationAnswer::Full)
        .await
        .map_err(ScheduleToolFailure::into_wire_error)
}

/// Why a schedule tool call failed. The service's error stays typed until a
/// caller renders it, so the in-process tool dispatchers can report a stopped
/// schedule host as an unavailable tool while the wire keeps its error code.
pub(crate) enum ScheduleToolFailure {
    /// The call's arguments, or the encoding of its result.
    Call(ScheduleToolError),
    /// The schedule service refused or failed the operation.
    Service(ScheduleDomainError),
}

impl From<ScheduleToolError> for ScheduleToolFailure {
    fn from(error: ScheduleToolError) -> Self {
        Self::Call(error)
    }
}

impl From<ScheduleDomainError> for ScheduleToolFailure {
    fn from(error: ScheduleDomainError) -> Self {
        Self::Service(error)
    }
}

impl ScheduleToolFailure {
    /// The agent-facing error when the surface's schedule host stopped and
    /// no host judges identity targets: a host attached later judges them
    /// again, so the tool is unavailable for now rather than failed.
    pub(crate) fn unavailable_tool_error(&self, name: &str) -> Option<ToolError> {
        matches!(self, Self::Service(ScheduleDomainError::DriverStopped))
            .then(|| ToolError::unavailable(name, ToolUnavailableReason::TemporarilyUnavailable))
    }

    /// The wire error for this failure.
    pub(crate) fn into_wire_error(self) -> ScheduleToolError {
        match self {
            Self::Call(error) => error,
            Self::Service(error) => map_schedule_error(error),
        }
    }
}

/// The `expires_at_utc` member of a create or an update call. It is not a
/// member of the request the call decodes, so it is read here, typed: left
/// out, the schedule keeps what it has; `null` removes the expiry; a UTC
/// time sets it. Anything else is refused, never dropped.
fn expiry_argument(
    name: &str,
    arguments: &Value,
) -> Result<crate::ScheduleExpiryChange, ScheduleToolError> {
    match arguments.get("expires_at_utc") {
        None => Ok(crate::ScheduleExpiryChange::Keep),
        Some(Value::Null) => Ok(crate::ScheduleExpiryChange::Clear),
        Some(value) => serde_json::from_value::<DateTime<Utc>>(value.clone())
            .map(crate::ScheduleExpiryChange::Set)
            .map_err(|error| {
                ScheduleToolError::invalid_arguments(format!(
                    "{name}: expires_at_utc is not an RFC 3339 UTC time: {error}"
                ))
            }),
    }
}

/// The `overdue` member of a create or an update call, beside the misfire
/// policy: which overdue occurrences fire. Like the expiry it is not a
/// member of the request the call decodes, so it is read here, typed: left
/// out or `null`, the call names no choice, as on the RPC and REST surfaces;
/// `"each"` or `"latest_only"` names one. Anything else is refused, never
/// dropped.
fn overdue_argument(
    name: &str,
    arguments: &Value,
) -> Result<Option<crate::OverdueCatchUp>, ScheduleToolError> {
    arguments
        .get("overdue")
        .filter(|value| !value.is_null())
        .map(|value| {
            serde_json::from_value::<crate::OverdueCatchUp>(value.clone()).map_err(|error| {
                ScheduleToolError::invalid_arguments(format!(
                    "{name}: overdue is \"each\" or \"latest_only\": {error}"
                ))
            })
        })
        .transpose()
}

/// The `read_at_wake` member of a create or an update call: what the
/// schedule's wakes read for the turn they wake. Read here, typed, like the
/// expiry: left out, the call names no list (an update keeps the list the
/// schedule has); `null` or an empty array removes it; an array replaces
/// it. Anything else is refused, never dropped. Which kinds a schedule can
/// hold and how many is the service's to refuse.
fn read_at_wake_argument(
    name: &str,
    arguments: &Value,
) -> Result<Option<Vec<crate::ScheduleWakeReference>>, ScheduleToolError> {
    match arguments.get("read_at_wake") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(Vec::new())),
        Some(value) => serde_json::from_value::<Vec<crate::ScheduleWakeReference>>(value.clone())
            .map(Some)
            .map_err(|error| {
                ScheduleToolError::invalid_arguments(format!(
                    "{name}: read_at_wake is a list of references, each \
                     {{\"kind\":\"work_item\",\"id\":...}} or \
                     {{\"kind\":\"file\",\"path\":...}}: {error}"
                ))
            }),
    }
}

/// The `condition` member of a create or an update call: the name of a
/// condition the host registered. Left out, the schedule keeps what it
/// has; `null` removes it; a name sets it. Anything else is refused, never
/// dropped. Whether the host registered the name is the service's to
/// refuse.
fn condition_argument(
    name: &str,
    arguments: &Value,
) -> Result<crate::ScheduleConditionChange, ScheduleToolError> {
    match arguments.get("condition") {
        None => Ok(crate::ScheduleConditionChange::Keep),
        Some(Value::Null) => Ok(crate::ScheduleConditionChange::Clear),
        Some(Value::String(condition)) => Ok(crate::ScheduleConditionChange::Set(
            crate::ScheduleConditionName::new(condition.clone()),
        )),
        Some(_) => Err(ScheduleToolError::invalid_arguments(format!(
            "{name}: condition is the name of a condition the host registered, or null"
        ))),
    }
}

/// The `successor` member of a create or an update call: the id of the
/// schedule that takes this one's place once it has expired. Left out, the
/// schedule keeps what it names; `null` removes it; a schedule id sets it.
/// Anything else is refused, never dropped. Whether the store holds that
/// schedule is the service's to refuse.
fn successor_argument(
    name: &str,
    arguments: &Value,
) -> Result<crate::ScheduleSuccessorChange, ScheduleToolError> {
    match arguments.get("successor") {
        None => Ok(crate::ScheduleSuccessorChange::Keep),
        Some(Value::Null) => Ok(crate::ScheduleSuccessorChange::Clear),
        Some(Value::String(successor)) => {
            parse_schedule_id(successor).map(crate::ScheduleSuccessorChange::Set)
        }
        Some(_) => Err(ScheduleToolError::invalid_arguments(format!(
            "{name}: successor is a schedule_id, or null"
        ))),
    }
}

/// The members of a create or an update call that the request it decodes
/// does not hold, as the one options value the service takes beside it.
fn definition_options(
    name: &str,
    arguments: &Value,
) -> Result<crate::ScheduleDefinitionOptions, ScheduleToolError> {
    let mut options = crate::ScheduleDefinitionOptions::default()
        .with_expiry(expiry_argument(name, arguments)?)
        .with_condition(condition_argument(name, arguments)?)
        .with_successor(successor_argument(name, arguments)?);
    if let Some(overdue) = overdue_argument(name, arguments)? {
        options = options.with_overdue(overdue);
    }
    if let Some(references) = read_at_wake_argument(name, arguments)? {
        options = options.with_read_at_wake(references);
    }
    Ok(options)
}

/// Run one schedule tool. `unnamed` is the answer a write gives a call that
/// names none: the surface's own, a receipt on an agent's tool dispatch and
/// the whole schedule on a host's direct call. A call's `answer` argument
/// names the other.
///
/// The schedule tools' door. A schedule the host keeps as its own
/// ([`ScheduleService::is_host_owned`]) is not a caller's to see or write
/// here: the list leaves it out, a get and a read of its occurrences answer
/// as for an id that names nothing, and so do an update, a pause, a resume
/// and a delete. A create on a name the host reserved or keeps as its own,
/// and an update that retargets a schedule to one, are refused as the
/// call's arguments.
pub(crate) async fn run_schedule_tools_call(
    service: &ScheduleService,
    name: &str,
    arguments: &Value,
    unnamed: MutationAnswer,
) -> Result<Value, ScheduleToolFailure> {
    match name {
        "meerkat_schedule_create" => {
            let answer = MutationAnswer::of(name, arguments, unnamed)?;
            let request: CreateScheduleRequest = parse_args(name, arguments)?;
            refuse_reserved_host_runnable(service, &request.target)?;
            let options = definition_options(name, arguments)?;
            let schedule = service.create_with_options(request, &options).await?;
            mutation_answer(name, answer, &schedule, ScheduleChange::Created)
        }
        "meerkat_schedule_get" => {
            let args: ScheduleIdArgs = parse_args(name, arguments)?;
            let schedule_id = parse_schedule_id(&args.schedule_id)?;
            let schedule = service.get_at_callers_door(&schedule_id).await?;
            Ok(encode(name, ScheduleDetail::read(&schedule))?)
        }
        "meerkat_schedule_list" => {
            let args: ListArgs = parse_args(name, arguments)?;
            list_schedule_summaries(service, &args, &|_| true).await
        }
        "meerkat_schedule_update" => {
            let answer = MutationAnswer::of(name, arguments, unnamed)?;
            let args: UpdateScheduleArgs = parse_args(name, arguments)?;
            let schedule_id = parse_schedule_id(&args.schedule_id)?;
            let options = definition_options(name, arguments)?;
            let changed = ScheduleChange::updated(&args.update).with_options_named(arguments);
            if let Some(target) = &args.update.target {
                refuse_reserved_host_runnable(service, target)?;
            }
            let schedule = service
                .update_with_options_at_callers_door(&schedule_id, args.update, &options)
                .await?;
            mutation_answer(name, answer, &schedule, changed)
        }
        "meerkat_schedule_pause" => {
            let answer = MutationAnswer::of(name, arguments, unnamed)?;
            let args: ScheduleIdArgs = parse_args(name, arguments)?;
            let schedule_id = parse_schedule_id(&args.schedule_id)?;
            service.get_at_callers_door(&schedule_id).await?;
            let schedule = service.pause(&schedule_id).await?;
            mutation_answer(name, answer, &schedule, ScheduleChange::Paused)
        }
        "meerkat_schedule_resume" => {
            let answer = MutationAnswer::of(name, arguments, unnamed)?;
            let args: ScheduleIdArgs = parse_args(name, arguments)?;
            let schedule_id = parse_schedule_id(&args.schedule_id)?;
            service.get_at_callers_door(&schedule_id).await?;
            let schedule = service.resume(&schedule_id).await?;
            mutation_answer(name, answer, &schedule, ScheduleChange::Resumed)
        }
        "meerkat_schedule_delete" => {
            let answer = MutationAnswer::of(name, arguments, unnamed)?;
            let args: ScheduleIdArgs = parse_args(name, arguments)?;
            let schedule_id = parse_schedule_id(&args.schedule_id)?;
            service.get_at_callers_door(&schedule_id).await?;
            let schedule = service.delete(&schedule_id).await?;
            mutation_answer(name, answer, &schedule, ScheduleChange::Deleted)
        }
        "meerkat_schedule_occurrences" => {
            let args: OccurrencesArgs = parse_args(name, arguments)?;
            let schedule_id = parse_schedule_id(&args.schedule_id)?;
            bounded_occurrences(service, &schedule_id, &args).await
        }
        other => Err(ScheduleToolError::invalid_arguments(format!(
            "unknown schedule tool: {other}"
        ))
        .into()),
    }
}

/// The tools' refusal of a target on a host runnable the host keeps for
/// itself ([`ScheduleService::reserve_host_runnable`]): the call's
/// arguments are refused, naming the runnable. Asked about the target a
/// create writes and the target an update writes, before anything is
/// written. The service's own `create` and `update` are a host's writes
/// and do not ask.
fn refuse_reserved_host_runnable(
    service: &ScheduleService,
    target: &TargetBinding,
) -> Result<(), ScheduleToolError> {
    service
        .refuse_reserved_host_runnable(target)
        .map_err(|refusal| ScheduleToolError::invalid_arguments(refusal.to_string()))
}

fn parse_args<T>(name: &str, arguments: &Value) -> Result<T, ScheduleToolError>
where
    T: DeserializeOwned,
{
    serde_json::from_value(arguments.clone()).map_err(|error| {
        ScheduleToolError::invalid_arguments(format!("invalid arguments for {name}: {error}"))
    })
}

fn parse_schedule_id(raw: &str) -> Result<ScheduleId, ScheduleToolError> {
    ScheduleId::parse(raw).map_err(|error| {
        ScheduleToolError::invalid_arguments(format!("invalid schedule_id: {error}"))
    })
}

fn encode(name: &str, value: impl Serialize) -> Result<Value, ScheduleToolError> {
    serde_json::to_value(value).map_err(|error| {
        ScheduleToolError::internal(format!("failed to encode {name} result: {error}"))
    })
}

/// The page size a `limit` option asks for: `DEFAULT_PAGE` without one, at
/// most `MAX_PAGE` (a larger limit returns that many rows, and the page's
/// `has_more` says more follow), and refused at 0. A negative or non-integer
/// limit never gets here: its arguments do not parse.
fn page_limit(limit: Option<usize>) -> Result<usize, ScheduleToolError> {
    match limit {
        Some(0) => Err(ScheduleToolError::invalid_arguments(
            "limit must be at least 1",
        )),
        Some(limit) => Ok(limit.min(MAX_PAGE)),
        None => Ok(DEFAULT_PAGE),
    }
}

/// An opaque page cursor: `prefix` and the hex of `body`.
fn encode_cursor(prefix: &str, body: &str) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut cursor = String::with_capacity(prefix.len() + body.len() * 2);
    cursor.push_str(prefix);
    for byte in body.bytes() {
        cursor.push(char::from(DIGITS[usize::from(byte >> 4)]));
        cursor.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    cursor
}

/// The body of a cursor [`encode_cursor`] wrote with `prefix`, or `None` for
/// anything else.
fn decode_cursor(prefix: &str, raw: &str) -> Option<String> {
    let hex = raw.strip_prefix(prefix)?;
    if !hex.len().is_multiple_of(2) || !hex.is_ascii() {
        return None;
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|at| {
            hex.get(at..at + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
        })
        .collect::<Option<Vec<u8>>>()?;
    String::from_utf8(bytes).ok()
}

/// The public shape of one schedule in a tool reply: the fields of the
/// `schedule/*` RPC answer (`meerkat_contracts::wire::ScheduleAnswer`: the
/// released projection `wire::Schedule` and the keys beside it; contracts
/// rows keep the two equal). The
/// persistence serializer also writes
/// the machine state, which repeats the trigger, the whole target and the
/// superseded acks as escaped keys; that is the store's, not the caller's.
///
/// `ended` is the read's ([`Self::read`], `meerkat_schedule_get`): why the
/// schedule has ended and when, present only for an ended schedule. The
/// replies of the tools that write a schedule ([`Self::of`]) do not carry
/// it.
#[derive(Serialize)]
struct ScheduleDetail<'a> {
    schedule_id: &'a ScheduleId,
    phase: SchedulePhase,
    #[serde(skip_serializing_if = "Option::is_none")]
    ended: Option<ScheduleEnded>,
    /// The expiry the schedule carries, part of its definition: present in
    /// every reply for a schedule that has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_at_utc: Option<DateTime<Utc>>,
    revision: ScheduleRevision,
    trigger: &'a TriggerSpec,
    target: &'a TargetBinding,
    misfire_policy: &'a MisfirePolicy,
    /// Which overdue occurrences fire, part of the definition beside the
    /// misfire policy: present in every reply for a schedule that fires
    /// the newest only, left out for one that fires each.
    #[serde(skip_serializing_if = "Option::is_none")]
    overdue: Option<crate::OverdueCatchUp>,
    /// What the schedule's wakes read for the turn they wake: present in
    /// every reply for a schedule that holds references.
    #[serde(skip_serializing_if = "<[crate::ScheduleWakeReference]>::is_empty")]
    read_at_wake: &'a [crate::ScheduleWakeReference],
    /// The condition the host checks before each occurrence fires: present
    /// in every reply for a schedule that names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    condition: Option<&'a crate::ScheduleConditionName>,
    /// The schedule that takes this one's place once it has expired:
    /// present in every reply for a schedule that names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    successor: Option<&'a ScheduleId>,
    overlap_policy: &'a OverlapPolicy,
    missing_target_policy: &'a MissingTargetPolicy,
    next_occurrence_ordinal: OccurrenceOrdinal,
    #[serde(skip_serializing_if = "Option::is_none")]
    planning_cursor_utc: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    superseded_ack_ids: Option<&'a BTreeSet<OccurrenceId>>,
    #[serde(flatten)]
    config: &'a ScheduleConfig,
}

impl<'a> ScheduleDetail<'a> {
    /// The schedule as a read answers it: [`Self::of`] and, for an ended
    /// schedule, its end.
    fn read(schedule: &'a Schedule) -> Self {
        Self {
            ended: schedule.ended(),
            ..Self::of(schedule)
        }
    }

    fn of(schedule: &'a Schedule) -> Self {
        Self {
            schedule_id: &schedule.schedule_id,
            phase: schedule.phase,
            ended: None,
            expires_at_utc: schedule.expires_at_utc(),
            revision: schedule.revision,
            trigger: &schedule.trigger,
            target: &schedule.target,
            misfire_policy: &schedule.misfire_policy,
            overdue: Some(schedule.overdue()).filter(|overdue| overdue.is_latest_only()),
            read_at_wake: schedule.read_at_wake(),
            condition: schedule.condition(),
            successor: schedule.successor(),
            overlap_policy: &schedule.overlap_policy,
            missing_target_policy: &schedule.missing_target_policy,
            next_occurrence_ordinal: schedule.next_occurrence_ordinal,
            planning_cursor_utc: schedule.planning_cursor_utc,
            superseded_ack_ids: (!schedule.superseded_ack_ids.is_empty())
                .then_some(&schedule.superseded_ack_ids),
            config: &schedule.config,
        }
    }
}

/// What a tool that writes a schedule answers with: its `answer` argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MutationAnswer {
    /// The receipt of the write.
    Receipt,
    /// The whole schedule as the write left it, in the shape of
    /// `meerkat_schedule_get`.
    Full,
}

impl MutationAnswer {
    /// Read the `answer` argument of a mutation call. A call that names
    /// none is answered `unnamed`, the surface's own answer.
    fn of(name: &str, arguments: &Value, unnamed: Self) -> Result<Self, ScheduleToolError> {
        match arguments.get("answer") {
            None => Ok(unnamed),
            Some(value) => serde_json::from_value(value.clone()).map_err(|_| {
                ScheduleToolError::invalid_arguments(format!(
                    "invalid arguments for {name}: answer must be \"receipt\" or \"full\""
                ))
            }),
        }
    }
}

/// What a write changed.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ScheduleChange {
    Created,
    Updated {
        /// The fields the update set, by their argument names.
        fields: Vec<&'static str>,
    },
    Paused,
    Resumed,
    Deleted,
}

impl ScheduleChange {
    /// The fields `request` set.
    fn updated(request: &UpdateScheduleRequest) -> Self {
        let UpdateScheduleRequest {
            expected_revision: _,
            name,
            description,
            trigger,
            target,
            misfire_policy,
            overlap_policy,
            missing_target_policy,
            planning_horizon_days,
            planning_horizon_occurrences,
            labels,
        } = request;
        let set = [
            ("name", name.is_some()),
            ("description", description.is_some()),
            ("trigger", trigger.is_some()),
            ("target", target.is_some()),
            ("misfire_policy", misfire_policy.is_some()),
            ("overlap_policy", overlap_policy.is_some()),
            ("missing_target_policy", missing_target_policy.is_some()),
            ("planning_horizon_days", planning_horizon_days.is_some()),
            (
                "planning_horizon_occurrences",
                planning_horizon_occurrences.is_some(),
            ),
            ("labels", labels.is_some()),
        ];
        Self::Updated {
            fields: set
                .into_iter()
                .filter_map(|(name, is_set)| is_set.then_some(name))
                .collect(),
        }
    }

    /// An update's change with the members of the definition the call
    /// named beside its request ([`definition_options`]), by their
    /// argument names, after the request's own. A member the call left out
    /// is not named; `overdue` is named only where the call states a
    /// choice, since a `null` there names none.
    fn with_options_named(mut self, arguments: &Value) -> Self {
        if let Self::Updated { fields } = &mut self {
            for member in ["expires_at_utc", "read_at_wake", "condition", "successor"] {
                if arguments.get(member).is_some() {
                    fields.push(member);
                }
            }
            if arguments
                .get("overdue")
                .is_some_and(|value| !value.is_null())
            {
                fields.push("overdue");
            }
        }
        self
    }

    /// Whether the write stated a target: a create always does, an update
    /// does when it set one.
    fn states_target(&self) -> bool {
        match self {
            Self::Created => true,
            Self::Updated { fields } => fields.contains(&"target"),
            Self::Paused | Self::Resumed | Self::Deleted => false,
        }
    }
}

/// The receipt of a write to a schedule: enough to go on, and never the
/// schedule. It names the schedule, its phase and revision after the write,
/// what the write changed, and the ordinal its next planned occurrence gets.
/// The trigger, the target's action and the policies are one
/// `meerkat_schedule_get` away.
///
/// It is answered flat: `schedule_id`, `phase`, `revision` and
/// `next_occurrence_ordinal` are the members of the same name the whole
/// schedule has, where it has them, so a caller that reads only those reads
/// either answer. `changed` is the receipt's own.
///
/// A write that stated a target (a create, and an update that set one) also
/// answers `target`: where the schedule is aimed as it is stored after the
/// write, by the target's kind and ids and nothing of its action. That is
/// not always the form the call wrote (a host can store a session target as
/// the target of the member that holds the session), and a receipt is never
/// silent about it.
#[derive(Serialize)]
struct ScheduleReceipt<'a> {
    schedule_id: &'a ScheduleId,
    phase: SchedulePhase,
    revision: ScheduleRevision,
    changed: ScheduleChange,
    next_occurrence_ordinal: OccurrenceOrdinal,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<Value>,
}

/// Where `schedule` is aimed as it is stored: its target's kind and ids,
/// exactly the `target` of its row in `meerkat_schedule_list`
/// (`summary_target`), without the action, the prompt or any other payload.
fn receipt_target(name: &str, schedule: &Schedule) -> Result<Value, ScheduleToolError> {
    Ok(Value::Object(summary_target(&encode(
        name,
        &schedule.target,
    )?)))
}

/// The answer of a tool whose write left `schedule`: its receipt, or the
/// whole schedule when the call asked for it.
fn mutation_answer(
    name: &str,
    answer: MutationAnswer,
    schedule: &Schedule,
    changed: ScheduleChange,
) -> Result<Value, ScheduleToolFailure> {
    Ok(match answer {
        MutationAnswer::Full => encode(name, ScheduleDetail::of(schedule))?,
        MutationAnswer::Receipt => {
            let target = if changed.states_target() {
                Some(receipt_target(name, schedule)?)
            } else {
                None
            };
            encode(
                name,
                ScheduleReceipt {
                    schedule_id: &schedule.schedule_id,
                    phase: schedule.phase,
                    revision: schedule.revision,
                    changed,
                    next_occurrence_ordinal: schedule.next_occurrence_ordinal,
                    target,
                },
            )?
        }
    })
}

/// The public shape of one occurrence in a full tool reply: the fields of
/// the `schedule/occurrences` RPC projection. The persistence serializer also
/// writes the machine state, which repeats the trigger and the whole target
/// as escaped keys, and the claim token; neither is the caller's.
#[derive(Serialize)]
struct OccurrenceDetail<'a> {
    occurrence_id: &'a OccurrenceId,
    schedule_id: &'a ScheduleId,
    schedule_revision: ScheduleRevision,
    occurrence_ordinal: OccurrenceOrdinal,
    phase: OccurrencePhase,
    due_at_utc: DateTime<Utc>,
    trigger_snapshot: &'a TriggerSpec,
    target_snapshot: &'a TargetBinding,
    misfire_policy: &'a MisfirePolicy,
    overlap_policy: &'a OverlapPolicy,
    missing_target_policy: &'a MissingTargetPolicy,
    #[serde(skip_serializing_if = "Option::is_none")]
    claimed_by: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lease_expires_at_utc: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    delivery_correlation_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_receipt: Option<&'a DeliveryReceipt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure_class: Option<OccurrenceFailureClass>,
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime_outcome: Option<&'a RuntimeDeliveryOutcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure_detail: Option<&'a str>,
    attempt_count: u32,
    created_at_utc: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    claimed_at_utc: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dispatched_at_utc: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    completed_at_utc: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    superseded_by_revision: Option<ScheduleRevision>,
    #[serde(skip_serializing_if = "Option::is_none")]
    superseded_by_occurrence: Option<OccurrenceId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    missed_due_times: Option<u64>,
    /// Present, and true, for an occurrence that ended skipped because its
    /// schedule's condition was not met when it was due to fire.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    condition_not_met: bool,
}

impl<'a> OccurrenceDetail<'a> {
    fn of(occurrence: &'a Occurrence) -> Self {
        Self {
            occurrence_id: &occurrence.occurrence_id,
            schedule_id: &occurrence.schedule_id,
            schedule_revision: occurrence.schedule_revision,
            occurrence_ordinal: occurrence.occurrence_ordinal,
            phase: occurrence.phase,
            due_at_utc: occurrence.due_at_utc,
            trigger_snapshot: &occurrence.trigger_snapshot,
            target_snapshot: &occurrence.target_snapshot,
            misfire_policy: &occurrence.misfire_policy,
            overlap_policy: &occurrence.overlap_policy,
            missing_target_policy: &occurrence.missing_target_policy,
            claimed_by: occurrence.claimed_by.as_deref(),
            lease_expires_at_utc: occurrence.lease_expires_at_utc,
            delivery_correlation_id: occurrence.delivery_correlation_id.as_deref(),
            last_receipt: occurrence.last_receipt.as_ref(),
            failure_class: occurrence.failure_class,
            runtime_outcome: occurrence.runtime_outcome.as_ref(),
            failure_detail: occurrence.failure_detail.as_deref(),
            attempt_count: occurrence.attempt_count,
            created_at_utc: occurrence.created_at_utc,
            claimed_at_utc: occurrence.claimed_at_utc,
            dispatched_at_utc: occurrence.dispatched_at_utc,
            completed_at_utc: occurrence.completed_at_utc,
            superseded_by_revision: occurrence.superseded_by_revision,
            superseded_by_occurrence: occurrence.superseded_by_occurrence(),
            missed_due_times: occurrence.missed_due_times(),
            condition_not_met: occurrence.condition_not_met(),
        }
    }
}

/// `meerkat_schedule_list`: one page of schedule summaries in creation order.
/// The store returns every live schedule; the schedules `keep` admits that
/// match the call's filters (`phase`, `target_id`) are ordered, the cursor
/// and the page cut are applied here, so the reply stays bounded whatever the
/// realm holds and whatever order a host-injected store returns. Every filter
/// applies before the page cut, so neither a host's filter nor the call's
/// leaves a short page or a gap: a page holds only matching schedules, and a
/// cursor continues the same filtered listing.
async fn list_schedule_summaries(
    service: &ScheduleService,
    args: &ListArgs,
    keep: &(dyn Fn(&Schedule) -> bool + Send + Sync),
) -> Result<Value, ScheduleToolFailure> {
    let limit = page_limit(args.limit)?;
    let after_key = args
        .cursor
        .as_deref()
        .map(SchedulePageKey::decode)
        .transpose()?;
    if args.phase == Some(SchedulePhase::Deleted) {
        return Err(ScheduleToolError::invalid_arguments(
            "deleted schedules are not listed; phase must be active or paused",
        )
        .into());
    }
    let wanted_target = match args.target_id.as_deref().map(str::trim) {
        Some("") => {
            return Err(ScheduleToolError::invalid_arguments("target_id must not be empty").into());
        }
        other => other,
    };
    let mut schedules = service.list().await?;
    // The host's own schedules are never a caller's to list, whatever a
    // host's filter admits.
    schedules.retain(|schedule| !service.is_host_owned(schedule) && keep(schedule));
    if let Some(phase) = args.phase {
        schedules.retain(|schedule| schedule.phase == phase);
    }
    if let Some(wanted) = wanted_target {
        let mut named = Vec::with_capacity(schedules.len());
        for schedule in schedules {
            let target = encode("meerkat_schedule_list", &schedule.target)?;
            if TARGET_ID_KEYS
                .iter()
                .any(|key| target.get(key).and_then(Value::as_str) == Some(wanted))
            {
                named.push(schedule);
            }
        }
        schedules = named;
    }
    schedules.sort_by_cached_key(SchedulePageKey::of);
    if let Some(after) = &after_key {
        schedules.retain(|schedule| SchedulePageKey::of(schedule) > *after);
    }
    let has_more = schedules.len() > limit;
    schedules.truncate(limit);
    let next_cursor = if has_more {
        schedules
            .last()
            .map(|last| SchedulePageKey::of(last).encode())
    } else {
        None
    };
    let returned = schedules.len();
    let rows = schedules
        .iter()
        .map(schedule_summary)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(encode(
        "meerkat_schedule_list",
        json!({
            "schedules": rows,
            "page": {
                "returned": returned,
                "has_more": has_more,
                "next_cursor": next_cursor,
            },
        }),
    )?)
}

/// The order `meerkat_schedule_list` pages in, and the position a page cursor
/// names: creation time, then schedule id. Callers see the cursor only as an
/// opaque string.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SchedulePageKey {
    created_at_utc: DateTime<Utc>,
    schedule_id: ScheduleId,
}

impl SchedulePageKey {
    fn of(schedule: &Schedule) -> Self {
        Self {
            created_at_utc: schedule.config.created_at_utc,
            schedule_id: schedule.schedule_id.clone(),
        }
    }

    fn encode(&self) -> String {
        encode_cursor(
            SCHEDULE_CURSOR_PREFIX,
            &format!(
                "{}.{}.{}",
                self.created_at_utc.timestamp(),
                self.created_at_utc.timestamp_subsec_nanos(),
                self.schedule_id
            ),
        )
    }

    fn decode(raw: &str) -> Result<Self, ScheduleToolError> {
        let invalid = || ScheduleToolError::invalid_arguments("invalid cursor");
        let body = decode_cursor(SCHEDULE_CURSOR_PREFIX, raw).ok_or_else(invalid)?;
        let mut parts = body.split('.');
        let (Some(seconds), Some(nanos), Some(schedule_id), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(invalid());
        };
        let created_at_utc = DateTime::<Utc>::from_timestamp(
            seconds.parse().map_err(|_| invalid())?,
            nanos.parse().map_err(|_| invalid())?,
        )
        .ok_or_else(invalid)?;
        Ok(Self {
            created_at_utc,
            schedule_id: ScheduleId::parse(schedule_id).map_err(|_| invalid())?,
        })
    }
}

/// One row of a `meerkat_schedule_list` page: which schedule it is, its
/// phase and revision, when it fires, which target it names, and a bounded
/// head of its action text, enough to find a schedule and to avoid creating
/// a duplicate. Its action, policies, materialization spec, helper options
/// and params, and what its wakes read, are `meerkat_schedule_get`'s.
fn schedule_summary(schedule: &Schedule) -> Result<Value, ScheduleToolError> {
    let target = summary_target(&encode("meerkat_schedule_list", &schedule.target)?);
    let trigger = summary_trigger(encode("meerkat_schedule_list", &schedule.trigger)?);
    let mut row = json!({
        "schedule_id": schedule.schedule_id,
        "phase": schedule.phase,
        "revision": schedule.revision,
        "trigger": trigger,
        "target": target,
        "created_at_utc": schedule.config.created_at_utc,
        "updated_at_utc": schedule.config.updated_at_utc,
    });
    if let Some(ended) = schedule.ended() {
        row["ended"] = encode("meerkat_schedule_list", ended)?;
    }
    if let Some(expires_at_utc) = schedule.expires_at_utc() {
        row["expires_at_utc"] = json!(expires_at_utc);
    }
    if let Some(condition) = schedule.condition() {
        row["condition"] = json!(condition);
    }
    if let Some(successor) = schedule.successor() {
        row["successor"] = json!(successor);
    }
    if let Some(name) = &schedule.config.name {
        row["name"] = json!(bounded_head(name, SUMMARY_NAME_CHARS));
    }
    if let Some(text) = action_text(&schedule.target) {
        row["action_head"] = json!(bounded_head(&text, ACTION_HEAD_CHARS));
        row["action_chars"] = json!(text.chars().count());
    }
    Ok(row)
}

/// The text a target's action carries: a session or identity prompt, the
/// content a member is sent, the prompt a helper is spawned or forked with,
/// or an event's type. A flow or host runnable target carries params instead
/// and has none.
fn action_text(target: &TargetBinding) -> Option<String> {
    let session_action = |action: &ScheduledSessionAction| match action {
        ScheduledSessionAction::Prompt { prompt, .. } => prompt.text_content(),
        ScheduledSessionAction::Event { event_type, .. } => event_type.clone(),
    };
    match target {
        TargetBinding::Session(binding) => Some(session_action(binding.action())),
        TargetBinding::Identity(binding) => Some(session_action(binding.action())),
        TargetBinding::Mob(binding) => match binding.as_ref() {
            MobTargetBinding::Member {
                action: ScheduledMobAction::Send { content, .. },
                ..
            } => Some(content.text_content()),
            MobTargetBinding::SpawnHelper { prompt, .. }
            | MobTargetBinding::ForkHelper { prompt, .. } => Some(prompt.clone()),
            MobTargetBinding::Flow { .. } => None,
        },
        TargetBinding::HostRunnable(_) => None,
    }
}

/// `text` whole when it has at most `limit` characters, else its first
/// `limit` characters and "...".
fn bounded_head(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((cut, _)) => format!("{}...", &text[..cut]),
        None => text.to_string(),
    }
}

/// Whether `schedule_id` names a schedule the host keeps as its own
/// ([`ScheduleService::is_host_owned`]). The occurrence reads ask it, after
/// they checked their arguments: of the host's own schedule a caller reads
/// what it reads of an id that names nothing, which is no occurrence. Every
/// service keeps the WorkGraph wait host's carrier as the host's own from
/// its construction, so the first check never returns early and the
/// schedule is read once.
async fn names_a_hosts_own_schedule(
    service: &ScheduleService,
    schedule_id: &ScheduleId,
) -> Result<bool, ScheduleDomainError> {
    if !service.keeps_host_owned_runnables() {
        return Ok(false);
    }
    match service.get(schedule_id).await {
        Ok(schedule) => Ok(service.is_host_owned(&schedule)),
        Err(ScheduleDomainError::Store(ScheduleStoreError::ScheduleNotFound { .. })) => Ok(false),
        Err(error) => Err(error),
    }
}

/// `meerkat_schedule_occurrences`. Phase and due bounds go to the store as an
/// [`OccurrenceFilter`], which applies them in its query; the cursor and page
/// cut are applied here on the store's
/// `(due_at, schedule_revision, occurrence_ordinal)` order. Every list reply is
/// paged, `DEFAULT_PAGE` rows unless `limit` says otherwise.
async fn bounded_occurrences(
    service: &ScheduleService,
    schedule_id: &ScheduleId,
    args: &OccurrencesArgs,
) -> Result<Value, ScheduleToolFailure> {
    if let Some(raw) = &args.occurrence_id {
        if args.due_after_utc.is_some()
            || args.due_before_utc.is_some()
            || args.phase.is_some()
            || args.limit.is_some()
            || args.cursor.is_some()
        {
            return Err(ScheduleToolError::invalid_arguments(
                "occurrence_id reads one occurrence; it cannot be combined with \
                 due_after_utc, due_before_utc, phase, limit or cursor",
            )
            .into());
        }
        let occurrence_id = OccurrenceId::parse(raw).map_err(|error| {
            ScheduleToolError::invalid_arguments(format!("invalid occurrence_id: {error}"))
        })?;
        let occurrence = if names_a_hosts_own_schedule(service, schedule_id).await? {
            None
        } else {
            service
                .get_schedule_occurrence(schedule_id, &occurrence_id)
                .await?
        };
        let Some(occurrence) = occurrence else {
            return Err(ScheduleToolError {
                code: NOT_FOUND,
                message: "occurrence not found for this schedule".into(),
                data: None,
            }
            .into());
        };
        let receipts = service.list_occurrence_receipts(&occurrence_id).await?;
        let rendered = render_occurrence(&occurrence, args.view())?;
        let receipts = match args.view() {
            OccurrencesView::Full => encode("meerkat_schedule_occurrences", &receipts)?,
            OccurrencesView::Summary => {
                Value::Array(receipts.iter().map(receipt_summary).collect())
            }
        };
        return Ok(encode(
            "meerkat_schedule_occurrences",
            json!({ "occurrences": [rendered], "receipts": receipts }),
        )?);
    }

    let due_after = parse_due_bound("due_after_utc", args.due_after_utc.as_deref())?;
    let due_before = parse_due_bound("due_before_utc", args.due_before_utc.as_deref())?;
    if let (Some(after), Some(before)) = (due_after, due_before)
        && after > before
    {
        return Err(ScheduleToolError::invalid_arguments(
            "due_after_utc must not be later than due_before_utc",
        )
        .into());
    }
    let limit = page_limit(args.limit)?;
    let after_key = args
        .cursor
        .as_deref()
        .map(OccurrencePageKey::decode)
        .transpose()?;

    // A cursor narrows the store read to rows due at or after its row. Rows at
    // that same instant up to and including the cursor row come back again and
    // are dropped below, so a cursor page reads limit + 2 rows (the cursor's own
    // row plus one to tell has_more) and widens the read only when the dropped
    // rows leave `limit` or fewer: a page never scans the rest of the history.
    let cursor_due = after_key
        .as_ref()
        .and_then(|key| DateTime::<Utc>::from_timestamp_millis(key.due_at_ms));
    let store_due_after = match (due_after, cursor_due) {
        (Some(after), Some(cursor)) => Some(after.max(cursor)),
        (after, cursor) => after.or(cursor),
    };
    let mut fetch = limit + if after_key.is_some() { 2 } else { 1 };
    let hosts_own = names_a_hosts_own_schedule(service, schedule_id).await?;
    let mut rows = loop {
        let mut rows = if hosts_own {
            Vec::new()
        } else {
            service
                .list_occurrences_matching(
                    schedule_id,
                    OccurrenceFilter {
                        schedule_id: None,
                        phase: args.phase,
                        include_terminal: true,
                        due_after_utc: store_due_after,
                        due_before_utc: due_before,
                        limit: Some(fetch),
                    },
                )
                .await?
        };
        let exhausted = rows.len() < fetch;
        rows.sort_by_key(OccurrencePageKey::of);
        if let Some(after) = &after_key {
            rows.retain(|occurrence| OccurrencePageKey::of(occurrence) > *after);
        }
        // Either every row after the cursor is here, or more than a page is:
        // has_more below is exact in both cases.
        if exhausted || rows.len() > limit {
            break rows;
        }
        fetch = fetch.saturating_mul(2);
    };

    let has_more = rows.len() > limit;
    rows.truncate(limit);
    let next_cursor = if has_more {
        rows.last().map(|last| OccurrencePageKey::of(last).encode())
    } else {
        None
    };
    let rendered = rows
        .iter()
        .map(|occurrence| render_occurrence(occurrence, args.view()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(encode(
        "meerkat_schedule_occurrences",
        json!({
            "occurrences": rendered,
            "page": {
                "returned": rows.len(),
                "has_more": has_more,
                "next_cursor": next_cursor,
            },
        }),
    )?)
}

fn parse_due_bound(
    field: &str,
    raw: Option<&str>,
) -> Result<Option<DateTime<Utc>>, ScheduleToolError> {
    raw.map(|value| {
        DateTime::parse_from_rfc3339(value)
            .map(|parsed| parsed.with_timezone(&Utc))
            .map_err(|error| {
                ScheduleToolError::invalid_arguments(format!(
                    "{field} must be an RFC 3339 timestamp: {error}"
                ))
            })
    })
    .transpose()
}

/// The order the store lists one schedule's occurrences in, and the position
/// a page cursor names. A revision bump re-plans with new ordinals and a
/// refill appends later rows, so `(due_at, revision, ordinal)` stays a strict
/// order across both: a row already returned never sorts after the cursor.
/// Callers see the cursor only as an opaque string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct OccurrencePageKey {
    due_at_ms: i64,
    schedule_revision: u64,
    occurrence_ordinal: u64,
}

impl OccurrencePageKey {
    fn of(occurrence: &Occurrence) -> Self {
        Self {
            due_at_ms: occurrence.due_at_utc.timestamp_millis(),
            schedule_revision: occurrence.schedule_revision.0,
            occurrence_ordinal: occurrence.occurrence_ordinal.0,
        }
    }

    fn encode(&self) -> String {
        encode_cursor(
            OCCURRENCE_CURSOR_PREFIX,
            &format!(
                "{}.{}.{}",
                self.due_at_ms, self.schedule_revision, self.occurrence_ordinal
            ),
        )
    }

    fn decode(raw: &str) -> Result<Self, ScheduleToolError> {
        let invalid = || ScheduleToolError::invalid_arguments("invalid cursor");
        let body = decode_cursor(OCCURRENCE_CURSOR_PREFIX, raw).ok_or_else(invalid)?;
        let mut parts = body.split('.');
        let (Some(due), Some(revision), Some(ordinal), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(invalid());
        };
        let due_at_ms: i64 = due.parse().map_err(|_| invalid())?;
        // A cursor names a row that exists, so its instant is one chrono can
        // represent; anything else would silently drop the page's lower bound.
        if DateTime::<Utc>::from_timestamp_millis(due_at_ms).is_none() {
            return Err(invalid());
        }
        Ok(Self {
            due_at_ms,
            schedule_revision: revision.parse().map_err(|_| invalid())?,
            occurrence_ordinal: ordinal.parse().map_err(|_| invalid())?,
        })
    }
}

fn render_occurrence(
    occurrence: &Occurrence,
    view: OccurrencesView,
) -> Result<Value, ScheduleToolError> {
    match view {
        OccurrencesView::Full => encode(
            "meerkat_schedule_occurrences",
            OccurrenceDetail::of(occurrence),
        ),
        OccurrencesView::Summary => occurrence_summary(occurrence),
    }
}

/// A compact occurrence: identity, timing, delivery state and the target's
/// kind and ids, without the trigger, the target's action payload or
/// machine state. Every field is bounded: the failure detail and the runtime
/// outcome's detail or callback payload are cut to heads.
fn occurrence_summary(occurrence: &Occurrence) -> Result<Value, ScheduleToolError> {
    let target = summary_target(&encode(
        "meerkat_schedule_occurrences",
        &occurrence.target_snapshot,
    )?);
    let (due_at_local, timezone) =
        local_due_at(&occurrence.trigger_snapshot, occurrence.due_at_utc).unzip();
    let last_receipt = occurrence.last_receipt.as_ref().map(receipt_summary);
    let runtime_outcome = occurrence
        .runtime_outcome
        .as_ref()
        .map(runtime_outcome_summary)
        .transpose()?;
    let mut row = json!({
        "occurrence_id": occurrence.occurrence_id,
        "schedule_id": occurrence.schedule_id,
        "schedule_revision": occurrence.schedule_revision,
        "occurrence_ordinal": occurrence.occurrence_ordinal,
        "phase": occurrence.phase,
        "due_at_utc": occurrence.due_at_utc,
        "due_at_local": due_at_local,
        "timezone": timezone,
        "attempt_count": occurrence.attempt_count,
        "created_at_utc": occurrence.created_at_utc,
        "claimed_at_utc": occurrence.claimed_at_utc,
        "dispatched_at_utc": occurrence.dispatched_at_utc,
        "completed_at_utc": occurrence.completed_at_utc,
        "superseded_by_revision": occurrence.superseded_by_revision,
        "superseded_by_occurrence": occurrence.superseded_by_occurrence(),
        "missed_due_times": occurrence.missed_due_times(),
        "last_receipt": last_receipt,
        "runtime_outcome": runtime_outcome,
        "failure_class": occurrence.failure_class,
        "target": target,
    });
    if let Some(detail) = occurrence.failure_detail.as_deref() {
        row["failure_detail_head"] = json!(bounded_head(detail, DETAIL_HEAD_CHARS));
    }
    if occurrence.condition_not_met() {
        row["condition_not_met"] = json!(true);
    }
    encode("meerkat_schedule_occurrences", row)
}

/// A runtime outcome's kind, with a bounded head of its detail (or of its
/// callback payload) for the kinds that carry one.
fn runtime_outcome_summary(outcome: &RuntimeDeliveryOutcome) -> Result<Value, ScheduleToolError> {
    let encoded = encode("meerkat_schedule_occurrences", outcome)?;
    let mut summary = Map::new();
    if let Some(kind) = encoded.get("kind") {
        summary.insert("kind".to_string(), kind.clone());
    }
    match outcome {
        RuntimeDeliveryOutcome::AdmissionAccepted
        | RuntimeDeliveryOutcome::AdmissionDeduplicated => {}
        RuntimeDeliveryOutcome::AdmissionRejected { .. }
        | RuntimeDeliveryOutcome::CompletionAbandoned { .. }
        | RuntimeDeliveryOutcome::CompletionCallbackPending { .. }
        | RuntimeDeliveryOutcome::CompletionRuntimeTerminated { .. } => {
            summary.insert(
                "detail_head".to_string(),
                json!(bounded_head(&outcome.detail(), DETAIL_HEAD_CHARS)),
            );
        }
    }
    Ok(Value::Object(summary))
}

/// A delivery receipt without its detail, correlation id or runtime outcome
/// payload: which attempt reached which stage, when, and in which session.
fn receipt_summary(receipt: &DeliveryReceipt) -> Value {
    json!({
        "receipt_id": receipt.receipt_id,
        "occurrence_id": receipt.occurrence_id,
        "attempt": receipt.attempt,
        "stage": receipt.stage,
        "recorded_at_utc": receipt.recorded_at_utc,
        "materialized_session_id": receipt.materialized_session_id,
    })
}

/// The identifying fields of a serialized target (`SUMMARY_TARGET_KEYS`),
/// without its action, prompt or other payload, each cut to its first
/// `SUMMARY_ID_CHARS` characters: the domain does not bound an id's length.
fn summary_target(target: &Value) -> Map<String, Value> {
    target
        .as_object()
        .map(|object| {
            object
                .iter()
                .filter(|(key, _)| SUMMARY_TARGET_KEYS.contains(&key.as_str()))
                .filter_map(|(key, value)| {
                    value.as_str().map(|id| {
                        (
                            key.clone(),
                            Value::String(bounded_head(id, SUMMARY_ID_CHARS)),
                        )
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The trigger a schedule summary carries: whole up to
/// `SUMMARY_TRIGGER_BYTES` serialized bytes, else its `type` and its
/// `timezone` (cut to `SUMMARY_ID_CHARS` characters) with `trigger_chars`,
/// the length of its serialized form (a calendar's value lists are not
/// bounded). `meerkat_schedule_get` returns it whole.
fn summary_trigger(trigger: Value) -> Value {
    let serialized = trigger.to_string();
    if serialized.len() <= SUMMARY_TRIGGER_BYTES {
        return trigger;
    }
    let mut named = Map::new();
    if let Some(kind) = trigger.get("type") {
        named.insert("type".to_string(), kind.clone());
    }
    // A timezone is validated only when occurrences are planned, so a
    // stored one is cut like an id: one line, never the whole string.
    if let Some(timezone) = trigger.get("timezone").and_then(Value::as_str) {
        named.insert(
            "timezone".to_string(),
            Value::String(bounded_head(timezone, SUMMARY_ID_CHARS)),
        );
    }
    named.insert(
        "trigger_chars".to_string(),
        json!(serialized.chars().count()),
    );
    Value::Object(named)
}

/// The wall-clock time a calendar trigger meant for `due_at_utc`, in the
/// trigger's own timezone, with that timezone's name. Other triggers are
/// defined in UTC and have no local time.
fn local_due_at(trigger: &TriggerSpec, due_at_utc: DateTime<Utc>) -> Option<(String, String)> {
    let TriggerSpec::Calendar(calendar) = trigger else {
        return None;
    };
    let timezone = calendar.timezone.parse::<chrono_tz::Tz>().ok()?;
    Some((
        due_at_utc.with_timezone(&timezone).to_rfc3339(),
        calendar.timezone.clone(),
    ))
}

fn map_schedule_error(error: ScheduleDomainError) -> ScheduleToolError {
    match error {
        ScheduleDomainError::Store(ScheduleStoreError::ScheduleNotFound { .. }) => {
            ScheduleToolError {
                code: NOT_FOUND,
                message: "schedule not found".into(),
                data: None,
            }
        }
        // No schedule capability here: the backend lacks it, or the schedule
        // host that judged identity targets has stopped.
        ScheduleDomainError::Store(ScheduleStoreError::UnsupportedBackend { .. })
        | ScheduleDomainError::DriverStopped => ScheduleToolError {
            code: CAPABILITY_UNAVAILABLE,
            message: error.to_string(),
            data: None,
        },
        ScheduleDomainError::InvalidSchedule(_)
        | ScheduleDomainError::InvalidTrigger(_)
        | ScheduleDomainError::InvalidCron(_) => ScheduleToolError {
            code: INVALID_ARGUMENTS,
            message: error.to_string(),
            data: None,
        },
        other => ScheduleToolError {
            code: INTERNAL_ERROR,
            message: other.to_string(),
            data: None,
        },
    }
}

fn map_schedule_tool_dispatch_error(name: &str, failure: ScheduleToolFailure) -> ToolError {
    if let Some(unavailable) = failure.unavailable_tool_error(name) {
        return unavailable;
    }
    let error = failure.into_wire_error();
    if error.code == INVALID_ARGUMENTS {
        return ToolError::invalid_arguments(name, error.message);
    }
    ToolError::ExecutionFailed {
        message: format!("{name}: {}", error.message),
    }
}

fn tool_descriptor(name: &'static str, description: &'static str, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
    })
}

fn current_session_tool_def(tool: &ToolDef) -> ToolDef {
    let mut rewritten = tool.clone();
    if rewritten.name == "meerkat_schedule_create" || rewritten.name == "meerkat_schedule_update" {
        rewritten.description.push_str(
            "\n\nAgent-facing shortcut: session targets may also use type=\"current_session\". \
             The tool host resolves it to a durable target before persistence. Hosts with stable \
             agent identities may persist identity targets instead of raw session ids.",
        );
        add_current_session_to_schema(&mut rewritten.input_schema);
    }
    rewritten
}

fn add_current_session_to_schema(schema: &mut Value) {
    let Some(target_schema) = schema
        .get_mut("properties")
        .and_then(Value::as_object_mut)
        .and_then(|properties| properties.get_mut("target"))
    else {
        return;
    };
    let Some(one_of) = target_schema.get_mut("oneOf").and_then(Value::as_array_mut) else {
        return;
    };
    let Some(session_schema) = one_of.first_mut().and_then(Value::as_object_mut) else {
        return;
    };
    let Some(type_values) = session_schema
        .get_mut("properties")
        .and_then(Value::as_object_mut)
        .and_then(|properties| properties.get_mut("type"))
        .and_then(Value::as_object_mut)
        .and_then(|type_schema| type_schema.get_mut("enum"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    if !type_values
        .iter()
        .any(|value| value.as_str() == Some("current_session"))
    {
        type_values.push(Value::String("current_session".into()));
    }
}

fn rewrite_current_session_target(
    mut args: Value,
    current_session_id: &SessionId,
    resolver: &dyn CurrentSessionScheduleTargetResolver,
) -> Result<Value, String> {
    let Some(target) = args
        .as_object_mut()
        .and_then(|object| object.get_mut("target"))
        .and_then(Value::as_object_mut)
    else {
        return Ok(args);
    };

    rewrite_current_session_target_object(target, current_session_id, resolver)?;
    Ok(args)
}

/// Tool-host-only target kinds. The `current_session` pseudo-variant is a
/// shortcut the host injects into the tool schema; it is not part of the
/// persisted `TargetBinding`/`SessionTargetBinding` domain. Deserializing the
/// raw target into this closed type replaces the
/// `target["target_kind"] == "session" && target["type"] == "current_session"`
/// string oracle with a typed parse-at-boundary classification.
#[derive(Deserialize)]
#[serde(tag = "target_kind", rename_all = "snake_case")]
enum HostTargetProbe {
    Session(HostSessionTargetProbe),
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum HostSessionTargetProbe {
    CurrentSession,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct HostCurrentSessionTarget {
    action: ScheduledSessionAction,
}

impl HostTargetProbe {
    fn is_current_session(&self) -> bool {
        matches!(self, Self::Session(HostSessionTargetProbe::CurrentSession))
    }
}

fn rewrite_current_session_target_object(
    target: &mut Map<String, Value>,
    session_id: &SessionId,
    resolver: &dyn CurrentSessionScheduleTargetResolver,
) -> Result<(), String> {
    let is_current_session =
        serde_json::from_value::<HostTargetProbe>(Value::Object(target.clone()))
            .map(|probe| probe.is_current_session())
            .unwrap_or(false);

    if !is_current_session {
        return Ok(());
    }

    let current = serde_json::from_value::<HostCurrentSessionTarget>(Value::Object(target.clone()))
        .map_err(|error| format!("invalid current_session target: {error}"))?;
    let resolved = resolver.resolve_current_session_target(session_id, current.action);
    let resolved_value = serde_json::to_value(resolved)
        .map_err(|error| format!("failed to encode resolved current_session target: {error}"))?;
    let resolved_object = resolved_value
        .as_object()
        .ok_or_else(|| "resolved current_session target was not an object".to_string())?;
    *target = resolved_object.clone();
    Ok(())
}

fn list_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "limit": {
                "type": "integer",
                "minimum": 1,
                "description": "Return at most this many schedules in creation order: default 50, at most 200 (a larger limit returns 200). Every reply carries page.returned (rows in this page), page.has_more and page.next_cursor.",
            },
            "cursor": {
                "type": "string",
                "description": "page.next_cursor from the previous reply, to continue after its last schedule. Opaque: pass it back unchanged, with the same filters.",
            },
            "phase": {
                "type": "string",
                "enum": ["active", "paused"],
                "description": "Only schedules in this phase.",
            },
            "target_id": {
                "type": "string",
                "description": "Only schedules whose target names this id: its session, bound session, identity, mob, member, source member, flow or host runnable id, matched exactly after surrounding whitespace is trimmed. A schedule a mob member made for its own session (current_session) targets the member's identity, mob_member: followed by a JSON key: pass that whole identity, as the schedule's target.identity shows it; the member id alone does not match it.",
            },
        },
        "additionalProperties": false,
    })
}

fn occurrences_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "schedule_id": {
                "type": "string",
                "description": "The schedule_id whose occurrences should be listed.",
            },
            "occurrence_id": {
                "type": "string",
                "description": "Read only this occurrence, with all of its delivery receipts. Not found when it belongs to a different schedule. Cannot be combined with the filters or paging.",
            },
            "due_after_utc": date_time_schema(
                "Only occurrences due at or after this instant (RFC 3339, any offset; e.g. 2026-03-29T00:00:00+01:00).",
            ),
            "due_before_utc": date_time_schema(
                "Only occurrences due at or before this instant (RFC 3339, any offset). Inclusive: to cover one local day, pass the day's last instant, e.g. 2026-03-29T23:59:59.999+02:00.",
            ),
            "phase": {
                "type": "string",
                "enum": [
                    "pending", "claimed", "dispatching", "awaiting_completion", "completed",
                    "skipped", "misfired", "superseded", "delivery_failed"
                ],
                "description": "Only occurrences in this phase.",
            },
            "limit": {
                "type": "integer",
                "minimum": 1,
                "description": "Return at most this many occurrences in due order: default 50, at most 200 (a larger limit returns 200). Every list reply is paged and carries page.returned (rows in this page), page.has_more and page.next_cursor.",
            },
            "cursor": {
                "type": "string",
                "description": "page.next_cursor from the previous reply, to continue after its last row. Opaque: pass it back unchanged, with the same filters.",
            },
            "view": {
                "type": "string",
                "enum": ["summary", "full"],
                "description": "summary (the default for a page) returns ids, phase, due time in UTC and in the trigger's timezone, attempts, the last receipt, the runtime outcome's kind and which target it names, with the first 160 characters of a runtime outcome or failure detail, and without the trigger or the target action or prompt; full (the default for an occurrence_id read) returns whole occurrence objects, each with its trigger and target once. In a summary occurrence_id read the receipts are summarized too (no detail, correlation id or runtime outcome).",
            },
        },
        "required": ["schedule_id"],
        "additionalProperties": false,
    })
}

fn schedule_id_schema(description: &'static str) -> Value {
    json!({
        "type": "object",
        "properties": {
            "schedule_id": {
                "type": "string",
                "description": description,
            }
        },
        "required": ["schedule_id"],
        "additionalProperties": false,
    })
}

/// The one shape of the expiry member, on create and on update.
fn expiry_schema() -> Value {
    json!({
        "type": ["string", "null"],
        "format": "date-time",
        "description": "Optional expiry, an RFC 3339 UTC time. No due time after it fires, and once it has passed and nothing due before it is left to plan the schedule reads ended with the reason \"expired\". On create, leave it out for a schedule that does not expire. On update, a time sets or moves the expiry and null removes it (either is a new revision: pending occurrences are superseded and planned again inside the new bound); left out, the schedule keeps the expiry it has."
    })
}

/// The one shape of the overdue member, on create and on update.
fn overdue_schema() -> Value {
    json!({
        "type": "string",
        "enum": ["each", "latest_only"],
        "description": "Optional, beside a catch_up_within misfire_policy only. Which overdue occurrences are delivered when several are due at once inside the catch-up window, as after downtime: \"each\" (default) delivers every one; \"latest_only\" delivers only the newest, each older pending one then ends superseded and names the occurrence that replaced it, and the delivered one says how many due times it stands for. Refused beside the skip policy. On update: leave it out to keep the choice."
    })
}

/// The one shape of the wake reads member, on create and on update.
fn read_at_wake_schema() -> Value {
    json!({
        "type": ["array", "null"],
        "maxItems": crate::SCHEDULE_READ_AT_WAKE_MAX_REFERENCES,
        "items": {
            "oneOf": [
                {
                    "type": "object",
                    "properties": {
                        "kind": { "const": "work_item" },
                        "id": { "type": "string", "description": "The work item's id." }
                    },
                    "required": ["kind", "id"],
                    "additionalProperties": false
                },
                {
                    "type": "object",
                    "properties": {
                        "kind": { "const": "file" },
                        "path": { "type": "string", "description": "The file's path, as the woken agent will open it." }
                    },
                    "required": ["kind", "path"],
                    "additionalProperties": false
                }
            ]
        },
        "description": "Optional. What each wake of this schedule reads for the turn it wakes; the prompt is not changed. A work_item entry is read when the wake is delivered, as the woken target itself would read it, and the turn's context holds the item as it is then with an outcome (current, missing, refused, unavailable). A file entry names a file and does not carry it: the path reaches the turn as written and the woken agent opens it with its own tools. On update: an array replaces the list, null or an empty array removes it, left out keeps it; changing it is no new revision."
    })
}

/// The one shape of the condition member, on create and on update, where
/// it is offered ([`offering_a_condition`]).
fn condition_schema() -> Value {
    json!({
        "type": ["string", "null"],
        "maxLength": crate::SCHEDULE_CONDITION_NAME_MAX_BYTES,
        "description": "Optional. The name of a condition this host registered. The host checks it before each occurrence fires: an occurrence whose condition is not met ends skipped and never fires. Only a registered name is taken; no condition text is evaluated. On update: a name sets it, null removes it, left out keeps it; changing it is no new revision."
    })
}

/// A create or an update schema with the `condition` member, as a
/// dispatcher offers it where a host answers for conditions.
fn offering_a_condition(mut schema: Value) -> Value {
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        properties.insert("condition".to_string(), condition_schema());
    }
    schema
}

/// The one shape of the successor member, on create and on update.
fn successor_schema() -> Value {
    json!({
        "type": ["string", "null"],
        "description": "Optional. The schedule_id of the schedule that takes this one's place once this one has expired: the expired schedule's `ended` then names it. It must be another schedule of this store that is not deleted. Naming it starts, resumes and changes nothing on that schedule. On update: an id sets it, null removes it, left out keeps it; changing it is no new revision."
    })
}

/// What a tool that writes a schedule answers: the option's schema.
fn answer_schema() -> Value {
    json!({
        "type": "string",
        "enum": ["receipt", "full"],
        "description": "What the call answers. `receipt`: schedule_id, the phase and revision after the write, what changed, and next_occurrence_ordinal; a create, and an update that sets the target, also answer target, the kind and ids of the target as it is stored, without its action. `full`: the whole schedule, as meerkat_schedule_get reads it. A call that names none gets `receipt` from an agent's tool call and `full` from a host's direct call (schedule/call, POST /schedule/call, the MCP server).",
    })
}

/// [`schedule_id_schema`] for a tool that writes the schedule: it also
/// takes the `answer` option.
fn schedule_mutation_id_schema(description: &'static str) -> Value {
    json!({
        "type": "object",
        "properties": {
            "schedule_id": {
                "type": "string",
                "description": description,
            },
            "answer": answer_schema(),
        },
        "required": ["schedule_id"],
        "additionalProperties": false,
    })
}

fn create_schedule_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "description": { "type": "string" },
            "trigger": trigger_spec_schema(),
            "target": target_binding_schema(),
            "misfire_policy": misfire_policy_schema(),
            "overlap_policy": overlap_policy_schema(),
            "missing_target_policy": missing_target_policy_schema(),
            "labels": {
                "type": "object",
                "additionalProperties": { "type": "string" }
            },
            "planning_horizon_days": {
                "type": "integer",
                "minimum": 1
            },
            "planning_horizon_occurrences": {
                "type": "integer",
                "minimum": 1
            },
            "expires_at_utc": expiry_schema(),
            "overdue": overdue_schema(),
            "read_at_wake": read_at_wake_schema(),
            "successor": successor_schema(),
            "answer": answer_schema()
        },
        "required": ["trigger", "target", "misfire_policy", "overlap_policy", "missing_target_policy"],
        "additionalProperties": false,
    })
}

/// Update schema. Every replaceable field carries exactly the shape
/// `meerkat_schedule_create` advertises for it, built from the same schema
/// functions, so this tool stays self-contained. Tool visibility is decided
/// per tool name (`ToolScope` filters, `--allow-tool`/`--block-tool`, per-turn
/// allow/deny lists, member tool policies, deferred catalog loads), so the
/// update tool can be visible while the create tool is not; a pointer to the
/// create schema would then leave the model guessing the trigger and target
/// field names.
fn update_schedule_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "schedule_id": {
                "type": "string",
                "description": "The persisted schedule_id to update."
            },
            "name": { "type": "string" },
            "description": { "type": "string" },
            "trigger": trigger_spec_schema(),
            "target": target_binding_schema(),
            "misfire_policy": misfire_policy_schema(),
            "overlap_policy": overlap_policy_schema(),
            "missing_target_policy": missing_target_policy_schema(),
            "labels": {
                "type": "object",
                "additionalProperties": { "type": "string" }
            },
            "planning_horizon_days": {
                "type": "integer",
                "minimum": 1
            },
            "planning_horizon_occurrences": {
                "type": "integer",
                "minimum": 1
            },
            "expires_at_utc": expiry_schema(),
            "overdue": overdue_schema(),
            "read_at_wake": read_at_wake_schema(),
            "successor": successor_schema(),
            "answer": answer_schema()
        },
        "required": ["schedule_id"],
        "additionalProperties": false,
    })
}

fn date_time_schema(description: &'static str) -> Value {
    json!({
        "type": "string",
        "format": "date-time",
        "description": description,
    })
}

fn trigger_spec_schema() -> Value {
    json!({
        "description": "When the schedule fires. Uses internally tagged JSON with a \"type\" field. Three types: \"once\" fires at a single UTC timestamp. \"interval\" fires repeatedly every N seconds from a start time (optional end_at_utc). \"calendar\" fires on cron-style fields in a named IANA timezone. Examples: {\"type\":\"once\",\"due_at_utc\":\"2026-04-10T14:00:00Z\"} | {\"type\":\"interval\",\"start_at_utc\":\"2026-04-10T14:00:00Z\",\"every_seconds\":60} | {\"type\":\"calendar\",\"timezone\":\"UTC\",\"minute\":{\"kind\":\"values\",\"values\":[0]},\"hour\":{\"kind\":\"values\",\"values\":[9,17]}}.",
        "oneOf": [
            {
                "type": "object",
                "properties": {
                    "type": { "const": "once" },
                    "due_at_utc": date_time_schema("Deliver once at this UTC timestamp.")
                },
                "required": ["type", "due_at_utc"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": {
                    "type": { "const": "interval" },
                    "start_at_utc": date_time_schema("First due time in UTC."),
                    "every_seconds": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Repeat cadence in seconds."
                    },
                    "end_at_utc": date_time_schema("Optional final due time in UTC.")
                },
                "required": ["type", "start_at_utc", "every_seconds"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": {
                    "type": { "const": "calendar" },
                    "timezone": {
                        "type": "string",
                        "description": "IANA timezone such as Europe/Stockholm or UTC."
                    },
                    "minute": calendar_field_schema("Minute values."),
                    "hour": calendar_field_schema("Hour values, 0-23."),
                    "day_of_month": calendar_field_schema("Day-of-month values, 1-31."),
                    "month": calendar_field_schema("Month values, 1-12."),
                    "day_of_week": calendar_field_schema("Weekday values using the scheduler's cron-style domain: 0-6 and weekday names such as MON or FRI."),
                    "year": calendar_field_schema("Optional year filter.")
                },
                "required": ["type", "timezone"],
                "additionalProperties": false
            }
        ]
    })
}

fn calendar_field_schema(description: &'static str) -> Value {
    json!({
        "description": description,
        "oneOf": [
            {
                "type": "object",
                "properties": { "kind": { "const": "any" } },
                "required": ["kind"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": {
                    "kind": { "const": "values" },
                    "values": {
                        "type": "array",
                        "items": { "type": "integer", "minimum": 0 }
                    }
                },
                "required": ["kind", "values"],
                "additionalProperties": false
            }
        ]
    })
}

fn target_binding_schema() -> Value {
    json!({
        "description": "Where the schedule delivers. Uses target_kind to select session, identity, mob, or host_runnable. Host-runnable targets invoke an already registered host runnable by its published name, with optional opaque JSON params. The host owns runnable availability and execution; this target does not create a runnable or grant permission. Session targets: exact_session (deliver to a known session_id; fails if session is gone), resumable_session (deliver to a session_id that may be idle; runtime resumes it -- best for stable long-lived sessions), materialize_on_demand_session (create a new session on first fire using a \"create\" spec, then reuse it -- use when no session exists yet). Identity targets: resumable_identity (deliver to the current materialized session for a stable agent identity; host resolves at fire time). The identity string must be a form a schedule host on this surface can resolve, such as the mob-member form minted by the host; free-form strings are refused at create. Mob-member identity targets accept only prompt actions without session-only overrides (no system_prompt, skill_refs, or additional_instructions). Mob targets: member, flow, spawn_helper, fork_helper (deliver to a mob member or flow). Examples: schedule for yourself {\"target_kind\":\"session\",\"type\":\"current_session\",\"action\":{\"type\":\"prompt\",\"prompt\":\"Check in\"}} | mob member {\"target_kind\":\"identity\",\"type\":\"resumable_identity\",\"identity\":\"mob_member:{\\\"schema\\\":\\\"meerkat.schedule.mob_member_identity.v2\\\",\\\"mob_id\\\":\\\"ops\\\",\\\"member\\\":\\\"watcher\\\"}\",\"action\":{\"type\":\"prompt\",\"prompt\":\"Check in\"}} | {\"target_kind\":\"session\",\"type\":\"materialize_on_demand_session\",\"action\":{\"type\":\"prompt\",\"prompt\":\"Run report\"},\"create\":{\"model\":\"claude-sonnet-4-6\"}}.",
        "oneOf": [
            {
                "type": "object",
                "properties": {
                    "target_kind": { "const": "session" },
                    "type": {
                        "enum": ["exact_session", "resumable_session", "materialize_on_demand_session"]
                    },
                    "session_id": {
                        "type": "string",
                        "description": "Required for exact_session and resumable_session."
                    },
                    "action": scheduled_session_action_schema(),
                    "create": session_materialization_spec_schema(),
                    "bound_session_id": {
                        "type": "string",
                        "description": "Only used by persisted materialize_on_demand_session schedules after the first materialization."
                    }
                },
                "required": ["target_kind", "type", "action"],
                "allOf": [
                    {
                        "if": { "properties": { "type": { "const": "materialize_on_demand_session" } } },
                        "then": { "required": ["create"] }
                    },
                    {
                        "if": {
                            "properties": {
                                "type": { "enum": ["exact_session", "resumable_session"] }
                            }
                        },
                        "then": { "required": ["session_id"] }
                    }
                ],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": {
                    "target_kind": { "const": "identity" },
                    "type": { "const": "resumable_identity" },
                    "identity": {
                        "type": "string",
                        "description": "Stable agent identity resolved by the schedule host at occurrence delivery time. Must be a host-recognized form (for example mob_member:{...} as minted by the host); arbitrary strings are refused at create because no host could ever deliver them."
                    },
                    "action": scheduled_session_action_schema()
                },
                "required": ["target_kind", "type", "identity", "action"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": {
                    "target_kind": { "const": "mob" },
                    "type": { "enum": ["member", "flow", "spawn_helper", "fork_helper"] },
                    "mob_id": { "type": "string" },
                    "member_id": { "type": "string" },
                    "source_member_id": { "type": "string" },
                    "flow_id": { "type": "string" },
                    "params": {
                        "description": "Raw JSON value for mob flow parameters."
                    },
                    "prompt": { "type": "string" },
                    "action": scheduled_mob_action_schema(),
                    "fork_context": fork_context_schema(),
                    "options": helper_options_schema()
                },
                "required": ["target_kind", "type", "mob_id"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": {
                    "target_kind": { "const": "host_runnable" },
                    "runnable": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Published name of a host-registered runnable; empty or whitespace-only names are invalid."
                    },
                    "params": {
                        "description": "Optional opaque JSON payload passed to the runnable. Omit when no payload is needed."
                    }
                },
                "required": ["target_kind", "runnable"],
                "additionalProperties": false
            }
        ]
    })
}

fn scheduled_session_action_schema() -> Value {
    json!({
        "oneOf": [
            {
                "type": "object",
                "properties": {
                    "type": { "const": "prompt" },
                    "prompt": content_input_schema(),
                    "system_prompt": {
                        "type": "string",
                        "description": "Appended as an ordinary System message at this scheduled turn boundary."
                    },
                    "render_metadata": { "type": "object" },
                    "skill_refs": {
                        "type": "array",
                        "items": { "type": "object" },
                        "description": "Structured skill references."
                    },
                    "additional_instructions": {
                        "type": "array",
                        "items": { "type": "string" }
                    }
                },
                "required": ["type", "prompt"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": {
                    "type": { "const": "event" },
                    "event_type": { "type": "string" },
                    "payload": {},
                    "render_metadata": { "type": "object" }
                },
                "required": ["type", "event_type", "payload"],
                "additionalProperties": false
            }
        ]
    })
}

fn skill_key_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "source_uuid": { "type": "string" },
            "skill_name": { "type": "string" }
        },
        "required": ["source_uuid", "skill_name"],
        "additionalProperties": false
    })
}

fn session_materialization_spec_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "model": { "type": "string" },
            "system_prompt": { "type": "string" },
            "max_tokens": { "type": "integer", "minimum": 1 },
            "provider": { "enum": ["anthropic", "openai", "gemini", "other"] },
            "output_schema": { "type": "object" },
            "structured_output_retries": { "type": "integer", "minimum": 0 },
            "provider_params": { "type": "object" },
            "comms_name": { "type": "string" },
            "peer_meta": { "type": "object" },
            "labels": {
                "type": "object",
                "additionalProperties": { "type": "string" }
            },
            "preload_skills": {
                "type": "array",
                "items": skill_key_schema()
            },
            "additional_instructions": {
                "type": "array",
                "items": { "type": "string" }
            },
            "realm_id": { "type": "string" },
            "instance_id": { "type": "string" },
            "backend": { "type": "string" },
            "config_generation": { "type": "integer", "minimum": 0 },
            "keep_alive": { "type": "boolean" },
            "app_context": { "type": "object" }
        },
        "required": ["model"],
        "additionalProperties": false
    })
}

fn scheduled_mob_action_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "type": { "const": "send" },
            "content": content_input_schema(),
            "render_metadata": { "type": "object" }
        },
        "required": ["type", "content"],
        "additionalProperties": false
    })
}

fn helper_options_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "role_name": { "type": "string" },
            "runtime_mode": { "enum": ["autonomous_host", "turn_driven"] },
            "backend": { "enum": ["session", "external"] },
            "tool_access_policy": { "type": "object" }
        },
        "additionalProperties": false
    })
}

fn fork_context_schema() -> Value {
    json!({
        "oneOf": [
            {
                "type": "object",
                "properties": { "type": { "const": "full_history" } },
                "required": ["type"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": {
                    "type": { "const": "last_messages" },
                    "count": { "type": "integer", "minimum": 1 }
                },
                "required": ["type", "count"],
                "additionalProperties": false
            }
        ]
    })
}

fn content_input_schema() -> Value {
    json!({
        "description": "Either a plain text string or a list of multimodal content blocks.",
        "oneOf": [
            { "type": "string" },
            {
                "type": "array",
                "items": {
                    "oneOf": [
                        {
                            "type": "object",
                            "properties": {
                                "type": { "const": "text" },
                                "text": { "type": "string" }
                            },
                            "required": ["type", "text"],
                            "additionalProperties": false
                        },
                        {
                            "type": "object",
                            "properties": {
                                "type": { "const": "image" },
                                "media_type": { "type": "string" },
                                "source": { "enum": ["inline", "blob"] },
                                "data": { "type": "string" },
                                "blob_id": { "type": "string" }
                            },
                            "required": ["type", "media_type", "source"],
                            "additionalProperties": true
                        },
                        {
                            "type": "object",
                            "properties": {
                                "type": { "const": "video" },
                                "media_type": { "type": "string" },
                                "duration_ms": { "type": "integer", "minimum": 0 },
                                "source": { "const": "inline" },
                                "data": { "type": "string" }
                            },
                            "required": ["type", "media_type", "duration_ms", "source", "data"],
                            "additionalProperties": false
                        }
                    ]
                }
            }
        ]
    })
}

fn misfire_policy_schema() -> Value {
    json!({
        "description": "What happens when the scheduler misses an occurrence's due time (e.g., downtime or lag). {\"type\":\"skip\"} (recommended): discard overdue occurrences after a ~30s grace window. {\"type\":\"catch_up_within\",\"window_seconds\":N}: deliver the occurrence if it is overdue by less than N seconds, otherwise misfire. Use skip unless you specifically need late delivery.",
        "oneOf": [
            {
                "type": "object",
                "properties": { "type": { "const": "skip" } },
                "required": ["type"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": {
                    "type": { "const": "catch_up_within" },
                    "window_seconds": { "type": "integer", "minimum": 1 }
                },
                "required": ["type", "window_seconds"],
                "additionalProperties": false
            }
        ]
    })
}

fn overlap_policy_schema() -> Value {
    json!({
        "type": "string",
        "enum": ["allow_concurrent", "skip_if_running"],
        "description": "What happens when a new occurrence fires while a previous one is still running. \"skip_if_running\" (recommended): skip the new occurrence to prevent pile-up. \"allow_concurrent\": deliver both, allowing parallel execution. Use skip_if_running unless the target is designed for concurrent prompts."
    })
}

fn missing_target_policy_schema() -> Value {
    json!({
        "type": "string",
        "enum": ["skip", "mark_misfired"],
        "description": "What happens when the target session or mob does not exist at fire time. \"mark_misfired\" (recommended): record the occurrence as misfired so failures are visible. \"skip\": silently skip the occurrence. Use mark_misfired unless you expect transient target absence and do not want noise."
    })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod kept_definition_rows;

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{
        IdentityTargetBinding, IntervalTriggerSpec, MemoryScheduleStore, MisfirePolicy,
        MissingTargetPolicy, OverlapPolicy, ScheduledSessionAction, SessionTargetBinding,
        TargetBinding, TriggerSpec,
    };
    use chrono::{Duration, Utc};
    use meerkat_core::{AgentToolDispatcher, ToolError};
    use meerkat_core::{ContentInput, SessionId};
    use serde_json::value::RawValue;
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    #[test]
    fn tool_names_match_the_tool_definitions() {
        let defined: Vec<String> = schedule_tools_list()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(defined, schedule_tool_names());
    }

    struct IdentityCurrentSessionResolver;

    struct HybridScheduleDispatcher {
        catalog: Arc<[meerkat_core::ToolCatalogEntry]>,
    }

    struct LiveScheduleDispatcher {
        callable: AtomicBool,
        saw_context_image: AtomicBool,
        rewritten_target_type: Mutex<Option<String>>,
        tool: Arc<ToolDef>,
    }

    impl HybridScheduleDispatcher {
        fn new() -> Self {
            let detached = meerkat_core::DetachedToolExecutionPolicy::new(
                meerkat_core::RunnerIdentity::new("test.schedule", "v1")
                    .expect("runner declaration"),
                meerkat_core::RestartClass::NonResumable,
                meerkat_core::IdempotencyScope::ToolCall,
                std::time::Duration::from_secs(10),
            )
            .expect("detached policy");
            let contract = meerkat_core::ToolExecutionContract::new(
                BTreeSet::from([
                    meerkat_core::ToolExecutionMode::Fast,
                    meerkat_core::ToolExecutionMode::Detached,
                ]),
                meerkat_core::ToolExecutionMode::Fast,
                None,
                Some(detached),
            )
            .expect("hybrid execution contract");
            let tool = Arc::new(ToolDef {
                audience: Default::default(),
                name: "meerkat_schedule_create".into(),
                description: "Create a schedule.".to_string(),
                input_schema: create_schedule_schema(),
                provenance: Some(ToolProvenance {
                    kind: ToolSourceKind::Schedule,
                    source_id: "schedule".into(),
                    artifact: None,
                }),
            });
            Self {
                catalog: vec![
                    meerkat_core::ToolCatalogEntry::session_inline(tool, true)
                        .with_execution_contract(contract),
                ]
                .into(),
            }
        }
    }

    impl LiveScheduleDispatcher {
        fn new() -> Self {
            Self {
                callable: AtomicBool::new(true),
                saw_context_image: AtomicBool::new(false),
                rewritten_target_type: Mutex::new(None),
                tool: Arc::new(ToolDef {
                    audience: Default::default(),
                    name: "meerkat_schedule_create".into(),
                    description: "Create a schedule.".to_string(),
                    input_schema: create_schedule_schema(),
                    provenance: Some(ToolProvenance {
                        kind: ToolSourceKind::Schedule,
                        source_id: "schedule".into(),
                        artifact: None,
                    }),
                }),
            }
        }

        fn entry(&self) -> meerkat_core::ToolCatalogEntry {
            meerkat_core::ToolCatalogEntry::session_inline_with_callability(
                Arc::clone(&self.tool),
                if self.callable.load(Ordering::SeqCst) {
                    meerkat_core::ToolCallability::callable()
                } else {
                    meerkat_core::ToolCallability::unavailable(
                        meerkat_core::ToolUnavailableReason::TemporarilyUnavailable,
                    )
                },
            )
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for HybridScheduleDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.catalog
                .iter()
                .map(|entry| Arc::clone(&entry.tool))
                .collect::<Vec<_>>()
                .into()
        }

        fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
            meerkat_core::ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: false,
            }
        }

        fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
            Arc::clone(&self.catalog)
        }

        fn resolve_execution_plan(
            &self,
            call: ToolCallView<'_>,
            _dispatch_context: &meerkat_core::ToolDispatchContext,
            resolution_context: &meerkat_core::ToolExecutionResolutionContext,
        ) -> Result<
            meerkat_core::ResolvedToolExecutionPlan,
            meerkat_core::ToolExecutionResolutionError,
        > {
            let args: Value = serde_json::from_str(call.args.get()).map_err(|error| {
                meerkat_core::ToolExecutionResolutionError::InvalidArguments {
                    tool_name: call.name.to_string(),
                    reason: error.to_string(),
                }
            })?;
            let mode = if args["target"]["type"] == "resumable_session" {
                meerkat_core::ToolExecutionMode::Detached
            } else {
                meerkat_core::ToolExecutionMode::Fast
            };
            self.catalog[0]
                .execution
                .resolve(mode, resolution_context.deadlines().clone())
                .map_err(Into::into)
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            Err(ToolError::not_found(call.name))
        }

        async fn dispatch_resolved_with_context(
            &self,
            call: ToolCallView<'_>,
            _context: &meerkat_core::ToolDispatchContext,
            plan: &meerkat_core::ResolvedToolExecutionPlan,
        ) -> Result<ToolDispatchOutcome, ToolError> {
            let args: Value = serde_json::from_str(call.args.get())
                .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?;
            if plan.mode() != meerkat_core::ToolExecutionMode::Detached
                || args["target"]["type"] != "resumable_session"
            {
                return Err(ToolError::execution_failed(
                    "rewritten detached schedule plan was not preserved",
                ));
            }
            Ok(ToolResult::new(call.id.to_string(), "ok".to_string(), false).into())
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for LiveScheduleDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            if self.callable.load(Ordering::SeqCst) {
                vec![Arc::clone(&self.tool)].into()
            } else {
                Arc::from([])
            }
        }

        fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
            meerkat_core::ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: true,
            }
        }

        fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
            vec![self.entry()].into()
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            self.dispatch_with_context(call, &meerkat_core::ToolDispatchContext::default())
                .await
        }

        async fn dispatch_with_context(
            &self,
            call: ToolCallView<'_>,
            context: &meerkat_core::ToolDispatchContext,
        ) -> Result<ToolDispatchOutcome, ToolError> {
            let arguments: Value = serde_json::from_str(call.args.get())
                .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?;
            *self
                .rewritten_target_type
                .lock()
                .expect("rewritten target recorder lock") =
                arguments["target"]["type"].as_str().map(str::to_string);
            self.saw_context_image.store(
                context
                    .current_turn()
                    .and_then(|turn| turn.image_ref(0))
                    .and_then(|image_ref| context.current_turn_image(image_ref))
                    .is_some(),
                Ordering::SeqCst,
            );
            Ok(ToolResult::new(call.id.to_string(), "{}".to_string(), false).into())
        }
    }

    impl CurrentSessionScheduleTargetResolver for IdentityCurrentSessionResolver {
        fn resolve_current_session_target(
            &self,
            _current_session_id: &SessionId,
            action: ScheduledSessionAction,
        ) -> TargetBinding {
            TargetBinding::identity(IdentityTargetBinding::resumable("domain:security", action))
        }
    }

    fn schedule_request() -> CreateScheduleRequest {
        CreateScheduleRequest {
            name: Some("heartbeat".into()),
            description: Some("tool surface schedule".into()),
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc: Utc::now() + Duration::minutes(1),
                every_seconds: 60,
                end_at_utc: None,
            }),
            target: TargetBinding::session(SessionTargetBinding::ExactSession {
                session_id: SessionId::new(),
                action: ScheduledSessionAction::Prompt {
                    prompt: ContentInput::from("tool surface"),
                    system_prompt: None,
                    render_metadata: None,
                    skill_refs: Vec::new(),
                    additional_instructions: Vec::new(),
                },
            }),
            misfire_policy: MisfirePolicy::Skip,
            overlap_policy: OverlapPolicy::SkipIfRunning,
            missing_target_policy: MissingTargetPolicy::MarkMisfired,
            labels: BTreeMap::new(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(2),
        }
    }

    /// [`schedule_request`], aimed at the session `session` itself.
    fn schedule_request_for(session: &SessionId) -> CreateScheduleRequest {
        let mut request = schedule_request();
        request.target = TargetBinding::session(SessionTargetBinding::ExactSession {
            session_id: session.clone(),
            action: ScheduledSessionAction::Prompt {
                prompt: ContentInput::from("tool surface"),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        });
        request
    }

    /// A condition host for the tool rows: it registered one name.
    struct OneCondition;

    #[async_trait]
    impl crate::ScheduleConditionHost for OneCondition {
        fn is_registered(&self, name: &crate::ScheduleConditionName) -> bool {
            name.as_str() == "business-hours"
        }

        async fn check(
            &self,
            _name: &crate::ScheduleConditionName,
            _occurrence: &crate::Occurrence,
        ) -> crate::ScheduleConditionVerdict {
            crate::ScheduleConditionVerdict::Met
        }
    }

    /// The schedule tools take what a schedule's wakes read, its condition
    /// and its successor on a create and on an update, and answer them: a
    /// create that names them reads them back from the write, the read and
    /// the list; an update that sets each to null removes it and is no new
    /// revision; an update that leaves them out keeps them.
    #[tokio::test]
    async fn the_schedule_tools_take_and_answer_the_wake_reads_the_condition_and_the_successor()
    -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let host: Arc<dyn crate::ScheduleConditionHost> = Arc::new(OneCondition);
        service.attach_condition_host(&host);
        let call = |name: &'static str, arguments: Value| {
            let service = service.clone();
            async move {
                handle_schedule_tools_call(&service, name, &arguments)
                    .await
                    .map_err(|error| format!("{name}: {error:?}"))
            }
        };
        let request =
            serde_json::to_value(schedule_request()).map_err(|error| error.to_string())?;
        let successor = call("meerkat_schedule_create", request.clone()).await?;
        let successor_id = successor["schedule_id"].clone();
        for absent in ["read_at_wake", "condition", "successor"] {
            assert!(
                successor.get(absent).is_none(),
                "a schedule that names none of them answers the released keys: {successor}"
            );
        }

        let references = json!([
            { "kind": "work_item", "id": "item-1" },
            { "kind": "file", "path": "notes/plan.md" }
        ]);
        let mut naming_all = request.clone();
        naming_all["read_at_wake"] = references.clone();
        naming_all["condition"] = json!("business-hours");
        naming_all["successor"] = successor_id.clone();
        let created = call("meerkat_schedule_create", naming_all).await?;
        let schedule_id = created["schedule_id"].clone();
        let read = call(
            "meerkat_schedule_get",
            json!({ "schedule_id": schedule_id }),
        )
        .await?;
        for answer in [&created, &read] {
            assert_eq!(answer["read_at_wake"], references, "{answer}");
            assert_eq!(answer["condition"], "business-hours", "{answer}");
            assert_eq!(answer["successor"], successor_id, "{answer}");
        }
        let listed = call("meerkat_schedule_list", json!({})).await?;
        let row = listed["schedules"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["schedule_id"] == schedule_id))
            .cloned()
            .ok_or_else(|| format!("the list holds the schedule: {listed}"))?;
        assert_eq!(row["condition"], "business-hours", "{row}");
        assert_eq!(row["successor"], successor_id, "{row}");

        // An update that leaves the three out keeps them.
        let kept = call(
            "meerkat_schedule_update",
            json!({ "schedule_id": schedule_id, "description": "kept" }),
        )
        .await?;
        assert_eq!(kept["read_at_wake"], references, "{kept}");
        assert_eq!(kept["condition"], "business-hours", "{kept}");
        assert_eq!(kept["successor"], successor_id, "{kept}");

        // Null removes each, and none of it is a redefinition.
        let cleared = call(
            "meerkat_schedule_update",
            json!({
                "schedule_id": schedule_id,
                "read_at_wake": null,
                "condition": null,
                "successor": null
            }),
        )
        .await?;
        for absent in ["read_at_wake", "condition", "successor"] {
            assert!(
                cleared.get(absent).is_none(),
                "{absent} is removed: {cleared}"
            );
        }
        assert_eq!(
            cleared["revision"], created["revision"],
            "none of the three is a redefinition"
        );
        Ok(())
    }

    /// A write that names what no schedule can hold is refused, never
    /// dropped: a reference of an unknown kind, a condition that is no
    /// name or that the host did not register, and a successor that is no
    /// id or names no schedule of the store. The refused write leaves the
    /// schedule as it was.
    #[tokio::test]
    async fn the_schedule_tools_refuse_wake_reads_a_condition_or_a_successor_they_cannot_hold()
    -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let host: Arc<dyn crate::ScheduleConditionHost> = Arc::new(OneCondition);
        service.attach_condition_host(&host);
        let request =
            serde_json::to_value(schedule_request()).map_err(|error| error.to_string())?;
        let created = handle_schedule_tools_call(&service, "meerkat_schedule_create", &request)
            .await
            .map_err(|error| format!("{error:?}"))?;
        let schedule_id = created["schedule_id"].clone();
        let unknown_schedule = crate::ScheduleId::new().to_string();
        let refused = [
            (
                "read_at_wake",
                json!([{ "kind": "memory", "key": "notes" }]),
            ),
            ("read_at_wake", json!("item-1")),
            ("condition", json!(7)),
            ("condition", json!("weekends")),
            ("successor", json!(7)),
            ("successor", json!("not-a-schedule-id")),
            ("successor", json!(unknown_schedule)),
        ];
        for (member, value) in refused {
            let mut on_create = request.clone();
            on_create[member] = value.clone();
            let mut on_update = json!({ "schedule_id": schedule_id });
            on_update[member] = value.clone();
            for (tool, arguments) in [
                ("meerkat_schedule_create", on_create),
                ("meerkat_schedule_update", on_update),
            ] {
                let answer = handle_schedule_tools_call(&service, tool, &arguments).await;
                assert!(
                    answer.is_err(),
                    "{tool} refuses {member} = {value}: {answer:?}"
                );
            }
        }
        let after = handle_schedule_tools_call(
            &service,
            "meerkat_schedule_get",
            &json!({ "schedule_id": schedule_id }),
        )
        .await
        .map_err(|error| format!("{error:?}"))?;
        assert_eq!(
            after, created,
            "a refused write leaves the schedule as it was"
        );
        let listed = handle_schedule_tools_call(&service, "meerkat_schedule_list", &json!({}))
            .await
            .map_err(|error| format!("{error:?}"))?;
        assert_eq!(
            listed["schedules"].as_array().map(Vec::len),
            Some(1),
            "a refused create writes no schedule: {listed}"
        );
        Ok(())
    }

    /// The create and the update schema of `tools`, in that order.
    fn write_schemas(tools: &[Arc<ToolDef>]) -> Vec<Value> {
        ["meerkat_schedule_create", "meerkat_schedule_update"]
            .into_iter()
            .map(|name| {
                tools
                    .iter()
                    .find(|tool| tool.name == name)
                    .expect("the create and the update tool are schedule tools")
                    .input_schema
                    .clone()
            })
            .collect()
    }

    /// The schedule tools offer `condition` only where a host answers for
    /// conditions. With none attached to the service, the create and the
    /// update schema name no `condition`: through the dispatcher, through
    /// the dispatcher a session's tools wrap it in, through the tool
    /// surface and in the static list; a call that names one all the same
    /// is refused by the service. Once a host attaches, the same dispatcher
    /// and surface offer it, read at each tools read; once that host is
    /// gone they offer it no longer. The static list knows no service and
    /// never offers it.
    #[tokio::test]
    async fn the_schedule_tools_offer_a_condition_only_where_a_host_registers_one() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let dispatcher = Arc::new(ScheduleToolDispatcher::new(service.clone()));
        let scoped = CurrentSessionScheduleToolDispatcher::new(
            Arc::clone(&dispatcher) as Arc<dyn AgentToolDispatcher>,
            SessionId::new(),
        );
        let surface = crate::ScheduleToolSurface::new(service.clone());
        let static_list: Vec<Arc<ToolDef>> = schedule_tools_list()
            .into_iter()
            .map(|tool| {
                Arc::new(ToolDef {
                    audience: Default::default(),
                    name: tool["name"].as_str().expect("tool name").into(),
                    description: String::new(),
                    input_schema: tool["inputSchema"].clone(),
                    provenance: None,
                })
            })
            .collect();
        let offered = |through: &str, tools: &[Arc<ToolDef>], wanted: bool| {
            for schema in write_schemas(tools) {
                assert_eq!(
                    schema["properties"].get("condition").is_some(),
                    wanted,
                    "condition offered through {through}: {schema}"
                );
                for member in ["read_at_wake", "successor"] {
                    assert!(
                        schema["properties"][member].is_object(),
                        "{member} stays in the schema through {through}: {schema}"
                    );
                }
            }
        };

        offered("the dispatcher, no host", &dispatcher.tools(), false);
        offered("a session's dispatcher, no host", &scoped.tools(), false);
        offered("the tool surface, no host", &surface.tools(), false);
        offered("the static list", &static_list, false);
        let mut request = serde_json::to_value(schedule_request()).expect("request");
        request["condition"] = json!("business-hours");
        let refused = handle_schedule_tools_call(&service, "meerkat_schedule_create", &request)
            .await
            .expect_err("no host answers for conditions, so none can be named");
        assert!(
            format!("{refused:?}").contains("no host of this surface registers conditions"),
            "{refused:?}"
        );

        let host: Arc<dyn crate::ScheduleConditionHost> = Arc::new(OneCondition);
        service.attach_condition_host(&host);
        offered("the dispatcher, a host", &dispatcher.tools(), true);
        offered("a session's dispatcher, a host", &scoped.tools(), true);
        offered("the tool surface, a host", &surface.tools(), true);
        offered("the static list", &static_list, false);

        drop(host);
        offered("the dispatcher, its host gone", &dispatcher.tools(), false);
        offered(
            "a session's dispatcher, its host gone",
            &scoped.tools(),
            false,
        );
        offered("the tool surface, its host gone", &surface.tools(), false);
    }

    /// The create and the update schema name what a wake reads and the
    /// successor, so a model that sees only one of the two tools reads
    /// their shapes; where a host answers for conditions they name the
    /// condition too.
    #[test]
    fn the_schedule_schemas_name_the_wake_reads_the_condition_and_the_successor() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let host: Arc<dyn crate::ScheduleConditionHost> = Arc::new(OneCondition);
        service.attach_condition_host(&host);
        let dispatcher = ScheduleToolDispatcher::new(service);
        for schema in write_schemas(&dispatcher.tools()) {
            for member in ["read_at_wake", "condition", "successor"] {
                assert!(
                    schema["properties"][member].is_object(),
                    "{member} is in the schema: {schema}"
                );
            }
            let kinds: Vec<&str> = schema["properties"]["read_at_wake"]["items"]["oneOf"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|kind| kind["properties"]["kind"]["const"].as_str())
                .collect();
            assert_eq!(kinds, vec!["work_item", "file"], "{schema}");
        }
    }

    #[tokio::test]
    async fn schedule_tools_create_and_list_round_trip() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let request =
            serde_json::to_value(schedule_request()).map_err(|error| error.to_string())?;
        let created = handle_schedule_tools_call(&service, "meerkat_schedule_create", &request)
            .await
            .map_err(|error| format!("{error:?}"))?;
        let schedule_id = created["schedule_id"]
            .as_str()
            .ok_or_else(|| "create should return schedule_id".to_string())?;

        let listed = handle_schedule_tools_call(&service, "meerkat_schedule_list", &json!({}))
            .await
            .map_err(|error| format!("{error:?}"))?;
        assert_eq!(
            listed["schedules"][0]["schedule_id"].as_str(),
            Some(schedule_id)
        );

        let occurrences = handle_schedule_tools_call(
            &service,
            "meerkat_schedule_occurrences",
            &json!({ "schedule_id": schedule_id }),
        )
        .await
        .map_err(|error| format!("{error:?}"))?;
        assert!(
            occurrences["occurrences"]
                .as_array()
                .map(|rows| !rows.is_empty())
                .unwrap_or(false),
            "planning should persist occurrences"
        );
        Ok(())
    }

    fn tool_call<'a>(
        id: &'a str,
        name: &'a str,
        args: &'a RawValue,
    ) -> meerkat_core::ToolCallView<'a> {
        meerkat_core::ToolCallView { id, name, args }
    }

    #[tokio::test]
    async fn schedule_tool_dispatcher_tools_match_tool_list() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let dispatcher = ScheduleToolDispatcher::new(service);

        let actual: Vec<String> = dispatcher
            .tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        let expected: Vec<String> = schedule_tools_list()
            .into_iter()
            .map(|value| value["name"].as_str().expect("tool name").to_string())
            .collect();

        assert_eq!(actual, expected);
    }

    #[test]
    fn schedule_trigger_schema_matches_internal_tagged_deserializer_shape() {
        let tools = schedule_tools_list();
        let create_schema = &tools
            .iter()
            .find(|tool| tool["name"] == "meerkat_schedule_create")
            .expect("create tool schema must exist")["inputSchema"];
        let trigger_schema = &create_schema["properties"]["trigger"];
        let variants = trigger_schema["oneOf"]
            .as_array()
            .expect("trigger schema variants must be an array");

        assert_eq!(
            trigger_schema["description"].as_str(),
            Some(
                "When the schedule fires. Uses internally tagged JSON with a \"type\" field. Three types: \"once\" fires at a single UTC timestamp. \"interval\" fires repeatedly every N seconds from a start time (optional end_at_utc). \"calendar\" fires on cron-style fields in a named IANA timezone. Examples: {\"type\":\"once\",\"due_at_utc\":\"2026-04-10T14:00:00Z\"} | {\"type\":\"interval\",\"start_at_utc\":\"2026-04-10T14:00:00Z\",\"every_seconds\":60} | {\"type\":\"calendar\",\"timezone\":\"UTC\",\"minute\":{\"kind\":\"values\",\"values\":[0]},\"hour\":{\"kind\":\"values\",\"values\":[9,17]}}."
            )
        );
        assert_eq!(variants[0]["properties"]["type"]["const"], json!("once"));
        assert_eq!(
            variants[1]["properties"]["type"]["const"],
            json!("interval")
        );
        assert_eq!(
            variants[2]["properties"]["type"]["const"],
            json!("calendar")
        );
    }

    #[test]
    fn host_runnable_target_is_advertised_by_create_update_and_session_wrapper() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let native = Arc::new(ScheduleToolDispatcher::new(service));
        let scoped = CurrentSessionScheduleToolDispatcher::new(native.clone(), SessionId::new());
        for tools in [native.tools(), scoped.tools()] {
            for name in ["meerkat_schedule_create", "meerkat_schedule_update"] {
                let tool = tools
                    .iter()
                    .find(|tool| tool.name == name)
                    .expect("schedule tool");
                let variants = tool.input_schema["properties"]["target"]["oneOf"]
                    .as_array()
                    .expect("target variants");
                let host = variants
                    .iter()
                    .find(|variant| {
                        variant["properties"]["target_kind"]["const"] == "host_runnable"
                    })
                    .expect("existing host target must be discoverable without another tool");
                assert_eq!(host["required"], json!(["target_kind", "runnable"]));
                assert_eq!(host["properties"]["runnable"]["type"], "string");
                assert!(host["properties"].get("params").is_some());
                assert!(
                    host["properties"]["params"].get("type").is_none(),
                    "host params must not be narrowed to object values"
                );
                assert_eq!(host["additionalProperties"], false);
                for existing in ["session", "identity", "mob"] {
                    assert!(variants.iter().any(|variant| {
                        variant["properties"]["target_kind"]["const"] == existing
                    }));
                }
            }
        }
    }

    #[tokio::test]
    async fn host_runnable_target_round_trips_through_create_update_dispatch() -> Result<(), String>
    {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let dispatcher = ScheduleToolDispatcher::new(service.clone());
        for params in [
            None,
            Some(json!({"nested": [1, true]})),
            Some(json!(["a", 3])),
            Some(json!(7)),
        ] {
            let mut target =
                json!({"target_kind": "host_runnable", "runnable": "published-report"});
            if let Some(params) = params {
                target["params"] = params;
            }
            let mut request =
                serde_json::to_value(schedule_request()).map_err(|e| e.to_string())?;
            request["target"] = target.clone();
            let raw = RawValue::from_string(asking_for_the_whole(&request).to_string())
                .map_err(|e| e.to_string())?;
            let created = dispatcher
                .dispatch(tool_call(
                    "host-create",
                    "meerkat_schedule_create",
                    raw.as_ref(),
                ))
                .await
                .map_err(|e| format!("{e:?}"))?;
            let created: Value =
                serde_json::from_str(&created.result.text_content()).map_err(|e| e.to_string())?;
            assert_eq!(created["target"], target);
            let schedule_id = created["schedule_id"]
                .as_str()
                .ok_or("missing schedule id")?;
            target["runnable"] = json!("published-updated-report");
            let raw = RawValue::from_string(
                json!({"schedule_id": schedule_id, "target": target, "answer": "full"}).to_string(),
            )
            .map_err(|e| e.to_string())?;
            let updated = dispatcher
                .dispatch(tool_call(
                    "host-update",
                    "meerkat_schedule_update",
                    raw.as_ref(),
                ))
                .await
                .map_err(|e| format!("{e:?}"))?;
            let updated: Value =
                serde_json::from_str(&updated.result.text_content()).map_err(|e| e.to_string())?;
            assert_eq!(updated["target"], target);
            let stored = handle_schedule_tools_call(
                &service,
                "meerkat_schedule_get",
                &json!({"schedule_id": schedule_id}),
            )
            .await
            .map_err(|e| format!("{e:?}"))?;
            assert_eq!(stored["target"], target);
        }
        Ok(())
    }

    #[tokio::test]
    async fn host_runnable_target_still_refuses_missing_or_blank_names() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        for target in [
            json!({"target_kind": "host_runnable"}),
            json!({"target_kind": "host_runnable", "runnable": ""}),
            json!({"target_kind": "host_runnable", "runnable": "   "}),
        ] {
            let mut request = serde_json::to_value(schedule_request()).expect("valid request");
            request["target"] = target;
            assert!(
                handle_schedule_tools_call(&service, "meerkat_schedule_create", &request)
                    .await
                    .is_err()
            );
        }
        let listed = handle_schedule_tools_call(&service, "meerkat_schedule_list", &json!({}))
            .await
            .expect("list");
        assert_eq!(listed["schedules"], json!([]));
    }

    /// A host runnable the host reserved for itself is refused at the
    /// tools' door: a create on it stores nothing, and an update that
    /// retargets a schedule to it leaves the stored target as it was. The
    /// refusal is the tools' invalid-arguments answer and names the
    /// runnable. The list is exactly what the host handed in: the same name
    /// is accepted over a service that reserved nothing, another runnable
    /// still round-trips over the reserving service, and the host's own
    /// write through the service is never refused.
    #[tokio::test]
    async fn a_host_runnable_the_host_reserved_is_refused_at_the_tools_door() {
        const RESERVED: &str = "host.reserved.v1";
        let reserved = json!({"target_kind": "host_runnable", "runnable": RESERVED});
        let other = json!({"target_kind": "host_runnable", "runnable": "published-report"});
        let request_on = |target: &Value| {
            let mut request = serde_json::to_value(schedule_request()).expect("valid request");
            request["target"] = target.clone();
            request
        };

        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        service.reserve_host_runnable(
            crate::HostRunnableName::parse(RESERVED).expect("runnable name"),
        );

        // Create, through the wire form and through an agent's dispatch.
        let refused =
            handle_schedule_tools_call(&service, "meerkat_schedule_create", &request_on(&reserved))
                .await
                .expect_err("a create on a reserved runnable is refused");
        assert_eq!(refused.code, INVALID_ARGUMENTS);
        assert!(
            refused.message.contains(RESERVED),
            "the refusal names the runnable: {}",
            refused.message
        );
        let dispatcher = ScheduleToolDispatcher::new(service.clone());
        let raw = RawValue::from_string(request_on(&reserved).to_string()).expect("raw request");
        let refused = dispatcher
            .dispatch(tool_call(
                "reserved-create",
                "meerkat_schedule_create",
                raw.as_ref(),
            ))
            .await
            .expect_err("an agent's create on a reserved runnable is refused");
        assert!(
            matches!(refused, ToolError::InvalidArguments { .. }),
            "{refused:?}"
        );
        let listed = handle_schedule_tools_call(&service, "meerkat_schedule_list", &json!({}))
            .await
            .expect("list");
        assert_eq!(listed["schedules"], json!([]), "nothing was stored");

        // Another runnable is created as before; retargeting it to the
        // reserved one is refused and changes nothing.
        let created =
            handle_schedule_tools_call(&service, "meerkat_schedule_create", &request_on(&other))
                .await
                .expect("a runnable the host did not reserve");
        let schedule_id = created["schedule_id"].as_str().expect("schedule id");
        let refused = handle_schedule_tools_call(
            &service,
            "meerkat_schedule_update",
            &json!({"schedule_id": schedule_id, "target": reserved}),
        )
        .await
        .expect_err("an update that retargets to a reserved runnable is refused");
        assert_eq!(refused.code, INVALID_ARGUMENTS);
        assert!(refused.message.contains(RESERVED), "{}", refused.message);
        let stored = handle_schedule_tools_call(
            &service,
            "meerkat_schedule_get",
            &json!({"schedule_id": schedule_id}),
        )
        .await
        .expect("get");
        assert_eq!(stored["target"], other, "the stored target is unchanged");
        assert_eq!(
            stored["revision"], created["revision"],
            "nothing was revised"
        );

        // An update that writes no target is not asked.
        handle_schedule_tools_call(
            &service,
            "meerkat_schedule_update",
            &json!({"schedule_id": schedule_id, "name": "renamed"}),
        )
        .await
        .expect("an update that writes no target");

        // The host's own write through the service is never refused.
        let mut own = schedule_request();
        own.target = TargetBinding::host_runnable(crate::HostRunnableTargetBinding {
            runnable: crate::HostRunnableName::parse(RESERVED).expect("runnable name"),
            params: None,
        });
        service
            .create(own)
            .await
            .expect("the host schedules on its own reserved runnable");

        // No name is reserved by its spelling: a service that reserved
        // nothing takes the same call.
        let unreserved = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        handle_schedule_tools_call(
            &unreserved,
            "meerkat_schedule_create",
            &request_on(&reserved),
        )
        .await
        .expect("no host reserved the name over this service");
    }

    /// The schedule tools refuse a `reasoning_effort` member written directly
    /// in a `create` spec or on a prompt action as invalid arguments, at
    /// create and at update: a refused create stores nothing, and a refused
    /// update leaves the schedule as it was. The same request with another
    /// unknown member in those places is taken as before.
    #[tokio::test]
    async fn schedule_tools_refuse_a_direct_reasoning_effort_member() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let target = |create_extra: Option<(&str, Value)>, action_extra: Option<(&str, Value)>| {
            let mut target = json!({
                "target_kind": "session",
                "type": "materialize_on_demand_session",
                "create": {"model": "claude-sonnet-4-6"},
                "action": {"type": "prompt", "prompt": "Check."}
            });
            if let Some((key, value)) = create_extra {
                target["create"][key] = value;
            }
            if let Some((key, value)) = action_extra {
                target["action"][key] = value;
            }
            target
        };
        let refused_targets = [
            (
                target(Some(("reasoning_effort", json!("high"))), None),
                "not accepted in a schedule's session settings",
            ),
            (
                target(None, Some(("reasoning_effort", json!("high")))),
                "not accepted on a schedule's prompt action",
            ),
        ];
        let assert_refused = |error: ScheduleToolError, sentence: &str| {
            assert_eq!(error.code, INVALID_ARGUMENTS, "{error:?}");
            assert!(
                error.message.contains("reasoning_effort") && error.message.contains(sentence),
                "{error:?}"
            );
        };

        for (refused, sentence) in &refused_targets {
            let mut request = serde_json::to_value(schedule_request()).expect("valid request");
            request["target"] = refused.clone();
            let error = handle_schedule_tools_call(&service, "meerkat_schedule_create", &request)
                .await
                .expect_err("the create is refused");
            assert_refused(error, sentence);
        }
        let listed = handle_schedule_tools_call(&service, "meerkat_schedule_list", &json!({}))
            .await
            .expect("list");
        assert_eq!(listed["schedules"], json!([]), "nothing is stored");

        let mut request = serde_json::to_value(schedule_request()).expect("valid request");
        request["target"] = target(
            Some(("colour", json!("blue"))),
            Some(("colour", json!("blue"))),
        );
        let created = handle_schedule_tools_call(&service, "meerkat_schedule_create", &request)
            .await
            .expect("another unknown member is taken as before");
        let schedule_id = created["schedule_id"]
            .as_str()
            .expect("create returns schedule_id")
            .to_string();
        let read = || async {
            handle_schedule_tools_call(
                &service,
                "meerkat_schedule_get",
                &json!({ "schedule_id": schedule_id }),
            )
            .await
            .expect("get")
        };
        let before = read().await;
        assert!(!before.to_string().contains("colour"), "{before}");

        for (refused, sentence) in &refused_targets {
            let error = handle_schedule_tools_call(
                &service,
                "meerkat_schedule_update",
                &json!({ "schedule_id": schedule_id, "target": refused }),
            )
            .await
            .expect_err("the update is refused");
            assert_refused(error, sentence);
        }
        assert_eq!(read().await, before, "a refused update changes nothing");
    }

    /// Tool visibility is decided per tool name, so `meerkat_schedule_update`
    /// can be visible while `meerkat_schedule_create` is filtered out (for
    /// example `--block-tool meerkat_schedule_create`, a per-turn allow list,
    /// or a member tool policy that allows edits but not creation). Update
    /// must then still carry every replaceable shape itself: each field it
    /// shares with create is the identical schema, no field defers its shape
    /// to the create tool, and the session-scoped wrapper advertises the
    /// `current_session` shortcut on update's target exactly as on create's.
    #[tokio::test]
    async fn update_schema_is_self_contained_when_create_is_not_visible() {
        let tools = schedule_tools_list();
        let schema_of = |name: &str| {
            tools
                .iter()
                .find(|tool| tool["name"] == name)
                .expect("schedule tool schema must exist")["inputSchema"]
                .clone()
        };
        let create = schema_of("meerkat_schedule_create");
        let update = schema_of("meerkat_schedule_update");
        let create_properties = create["properties"]
            .as_object()
            .expect("create schema properties");
        let update_properties = update["properties"]
            .as_object()
            .expect("update schema properties");

        for (field, create_shape) in create_properties {
            assert_eq!(
                update_properties.get(field),
                Some(create_shape),
                "update.{field} must carry the create shape itself, not point at it"
            );
        }
        assert_eq!(update["required"], json!(["schedule_id"]));
        assert!(
            !update.to_string().contains("meerkat_schedule_create"),
            "no update field may defer its shape to the create tool"
        );

        // The replacement from the review scenario (repeat every 15 minutes)
        // resolves from the update schema alone.
        let interval = update["properties"]["trigger"]["oneOf"]
            .as_array()
            .expect("update trigger variants")
            .iter()
            .find(|variant| variant["properties"]["type"]["const"] == "interval")
            .expect("update trigger advertises the interval variant");
        assert_eq!(
            interval["required"],
            json!(["type", "start_at_utc", "every_seconds"])
        );

        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let dispatcher = CurrentSessionScheduleToolDispatcher::new(
            Arc::new(ScheduleToolDispatcher::new(service)),
            SessionId::new(),
        );
        let session_tools = dispatcher.tools();
        let session_target_types = |name: &str| {
            session_tools
                .iter()
                .find(|tool| tool.name == name)
                .expect("session-scoped schedule tool")
                .input_schema["properties"]["target"]["oneOf"][0]["properties"]["type"]["enum"]
                .clone()
        };
        let update_target_types = session_target_types("meerkat_schedule_update");
        assert_eq!(
            update_target_types,
            session_target_types("meerkat_schedule_create")
        );
        assert!(
            update_target_types
                .as_array()
                .expect("update target type enum")
                .iter()
                .any(|value| value.as_str() == Some("current_session")),
            "session-scoped wrapper should advertise current_session on update"
        );
    }

    #[tokio::test]
    async fn schedule_tool_dispatcher_delegates_to_schedule_handler() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let dispatcher = ScheduleToolDispatcher::new(service.clone());
        let args = asking_for_the_whole(
            &serde_json::to_value(schedule_request()).map_err(|error| error.to_string())?,
        )
        .to_string();
        let raw = RawValue::from_string(args).map_err(|error| error.to_string())?;
        let call = tool_call("sched-1", "meerkat_schedule_create", raw.as_ref());

        let outcome = dispatcher
            .dispatch(call)
            .await
            .map_err(|error| format!("{error:?}"))?;
        let created_value: Value = serde_json::from_str(&outcome.result.text_content())
            .map_err(|error| error.to_string())?;
        assert_eq!(created_value["name"].as_str(), Some("heartbeat"));
        assert!(created_value["schedule_id"].as_str().is_some());

        let listed = handle_schedule_tools_call(&service, "meerkat_schedule_list", &json!({}))
            .await
            .map_err(|error| format!("{error:?}"))?;
        assert_eq!(listed["schedules"].as_array().map(Vec::len), Some(1));
        Ok(())
    }

    #[tokio::test]
    async fn current_session_schedule_dispatcher_rewrites_create_target() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let current_session_id = SessionId::new();
        let dispatcher = CurrentSessionScheduleToolDispatcher::new(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            current_session_id.clone(),
        );
        let tools = dispatcher.tools();
        let create_tool = tools
            .iter()
            .find(|tool| tool.name == "meerkat_schedule_create")
            .expect("create tool");
        let target_types = &create_tool.input_schema["properties"]["target"]["oneOf"][0]["properties"]
            ["type"]["enum"];
        assert!(
            target_types
                .as_array()
                .expect("target type enum")
                .iter()
                .any(|value| value.as_str() == Some("current_session")),
            "session-scoped wrapper should advertise current_session"
        );

        let request = json!({
            "name": "self-followup",
            "trigger": {
                "type": "interval",
                "start_at_utc": (Utc::now() + Duration::minutes(1)).to_rfc3339(),
                "every_seconds": 60
            },
            "target": {
                "target_kind": "session",
                "type": "current_session",
                "action": {
                    "type": "prompt",
                    "prompt": "check this session"
                }
            },
            "misfire_policy": { "type": "skip" },
            "overlap_policy": "skip_if_running",
            "missing_target_policy": "mark_misfired",
            "planning_horizon_occurrences": 1
        });
        let raw = RawValue::from_string(asking_for_the_whole(&request).to_string())
            .map_err(|error| error.to_string())?;
        let outcome = dispatcher
            .dispatch(tool_call(
                "sched-current-create",
                "meerkat_schedule_create",
                raw.as_ref(),
            ))
            .await
            .map_err(|error| format!("{error:?}"))?;

        let created: Value = serde_json::from_str(&outcome.result.text_content())
            .map_err(|error| error.to_string())?;
        assert_eq!(
            created["target"]["type"].as_str(),
            Some("resumable_session")
        );
        assert_eq!(
            created["target"]["session_id"].as_str(),
            Some(current_session_id.to_string().as_str())
        );

        let listed = handle_schedule_tools_call(&service, "meerkat_schedule_list", &json!({}))
            .await
            .map_err(|error| format!("{error:?}"))?;
        assert_eq!(
            listed["schedules"][0]["target"]["type"].as_str(),
            Some("resumable_session")
        );
        Ok(())
    }

    /// An agent's `current_session` shortcut is read by the tool host before
    /// the schedule service sees a target: a `reasoning_effort` member written
    /// directly on its prompt action is refused there too, as invalid
    /// arguments, and nothing is stored.
    #[tokio::test]
    async fn current_session_schedule_dispatcher_refuses_a_direct_reasoning_effort_member() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let dispatcher = CurrentSessionScheduleToolDispatcher::new(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            SessionId::new(),
        );
        let request = json!({
            "name": "self-followup",
            "trigger": {
                "type": "interval",
                "start_at_utc": (Utc::now() + Duration::minutes(1)).to_rfc3339(),
                "every_seconds": 60
            },
            "target": {
                "target_kind": "session",
                "type": "current_session",
                "action": {
                    "type": "prompt",
                    "prompt": "check this session",
                    "reasoning_effort": "high"
                }
            },
            "planning_horizon_occurrences": 1
        });
        let raw = RawValue::from_string(request.to_string()).expect("raw arguments");
        let refused = dispatcher
            .dispatch(tool_call(
                "sched-current-level",
                "meerkat_schedule_create",
                raw.as_ref(),
            ))
            .await
            .expect_err("the create is refused");
        assert!(
            matches!(refused, ToolError::InvalidArguments { .. }),
            "{refused:?}"
        );
        let text = format!("{refused:?}");
        assert!(
            text.contains("reasoning_effort")
                && text.contains("not accepted on a schedule's prompt action"),
            "{text}"
        );
        let listed = handle_schedule_tools_call(&service, "meerkat_schedule_list", &json!({}))
            .await
            .expect("list");
        assert_eq!(listed["schedules"], json!([]), "nothing is stored");
    }

    #[tokio::test]
    async fn current_session_schedule_dispatcher_rewrites_update_target() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let current_session_id = SessionId::new();
        let dispatcher = CurrentSessionScheduleToolDispatcher::new(
            Arc::new(ScheduleToolDispatcher::new(service)),
            current_session_id.clone(),
        );

        let create_raw = RawValue::from_string(
            serde_json::to_string(&schedule_request_for(&current_session_id))
                .map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        let created = dispatcher
            .dispatch(tool_call(
                "sched-current-update-create",
                "meerkat_schedule_create",
                create_raw.as_ref(),
            ))
            .await
            .map_err(|error| format!("{error:?}"))?;
        let created: Value = serde_json::from_str(&created.result.text_content())
            .map_err(|error| error.to_string())?;
        let schedule_id = created["schedule_id"]
            .as_str()
            .ok_or_else(|| "missing schedule_id".to_string())?;

        let update = json!({
            "schedule_id": schedule_id,
            "target": {
                "target_kind": "session",
                "type": "current_session",
                "action": {
                    "type": "prompt",
                    "prompt": "updated self followup"
                }
            }
        });
        let update_raw = RawValue::from_string(asking_for_the_whole(&update).to_string())
            .map_err(|error| error.to_string())?;
        let updated = dispatcher
            .dispatch(tool_call(
                "sched-current-update",
                "meerkat_schedule_update",
                update_raw.as_ref(),
            ))
            .await
            .map_err(|error| format!("{error:?}"))?;
        let updated: Value = serde_json::from_str(&updated.result.text_content())
            .map_err(|error| error.to_string())?;

        assert_eq!(
            updated["target"]["type"].as_str(),
            Some("resumable_session")
        );
        assert_eq!(
            updated["target"]["session_id"].as_str(),
            Some(current_session_id.to_string().as_str())
        );
        Ok(())
    }

    #[tokio::test]
    async fn current_session_schedule_dispatcher_uses_host_resolver_target() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let current_session_id = SessionId::new();
        let dispatcher = CurrentSessionScheduleToolDispatcher::new_with_resolver(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            current_session_id,
            Arc::new(IdentityCurrentSessionResolver),
        );

        let request = json!({
            "name": "identity-followup",
            "trigger": {
                "type": "interval",
                "start_at_utc": (Utc::now() + Duration::minutes(1)).to_rfc3339(),
                "every_seconds": 60
            },
            "target": {
                "target_kind": "session",
                "type": "current_session",
                "action": {
                    "type": "prompt",
                    "prompt": "check this identity"
                }
            },
            "misfire_policy": { "type": "skip" },
            "overlap_policy": "skip_if_running",
            "missing_target_policy": "mark_misfired",
            "planning_horizon_occurrences": 1
        });
        let raw = RawValue::from_string(asking_for_the_whole(&request).to_string())
            .map_err(|error| error.to_string())?;
        let outcome = dispatcher
            .dispatch(tool_call(
                "sched-current-identity-create",
                "meerkat_schedule_create",
                raw.as_ref(),
            ))
            .await
            .map_err(|error| format!("{error:?}"))?;

        let created: Value = serde_json::from_str(&outcome.result.text_content())
            .map_err(|error| error.to_string())?;
        assert_eq!(created["target"]["target_kind"].as_str(), Some("identity"));
        assert_eq!(
            created["target"]["type"].as_str(),
            Some("resumable_identity")
        );
        assert_eq!(
            created["target"]["identity"].as_str(),
            Some("domain:security")
        );

        let listed = handle_schedule_tools_call(&service, "meerkat_schedule_list", &json!({}))
            .await
            .map_err(|error| format!("{error:?}"))?;
        assert_eq!(
            listed["schedules"][0]["target"]["target_kind"].as_str(),
            Some("identity")
        );
        Ok(())
    }

    #[tokio::test]
    async fn current_session_schedule_dispatcher_preserves_contract_and_forwards_rewritten_hybrid_call()
     {
        let dispatcher = CurrentSessionScheduleToolDispatcher::new(
            Arc::new(HybridScheduleDispatcher::new()),
            SessionId::new(),
        );
        let request = json!({
            "target": {
                "target_kind": "session",
                "type": "current_session",
                "action": {
                    "type": "prompt",
                    "prompt": "continue"
                }
            }
        });
        let raw = RawValue::from_string(request.to_string()).expect("raw schedule arguments");
        let resolution = meerkat_core::ToolExecutionResolutionContext::new(
            meerkat_core::ToolDeadlineChain::new(vec![
                meerkat_core::ToolDeadlineContributor::finite(
                    meerkat_core::ToolDeadlineOwner::CoreToolDispatch,
                    std::time::Duration::from_mins(10),
                ),
            ])
            .expect("deadline chain"),
        );

        let plan = dispatcher
            .resolve_execution_plan(
                tool_call("schedule-hybrid", "meerkat_schedule_create", raw.as_ref()),
                &meerkat_core::ToolDispatchContext::default(),
                &resolution,
            )
            .expect("rewritten hybrid call should resolve through the inner owner");

        assert_eq!(plan.mode(), meerkat_core::ToolExecutionMode::Detached);
        let catalog = dispatcher.tool_catalog();
        assert!(
            dispatcher.tool_catalog_capabilities().exact_catalog,
            "the wrapper must preserve exact catalog authority"
        );
        assert_eq!(
            catalog[0].execution.default_mode(),
            meerkat_core::ToolExecutionMode::Fast,
            "rewriting the provider definition must not replace internal execution metadata"
        );
        assert!(
            catalog[0]
                .execution
                .supported_modes()
                .contains(&meerkat_core::ToolExecutionMode::Detached)
        );
        let provider_def = serde_json::to_value(catalog[0].tool.as_ref())
            .expect("provider-facing tool definition serializes");
        assert!(
            provider_def.get("execution").is_none(),
            "internal execution metadata must not leak into ToolDef serialization"
        );
        dispatcher
            .dispatch_resolved_with_context(
                tool_call("schedule-hybrid", "meerkat_schedule_create", raw.as_ref()),
                &meerkat_core::ToolDispatchContext::default(),
                &plan,
            )
            .await
            .expect("resolved dispatch must apply the identical target rewrite");
    }

    #[test]
    fn current_session_schedule_tools_follow_live_exact_catalog_callability() {
        let inner = Arc::new(LiveScheduleDispatcher::new());
        let inner_dispatcher: Arc<dyn AgentToolDispatcher> = inner.clone();
        let dispatcher =
            CurrentSessionScheduleToolDispatcher::new(inner_dispatcher, SessionId::new());

        assert_eq!(
            dispatcher
                .tools()
                .iter()
                .filter(|tool| tool.name == "meerkat_schedule_create")
                .count(),
            1,
            "the live callable exact-catalog entry should be provider-visible"
        );

        inner.callable.store(false, Ordering::SeqCst);

        assert!(
            dispatcher
                .tools()
                .iter()
                .all(|tool| tool.name != "meerkat_schedule_create"),
            "tools() must not retain the construction-time callable snapshot"
        );
        let catalog = dispatcher.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == "meerkat_schedule_create")
            .expect("exact catalog keeps the temporarily unavailable identity");
        assert_eq!(
            entry.callability.unavailable_reason(),
            Some(meerkat_core::ToolUnavailableReason::TemporarilyUnavailable)
        );
    }

    #[tokio::test]
    async fn current_session_schedule_dispatch_preserves_context_after_argument_rewrite() {
        let inner = Arc::new(LiveScheduleDispatcher::new());
        let inner_dispatcher: Arc<dyn AgentToolDispatcher> = inner.clone();
        let dispatcher =
            CurrentSessionScheduleToolDispatcher::new(inner_dispatcher, SessionId::new());
        let request = json!({
            "target": {
                "target_kind": "session",
                "type": "current_session",
                "action": {
                    "type": "prompt",
                    "prompt": "continue"
                }
            }
        });
        let raw = RawValue::from_string(request.to_string()).expect("raw schedule arguments");
        let context = meerkat_core::ToolDispatchContext::from_current_turn_input(
            &ContentInput::Blocks(vec![meerkat_core::ContentBlock::Image {
                media_type: "image/png".into(),
                data: "abc".into(),
            }]),
        );

        dispatcher
            .dispatch_with_context(
                tool_call("schedule-context", "meerkat_schedule_create", raw.as_ref()),
                &context,
            )
            .await
            .expect("rewritten schedule call should dispatch");

        assert!(
            inner.saw_context_image.load(Ordering::SeqCst),
            "the wrapper must forward the caller's original dispatch context"
        );
        assert_eq!(
            inner
                .rewritten_target_type
                .lock()
                .expect("rewritten target recorder lock")
                .as_deref(),
            Some("resumable_session"),
            "the same forwarded call must carry the rewritten durable target"
        );
    }

    #[tokio::test]
    async fn schedule_tool_dispatcher_unknown_tool_is_not_found() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let dispatcher = ScheduleToolDispatcher::new(service);
        let raw = RawValue::from_string("{}".to_string()).expect("raw args");
        let err = dispatcher
            .dispatch(tool_call("sched-2", "unknown_schedule_tool", raw.as_ref()))
            .await
            .expect_err("unknown tool should fail");

        assert!(matches!(err, ToolError::NotFound { .. }));
    }

    #[tokio::test]
    async fn schedule_tool_dispatcher_maps_unsupported_backend_to_execution_failed() {
        let service = ScheduleService::new(Arc::new(crate::DisabledScheduleStore));
        let dispatcher = ScheduleToolDispatcher::new(service);
        let raw = RawValue::from_string(
            serde_json::to_string(&schedule_request()).expect("schedule request json"),
        )
        .expect("raw args");
        let err = dispatcher
            .dispatch(tool_call(
                "sched-3",
                "meerkat_schedule_create",
                raw.as_ref(),
            ))
            .await
            .expect_err("unsupported backend should fail");

        assert!(matches!(err, ToolError::ExecutionFailed { .. }));
    }

    /// Once every attached identity probe is gone, an identity create reaches
    /// agents as a temporarily unavailable tool through both schedule tool
    /// dispatchers, and the wire as `CAPABILITY_UNAVAILABLE`.
    #[tokio::test]
    async fn schedule_tools_report_a_stopped_identity_judge_as_unavailable() {
        struct VouchingProbe;

        #[async_trait]
        impl crate::ScheduleIdentityTargetProbe for VouchingProbe {
            async fn probe_identity_target(
                &self,
                _binding: &IdentityTargetBinding,
            ) -> Result<crate::IdentityTargetDeliverability, ScheduleDomainError> {
                Ok(crate::IdentityTargetDeliverability::Deliverable)
            }
        }

        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let probe: Arc<dyn crate::ScheduleIdentityTargetProbe> = Arc::new(VouchingProbe);
        service.attach_identity_target_probe(&probe);
        drop(probe);
        let mut request = schedule_request();
        request.target = TargetBinding::identity(IdentityTargetBinding::resumable(
            "domain:ops",
            ScheduledSessionAction::Prompt {
                prompt: ContentInput::from("tool surface"),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        ));
        let arguments = serde_json::to_value(&request).expect("schedule request json");
        let raw = RawValue::from_string(arguments.to_string()).expect("raw args");

        let dispatched = ScheduleToolDispatcher::new(service.clone())
            .dispatch(tool_call(
                "sched-4",
                "meerkat_schedule_create",
                raw.as_ref(),
            ))
            .await
            .expect_err("no live probe judges the identity target");
        assert!(
            matches!(
                dispatched,
                ToolError::Unavailable {
                    reason: ToolUnavailableReason::TemporarilyUnavailable,
                    ..
                }
            ),
            "expected a temporarily unavailable tool, found {dispatched:?}"
        );
        let surfaced = crate::ScheduleToolSurface::new(service.clone())
            .dispatch(tool_call(
                "sched-5",
                "meerkat_schedule_create",
                raw.as_ref(),
            ))
            .await
            .expect_err("no live probe judges the identity target");
        assert!(
            matches!(surfaced, ToolError::Unavailable { .. }),
            "expected an unavailable tool, found {surfaced:?}"
        );
        let wire = handle_schedule_tools_call(&service, "meerkat_schedule_create", &arguments)
            .await
            .expect_err("no live probe judges the identity target");
        assert_eq!(wire.code, CAPABILITY_UNAVAILABLE);
    }

    #[test]
    #[allow(clippy::panic)]
    fn schedule_tools_have_schedule_provenance() {
        let service = ScheduleService::new(Arc::new(crate::DisabledScheduleStore));
        let dispatcher = ScheduleToolDispatcher::new(service);
        let tools = dispatcher.tools();
        assert!(
            !tools.is_empty(),
            "schedule should expose at least one tool"
        );
        for tool in tools.iter() {
            let prov = tool
                .provenance
                .as_ref()
                .unwrap_or_else(|| panic!("schedule tool '{}' is missing provenance", tool.name));
            assert_eq!(
                prov.kind,
                meerkat_core::types::ToolSourceKind::Schedule,
                "schedule tool '{}' should have Schedule provenance",
                tool.name
            );
            assert_eq!(prov.source_id, "schedule");
        }
    }

    fn allow_list_policy(names: &[&str]) -> meerkat_core::ops::ToolAccessPolicy {
        meerkat_core::ops::ToolAccessPolicy::AllowList(
            names
                .iter()
                .copied()
                .collect::<meerkat_core::types::ToolNameSet>(),
        )
    }

    fn spawn_helper_create_args(policy_json: Option<Value>) -> Value {
        let mut options = serde_json::Map::new();
        if let Some(policy) = policy_json {
            options.insert("tool_access_policy".to_string(), policy);
        }
        json!({
            "name": "gated-helper",
            "trigger": {
                "type": "interval",
                "start_at_utc": (Utc::now() + Duration::minutes(1)).to_rfc3339(),
                "every_seconds": 60
            },
            "target": {
                "target_kind": "mob",
                "type": "spawn_helper",
                "mob_id": "ops",
                "member_id": "helper-1",
                "prompt": "do scheduled work",
                "options": Value::Object(options)
            },
            "misfire_policy": { "type": "skip" },
            "overlap_policy": "skip_if_running",
            "missing_target_policy": "mark_misfired",
            "planning_horizon_occurrences": 1
        })
    }

    #[test]
    fn creator_policy_passthrough_when_ungated() {
        let args = spawn_helper_create_args(None);
        let out = enforce_creator_tool_access_policy(args.clone(), None, "meerkat_schedule_create")
            .expect("ungated creator passes through");
        assert_eq!(out, args, "ungated creator must not alter the request");
    }

    #[test]
    fn creator_policy_stamps_absent_helper_policy() {
        let creator = allow_list_policy(&["send_message"]);
        let out = enforce_creator_tool_access_policy(
            spawn_helper_create_args(None),
            Some(&creator),
            "meerkat_schedule_create",
        )
        .expect("absent helper policy is stamped");
        let stamped: meerkat_core::ops::ToolAccessPolicy =
            serde_json::from_value(out["target"]["options"]["tool_access_policy"].clone())
                .expect("stamped policy parses");
        assert_eq!(stamped, creator);
    }

    #[test]
    fn creator_policy_stamps_inherit_helper_policy() {
        let creator = allow_list_policy(&["send_message"]);
        let out = enforce_creator_tool_access_policy(
            spawn_helper_create_args(Some(json!({ "type": "inherit" }))),
            Some(&creator),
            "meerkat_schedule_create",
        )
        .expect("inherit helper policy is stamped");
        let stamped: meerkat_core::ops::ToolAccessPolicy =
            serde_json::from_value(out["target"]["options"]["tool_access_policy"].clone())
                .expect("stamped policy parses");
        assert_eq!(stamped, creator);
    }

    #[test]
    fn creator_policy_allows_matching_explicit_helper_policy() {
        let creator = allow_list_policy(&["peers", "send_message"]);
        // Same set, different order: comparison is typed set equality, not
        // JSON text equality.
        let out = enforce_creator_tool_access_policy(
            spawn_helper_create_args(Some(json!({
                "type": "allow_list",
                "value": ["send_message", "peers"]
            }))),
            Some(&creator),
            "meerkat_schedule_create",
        )
        .expect("matching explicit policy passes");
        let kept: meerkat_core::ops::ToolAccessPolicy =
            serde_json::from_value(out["target"]["options"]["tool_access_policy"].clone())
                .expect("kept policy parses");
        assert_eq!(kept, creator);
    }

    #[test]
    fn creator_policy_denies_diverging_explicit_helper_policy() {
        let creator = allow_list_policy(&["send_message"]);
        let err = enforce_creator_tool_access_policy(
            spawn_helper_create_args(Some(json!({
                "type": "allow_list",
                "value": ["bash"]
            }))),
            Some(&creator),
            "meerkat_schedule_create",
        )
        .expect_err("a scheduled helper must not exceed the creator's policy");
        assert_eq!(err, ToolError::access_denied("meerkat_schedule_create"));
    }

    #[test]
    fn creator_policy_ignores_non_helper_targets() {
        let creator = allow_list_policy(&["send_message"]);
        let args = json!({
            "target": {
                "target_kind": "session",
                "type": "exact_session",
                "session_id": "01920000-0000-7000-8000-000000000001",
                "action": { "type": "prompt", "prompt": "hello" }
            }
        });
        let out = enforce_creator_tool_access_policy(
            args.clone(),
            Some(&creator),
            "meerkat_schedule_create",
        )
        .expect("non-helper targets pass through");
        assert_eq!(out, args);
    }

    #[test]
    fn creator_policy_inherit_creator_fails_closed() {
        let err = enforce_creator_tool_access_policy(
            spawn_helper_create_args(None),
            Some(&meerkat_core::ops::ToolAccessPolicy::Inherit),
            "meerkat_schedule_create",
        )
        .expect_err("an unresolved creator Inherit is a wiring fault");
        assert_eq!(err, ToolError::access_denied("meerkat_schedule_create"));
    }

    #[tokio::test]
    async fn gated_creator_helper_schedule_persists_stamped_policy() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let creator = allow_list_policy(&["send_message"]);
        let dispatcher = CurrentSessionScheduleToolDispatcher::new(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            SessionId::new(),
        )
        .with_creator_tool_access_policy(Some(creator.clone()))
        // The creator holds the mob tools: a session that does not is
        // refused a helper schedule before anything is stamped.
        .with_mob_tools_held(true);

        let request = spawn_helper_create_args(None);
        let raw =
            RawValue::from_string(asking_for_the_whole(&request).to_string()).expect("raw args");
        let outcome = dispatcher
            .dispatch(tool_call(
                "sched-gated-create",
                "meerkat_schedule_create",
                raw.as_ref(),
            ))
            .await
            .expect("gated helper schedule create succeeds");
        let created: Value =
            serde_json::from_str(&outcome.result.text_content()).expect("created schedule JSON");
        let persisted: meerkat_core::ops::ToolAccessPolicy =
            serde_json::from_value(created["target"]["options"]["tool_access_policy"].clone())
                .expect("persisted policy parses");
        assert_eq!(
            persisted, creator,
            "the stored schedule must carry the creator's policy"
        );
    }

    // --- bounded occurrence reads -------------------------------------------

    fn interval_trigger(every_seconds: u64) -> TriggerSpec {
        TriggerSpec::Interval(IntervalTriggerSpec {
            start_at_utc: Utc::now() + Duration::minutes(1),
            every_seconds,
            end_at_utc: None,
        })
    }

    fn bounded_read_request(trigger: TriggerSpec, occurrences: u32) -> CreateScheduleRequest {
        CreateScheduleRequest {
            trigger,
            planning_horizon_days: Some(2),
            planning_horizon_occurrences: Some(occurrences),
            ..schedule_request()
        }
    }

    async fn create_for_bounded_reads(
        service: &ScheduleService,
        occurrences: u32,
    ) -> Result<String, String> {
        let schedule = service
            .create(bounded_read_request(interval_trigger(60), occurrences))
            .await
            .map_err(|error| error.to_string())?;
        Ok(schedule.schedule_id.to_string())
    }

    async fn read_occurrences(
        service: &ScheduleService,
        args: Value,
    ) -> Result<Value, ScheduleToolError> {
        handle_schedule_tools_call(service, "meerkat_schedule_occurrences", &args).await
    }

    fn rows_of(reply: &Value) -> Result<Vec<Value>, String> {
        reply["occurrences"]
            .as_array()
            .cloned()
            .ok_or_else(|| format!("reply has no occurrences array: {reply}"))
    }

    fn ids_of(rows: &[Value]) -> Vec<String> {
        rows.iter()
            .filter_map(|row| row["occurrence_id"].as_str().map(str::to_string))
            .collect()
    }

    fn utc(text: &str) -> Result<DateTime<Utc>, String> {
        DateTime::parse_from_rfc3339(text)
            .map(|parsed| parsed.with_timezone(&Utc))
            .map_err(|error| format!("{text}: {error}"))
    }

    fn row_key(row: &Value) -> Result<OccurrencePageKey, String> {
        let due = row["due_at_utc"]
            .as_str()
            .ok_or_else(|| format!("row has no due_at_utc: {row}"))?;
        Ok(OccurrencePageKey {
            due_at_ms: utc(due)?.timestamp_millis(),
            schedule_revision: row["schedule_revision"]
                .as_u64()
                .ok_or_else(|| format!("row has no schedule_revision: {row}"))?,
            occurrence_ordinal: row["occurrence_ordinal"]
                .as_u64()
                .ok_or_else(|| format!("row has no occurrence_ordinal: {row}"))?,
        })
    }

    fn stockholm_morning_and_afternoon() -> TriggerSpec {
        TriggerSpec::Calendar(crate::CalendarTriggerSpec {
            timezone: "Europe/Stockholm".into(),
            minute: crate::CalendarFieldSpec::Values(vec![15]),
            hour: crate::CalendarFieldSpec::Values(vec![6, 16]),
            day_of_month: crate::CalendarFieldSpec::Any,
            month: crate::CalendarFieldSpec::Any,
            day_of_week: crate::CalendarFieldSpec::Any,
            year: None,
        })
    }

    /// With only `schedule_id` the reply is one page of 50 occurrence
    /// summaries in due order: identity, timing, delivery state and the
    /// target's kind and ids, without the trigger, the target's action or any
    /// machine state. Whole occurrences are opt-in: `view: "full"` pages
    /// them, each with its trigger and target once and without machine state
    /// or claim token, and an `occurrence_id` read returns one whole, with
    /// its receipts. The rest of the history follows the page's cursor.
    #[tokio::test]
    async fn occurrence_pages_default_to_summaries_and_full_is_opt_in() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let schedule_id = create_for_bounded_reads(&service, 60).await?;

        let reply = read_occurrences(&service, json!({ "schedule_id": schedule_id }))
            .await
            .map_err(|error| format!("{error:?}"))?;

        let rows = rows_of(&reply)?;
        assert_eq!(rows.len(), 50, "the default page");
        assert_eq!(reply["page"]["returned"].as_u64(), Some(50), "{reply}");
        assert_eq!(reply["page"]["has_more"].as_bool(), Some(true), "{reply}");
        let cursor = reply["page"]["next_cursor"]
            .as_str()
            .ok_or("the default page continues")?
            .to_string();
        for row in &rows {
            for dropped in [
                "machine_state",
                "claim_token",
                "trigger_snapshot",
                "target_snapshot",
            ] {
                assert!(
                    row.get(dropped).is_none(),
                    "a default row keeps {dropped}: {row}"
                );
            }
            assert_eq!(row["target"]["target_kind"], "session", "{row}");
            assert!(
                !row.to_string().contains("tool surface"),
                "a default row carries no prompt: {row}"
            );
        }
        // Explicit nulls and view=summary take the same default.
        for args in [
            json!({ "schedule_id": schedule_id, "view": null, "limit": null, "cursor": null }),
            json!({ "schedule_id": schedule_id, "view": "summary" }),
        ] {
            let same = read_occurrences(&service, args)
                .await
                .map_err(|error| format!("{error:?}"))?;
            assert_eq!(same, reply, "an all-default call must not change the reply");
        }

        let full = read_occurrences(
            &service,
            json!({ "schedule_id": schedule_id, "view": "full" }),
        )
        .await
        .map_err(|error| format!("{error:?}"))?;
        let full_rows = rows_of(&full)?;
        assert_eq!(full_rows.len(), 50, "view=full pages the same way");
        for row in &full_rows {
            for dropped in ["machine_state", "claim_token"] {
                assert!(
                    row.get(dropped).is_none(),
                    "a full row keeps {dropped}: {row}"
                );
            }
            assert!(
                row.get("target_snapshot").is_some() && row.get("trigger_snapshot").is_some(),
                "view=full is the whole occurrence: {row}"
            );
            assert_eq!(
                row.to_string().matches("tool surface").count(),
                1,
                "the prompt is in a full row once: {row}"
            );
        }

        let first_id = rows
            .first()
            .and_then(|row| row["occurrence_id"].as_str())
            .ok_or("the first row's occurrence_id")?;
        let exact = read_occurrences(
            &service,
            json!({ "schedule_id": schedule_id, "occurrence_id": first_id }),
        )
        .await
        .map_err(|error| format!("{error:?}"))?;
        let exact_rows = rows_of(&exact)?;
        assert_eq!(ids_of(&exact_rows), vec![first_id.to_string()]);
        assert!(
            exact_rows
                .iter()
                .all(|row| row.get("target_snapshot").is_some()
                    && row.get("machine_state").is_none()),
            "an occurrence_id read returns the whole occurrence: {exact}"
        );
        assert!(exact["receipts"].is_array(), "{exact}");

        let rest = read_occurrences(
            &service,
            json!({ "schedule_id": schedule_id, "cursor": cursor }),
        )
        .await
        .map_err(|error| format!("{error:?}"))?;
        assert_eq!(rows_of(&rest)?.len(), 10);
        assert_eq!(rest["page"]["has_more"].as_bool(), Some(false), "{rest}");
        assert!(rest["page"]["next_cursor"].is_null(), "{rest}");
        Ok(())
    }

    /// A summary row carries no field without a bound: the failure detail and
    /// the runtime outcome's detail or callback payload are cut to bounded
    /// heads, as a schedule summary cuts its action text.
    #[tokio::test]
    async fn occurrence_summaries_carry_bounded_heads_only() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let schedule = service
            .create(bounded_read_request(interval_trigger(60), 1))
            .await
            .map_err(|error| error.to_string())?;
        let mut occurrence = Occurrence::planned_write_from_schedule(
            &schedule,
            OccurrenceOrdinal(1),
            Utc::now() + Duration::minutes(5),
        )
        .map_err(|error| error.to_string())?
        .occurrence()
        .clone();
        let failure = "f".repeat(5_000);
        let payload = "p".repeat(5_000);
        occurrence.failure_detail = Some(failure.clone());
        occurrence.runtime_outcome = Some(RuntimeDeliveryOutcome::CompletionCallbackPending {
            tool_name: "approve".to_string(),
            payload: json!({ "blob": payload }),
        });

        let row = occurrence_summary(&occurrence).map_err(|error| error.message)?;
        let text = row.to_string();
        assert!(row.get("failure_detail").is_none(), "{row}");
        let head = row["failure_detail_head"]
            .as_str()
            .ok_or("failure_detail_head")?;
        assert!(
            head.starts_with("fff") && head.chars().count() <= 163,
            "the failure detail is a bounded head: {head}"
        );
        assert_eq!(
            row["runtime_outcome"]["kind"], "completion_callback_pending",
            "{row}"
        );
        let outcome_head = row["runtime_outcome"]["detail_head"]
            .as_str()
            .ok_or("runtime_outcome.detail_head")?;
        assert!(
            outcome_head.chars().count() <= 163,
            "the runtime outcome is a bounded head: {outcome_head}"
        );
        assert!(
            !text.contains(&failure) && !text.contains(&payload),
            "no unbounded text in a summary row"
        );
        assert!(
            text.len() < 2_048,
            "a summary row is bounded: {} bytes",
            text.len()
        );

        occurrence.failure_detail = None;
        occurrence.runtime_outcome = Some(RuntimeDeliveryOutcome::AdmissionAccepted);
        let row = occurrence_summary(&occurrence).map_err(|error| error.message)?;
        assert_eq!(
            row["runtime_outcome"],
            json!({ "kind": "admission_accepted" }),
            "{row}"
        );
        assert!(row.get("failure_detail_head").is_none(), "{row}");
        Ok(())
    }

    /// Every field a summary keeps is bounded, also when the schedule's own
    /// values are not: a kept target id is cut to its first 200 characters,
    /// and a trigger over 1,024 serialized bytes (a calendar that lists
    /// thousands of values, for one) is named by its type and timezone with
    /// its full length. `meerkat_schedule_get` returns both whole.
    #[tokio::test]
    async fn summaries_bound_oversized_target_ids_and_triggers() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let mut schedule = service
            .create(bounded_read_request(interval_trigger(60), 1))
            .await
            .map_err(|error| error.to_string())?;
        let mut occurrence = Occurrence::planned_write_from_schedule(
            &schedule,
            OccurrenceOrdinal(1),
            Utc::now() + Duration::minutes(5),
        )
        .map_err(|error| error.to_string())?
        .occurrence()
        .clone();
        let member_id = "m".repeat(5_000);
        let target = TargetBinding::Mob(Box::new(MobTargetBinding::Member {
            mob_id: "ops".into(),
            member_id: member_id.clone(),
            action: ScheduledMobAction::Send {
                content: ContentInput::from("ping"),
                render_metadata: None,
            },
        }));
        let trigger = TriggerSpec::Calendar(crate::CalendarTriggerSpec {
            timezone: "Europe/Stockholm".into(),
            minute: crate::CalendarFieldSpec::Values((0..10_000).map(|value| value % 60).collect()),
            hour: crate::CalendarFieldSpec::Any,
            day_of_month: crate::CalendarFieldSpec::Any,
            month: crate::CalendarFieldSpec::Any,
            day_of_week: crate::CalendarFieldSpec::Any,
            year: None,
        });
        schedule.target = target.clone();
        schedule.trigger = trigger.clone();
        occurrence.target_snapshot = target;
        occurrence.trigger_snapshot = trigger;

        let row = schedule_summary(&schedule).map_err(|error| error.message)?;
        let text = row.to_string();
        assert!(
            !text.contains(&member_id),
            "the member id is cut in a schedule summary"
        );
        assert!(
            text.len() < 2_048,
            "a schedule summary is bounded: {} bytes",
            text.len()
        );
        let kept = row["target"]["member_id"].as_str().ok_or("member_id")?;
        assert!(
            kept.starts_with("mmm") && kept.chars().count() <= 203,
            "{kept}"
        );
        assert_eq!(row["target"]["mob_id"], "ops", "{row}");
        assert_eq!(row["trigger"]["type"], "calendar", "{row}");
        assert_eq!(row["trigger"]["timezone"], "Europe/Stockholm", "{row}");
        assert!(row["trigger"].get("minute").is_none(), "{row}");
        assert!(
            row["trigger"]["trigger_chars"]
                .as_u64()
                .is_some_and(|chars| chars > 1_024),
            "{row}"
        );

        let row = occurrence_summary(&occurrence).map_err(|error| error.message)?;
        let text = row.to_string();
        assert!(
            !text.contains(&member_id),
            "the member id is cut in an occurrence summary"
        );
        assert!(
            text.len() < 2_048,
            "an occurrence summary is bounded: {} bytes",
            text.len()
        );
        Ok(())
    }

    /// A limit over the maximum is not refused: both tools return a page of
    /// 200 rows, and the page reports that more follow.
    #[tokio::test]
    async fn a_limit_over_the_maximum_returns_a_page_of_200() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let schedule_id = create_for_bounded_reads(&service, 210).await?;
        for limit in [201_u64, 5_000] {
            let reply = read_occurrences(
                &service,
                json!({ "schedule_id": schedule_id, "limit": limit }),
            )
            .await
            .map_err(|error| format!("limit {limit}: {error:?}"))?;
            assert_eq!(rows_of(&reply)?.len(), 200, "limit {limit}");
            assert_eq!(reply["page"]["returned"].as_u64(), Some(200), "{reply}");
            assert_eq!(reply["page"]["has_more"].as_bool(), Some(true), "{reply}");
            let cursor = reply["page"]["next_cursor"]
                .as_str()
                .ok_or("more occurrences follow")?;
            let rest = read_occurrences(
                &service,
                json!({ "schedule_id": schedule_id, "limit": limit, "cursor": cursor }),
            )
            .await
            .map_err(|error| format!("limit {limit}: {error:?}"))?;
            assert_eq!(rows_of(&rest)?.len(), 10, "limit {limit}");
            assert_eq!(rest["page"]["has_more"].as_bool(), Some(false), "{rest}");
        }

        // 200 more schedules beside the one above: 201 in all.
        for _ in 0..200 {
            service
                .create(bounded_read_request(interval_trigger(60), 1))
                .await
                .map_err(|error| error.to_string())?;
        }
        for limit in [201_u64, 5_000] {
            let listed =
                call_tool(&service, "meerkat_schedule_list", json!({ "limit": limit })).await?;
            assert_eq!(listed_ids(&listed)?.len(), 200, "limit {limit}");
            assert_eq!(listed["page"]["returned"].as_u64(), Some(200), "{limit}");
            assert_eq!(listed["page"]["has_more"].as_bool(), Some(true), "{limit}");
            let cursor = listed["page"]["next_cursor"]
                .as_str()
                .ok_or("more schedules follow")?;
            let rest = call_tool(
                &service,
                "meerkat_schedule_list",
                json!({ "limit": limit, "cursor": cursor }),
            )
            .await?;
            assert_eq!(listed_ids(&rest)?.len(), 1, "limit {limit}");
            assert_eq!(rest["page"]["has_more"].as_bool(), Some(false), "{rest}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn summary_view_drops_the_payload_and_keeps_delivery_state() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let schedule_id = create_for_bounded_reads(&service, 2).await?;

        let reply = read_occurrences(
            &service,
            json!({ "schedule_id": schedule_id, "view": "summary" }),
        )
        .await
        .map_err(|error| format!("{error:?}"))?;

        // Every list reply is paged, 50 rows by default.
        assert_eq!(reply["page"]["returned"].as_u64(), Some(2), "{reply}");
        assert_eq!(reply["page"]["has_more"].as_bool(), Some(false), "{reply}");
        assert!(reply["page"]["next_cursor"].is_null(), "{reply}");
        let rows = rows_of(&reply)?;
        assert_eq!(rows.len(), 2);
        for row in &rows {
            for dropped in ["machine_state", "trigger_snapshot", "target_snapshot"] {
                assert!(row.get(dropped).is_none(), "summary keeps {dropped}: {row}");
            }
            assert_eq!(row["phase"], "pending");
            assert!(
                row["last_receipt"].is_null(),
                "a pending occurrence has no receipt"
            );
            assert!(
                row["due_at_local"].is_null(),
                "an interval trigger has no local time"
            );
            assert_eq!(row["target"]["target_kind"], "session");
            assert_eq!(row["target"]["type"], "exact_session");
            assert!(
                row["target"].get("action").is_none(),
                "the action payload is dropped"
            );
        }
        Ok(())
    }

    #[test]
    fn calendar_occurrences_map_to_local_time_across_the_dst_change() -> Result<(), String> {
        // Europe/Stockholm leaves summer time on 2026-10-25 at 03:00 local.
        let trigger = stockholm_morning_and_afternoon();
        let planned = crate::occurrences_for_horizon(
            &trigger,
            Some(utc("2026-10-24T12:00:00Z")?),
            utc("2026-11-01T00:00:00Z")?,
            64,
        )
        .map_err(|error| error.to_string())?;
        assert_eq!(
            planned.iter().take(4).copied().collect::<Vec<_>>(),
            vec![
                utc("2026-10-24T14:15:00Z")?,
                utc("2026-10-25T05:15:00Z")?,
                utc("2026-10-25T15:15:00Z")?,
                utc("2026-10-26T05:15:00Z")?,
            ],
            "16:15 is 14:15Z in summer time and 15:15Z after the change"
        );
        assert!(planned.contains(&utc("2026-10-31T15:15:00Z")?));

        let local = |at: DateTime<Utc>| local_due_at(&trigger, at);
        assert_eq!(
            local(utc("2026-10-24T14:15:00Z")?),
            Some((
                "2026-10-24T16:15:00+02:00".to_string(),
                "Europe/Stockholm".to_string()
            ))
        );
        assert_eq!(
            local(utc("2026-10-25T05:15:00Z")?).map(|(at, _)| at),
            Some("2026-10-25T06:15:00+01:00".to_string())
        );
        assert_eq!(
            local(utc("2026-10-25T15:15:00Z")?).map(|(at, _)| at),
            Some("2026-10-25T16:15:00+01:00".to_string())
        );
        assert_eq!(
            local(utc("2026-10-31T15:15:00Z")?).map(|(at, _)| at),
            Some("2026-10-31T16:15:00+01:00".to_string())
        );
        assert_eq!(
            local_due_at(&interval_trigger(60), utc("2026-10-25T15:15:00Z")?),
            None
        );
        Ok(())
    }

    #[test]
    fn local_day_bounds_parse_to_the_25_hour_day_in_utc() -> Result<(), String> {
        // The 25-hour local day 2026-10-25 in Europe/Stockholm, as a caller
        // would pass it: its first and last instant, each with its own offset.
        // The store-backed selection of that day is pinned in meerkat-store
        // (schedule_occurrence_list_pushdown.rs).
        let after = parse_due_bound("due_after_utc", Some("2026-10-25T00:00:00+02:00"))
            .map_err(|error| error.message)?
            .ok_or("due_after_utc should parse")?;
        let before = parse_due_bound("due_before_utc", Some("2026-10-25T23:59:59.999+01:00"))
            .map_err(|error| error.message)?
            .ok_or("due_before_utc should parse")?;
        assert_eq!(after, utc("2026-10-24T22:00:00Z")?);
        assert_eq!(before, utc("2026-10-25T22:59:59.999Z")?);

        let planned = crate::occurrences_for_horizon(
            &stockholm_morning_and_afternoon(),
            Some(utc("2026-10-24T12:00:00Z")?),
            utc("2026-11-01T00:00:00Z")?,
            64,
        )
        .map_err(|error| error.to_string())?;
        // The store's due bounds are inclusive on both ends.
        let day: Vec<_> = planned
            .into_iter()
            .filter(|due| *due >= after && *due <= before)
            .collect();
        assert_eq!(
            day,
            vec![utc("2026-10-25T05:15:00Z")?, utc("2026-10-25T15:15:00Z")?],
            "the day before (14:15Z) and the next week (10-31) stay out"
        );
        Ok(())
    }

    #[tokio::test]
    async fn due_bounds_are_inclusive_and_accept_any_offset() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let schedule_id = create_for_bounded_reads(&service, 6).await?;
        let all = rows_of(
            &read_occurrences(
                &service,
                json!({ "schedule_id": schedule_id, "view": "summary" }),
            )
            .await
            .map_err(|error| format!("{error:?}"))?,
        )?;
        let second = all.get(1).ok_or("expected six planned occurrences")?;
        let third = all.get(2).ok_or("expected six planned occurrences")?;
        let plus_one = chrono::FixedOffset::east_opt(3600).ok_or("offset")?;
        let bound = |row: &Value| -> Result<String, String> {
            let due = row["due_at_utc"].as_str().ok_or("due_at_utc")?;
            Ok(utc(due)?.with_timezone(&plus_one).to_rfc3339())
        };

        let reply = read_occurrences(
            &service,
            json!({
                "schedule_id": schedule_id,
                "view": "summary",
                "due_after_utc": bound(second)?,
                "due_before_utc": bound(third)?,
            }),
        )
        .await
        .map_err(|error| format!("{error:?}"))?;

        assert_eq!(
            ids_of(&rows_of(&reply)?),
            ids_of(&[second.clone(), third.clone()]),
            "both bounds are inclusive and their offset is honored"
        );
        Ok(())
    }

    #[tokio::test]
    async fn an_exact_occurrence_read_never_crosses_schedules() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let mine = create_for_bounded_reads(&service, 2).await?;
        let other = create_for_bounded_reads(&service, 2).await?;
        let my_rows = rows_of(
            &read_occurrences(&service, json!({ "schedule_id": mine }))
                .await
                .map_err(|error| format!("{error:?}"))?,
        )?;
        let occurrence_id = ids_of(&my_rows)
            .into_iter()
            .next()
            .ok_or("expected a planned occurrence")?;

        let exact = read_occurrences(
            &service,
            json!({ "schedule_id": mine, "occurrence_id": occurrence_id, "view": "summary" }),
        )
        .await
        .map_err(|error| format!("{error:?}"))?;
        let exact_rows = rows_of(&exact)?;
        assert_eq!(ids_of(&exact_rows), vec![occurrence_id.clone()]);
        for dropped in ["machine_state", "trigger_snapshot", "target_snapshot"] {
            assert!(
                exact_rows.iter().all(|row| row.get(dropped).is_none()),
                "the exact summary read keeps {dropped}"
            );
        }
        let receipts = exact["receipts"]
            .as_array()
            .ok_or("an exact read carries the receipts array")?;
        assert!(
            receipts
                .iter()
                .all(|receipt| receipt["occurrence_id"] == occurrence_id.as_str()),
            "only this occurrence's receipts"
        );

        // The same id under another schedule is not found, exactly like an
        // id that exists nowhere.
        for (schedule_id, candidate) in [
            (other, occurrence_id.clone()),
            (mine.clone(), crate::OccurrenceId::new().to_string()),
        ] {
            match read_occurrences(
                &service,
                json!({ "schedule_id": schedule_id, "occurrence_id": candidate }),
            )
            .await
            {
                Err(error) => assert_eq!(error.code, NOT_FOUND, "{error:?}"),
                Ok(reply) => return Err(format!("expected not found, got {reply}")),
            }
        }

        match read_occurrences(
            &service,
            json!({ "schedule_id": mine, "occurrence_id": occurrence_id, "limit": 1 }),
        )
        .await
        {
            Err(error) => assert_eq!(error.code, INVALID_ARGUMENTS, "{error:?}"),
            Ok(reply) => return Err(format!("occurrence_id with limit was accepted: {reply}")),
        }
        Ok(())
    }

    #[tokio::test]
    async fn pages_cover_every_row_once_in_due_order() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let schedule_id = create_for_bounded_reads(&service, 6).await?;
        let everything = ids_of(&rows_of(
            &read_occurrences(&service, json!({ "schedule_id": schedule_id }))
                .await
                .map_err(|error| format!("{error:?}"))?,
        )?);
        assert_eq!(everything.len(), 6);

        let mut seen = Vec::new();
        let mut pages = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..10 {
            let mut args = json!({ "schedule_id": schedule_id, "limit": 4, "view": "summary" });
            if let Some(cursor) = &cursor {
                args["cursor"] = json!(cursor);
            }
            let reply = read_occurrences(&service, args)
                .await
                .map_err(|error| format!("{error:?}"))?;
            let rows = rows_of(&reply)?;
            let page = &reply["page"];
            assert_eq!(page["returned"].as_u64(), Some(rows.len() as u64));
            let has_more = page["has_more"].as_bool().ok_or("page.has_more")?;
            pages.push((rows.len(), has_more));
            seen.extend(ids_of(&rows));
            if !has_more {
                assert!(page["next_cursor"].is_null(), "the last page has no cursor");
                break;
            }
            cursor = Some(
                page["next_cursor"]
                    .as_str()
                    .ok_or("has_more without next_cursor")?
                    .to_string(),
            );
        }
        assert_eq!(pages, vec![(4, true), (2, false)]);
        assert_eq!(seen, everything, "every row exactly once, in due order");
        Ok(())
    }

    #[tokio::test]
    async fn a_revision_supersede_between_pages_neither_repeats_nor_reorders() -> Result<(), String>
    {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let schedule_id = create_for_bounded_reads(&service, 6).await?;
        let first = read_occurrences(
            &service,
            json!({ "schedule_id": schedule_id, "limit": 2, "view": "summary" }),
        )
        .await
        .map_err(|error| format!("{error:?}"))?;
        let first_rows = rows_of(&first)?;
        let first_ids = ids_of(&first_rows);
        let boundary = row_key(first_rows.last().ok_or("first page is empty")?)?;
        let cursor = first["page"]["next_cursor"]
            .as_str()
            .ok_or("first page should continue")?
            .to_string();

        // Re-plan between the pages: the revision bumps and the old pending
        // rows are superseded by new ones.
        let parsed_id = parse_schedule_id(&schedule_id).map_err(|error| error.message)?;
        service
            .update(
                &parsed_id,
                UpdateScheduleRequest {
                    trigger: Some(interval_trigger(120)),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .map_err(|error| error.to_string())?;

        let second = read_occurrences(
            &service,
            json!({
                "schedule_id": schedule_id,
                "limit": 50,
                "cursor": cursor,
                "view": "summary",
            }),
        )
        .await
        .map_err(|error| format!("{error:?}"))?;
        let second_rows = rows_of(&second)?;
        let mut previous = boundary;
        for row in &second_rows {
            let id = row["occurrence_id"].as_str().ok_or("occurrence_id")?;
            assert!(
                !first_ids.iter().any(|seen| seen == id),
                "row {id} repeated after the cursor"
            );
            let key = row_key(row)?;
            assert!(
                key > previous,
                "rows after the cursor stay in key order: {row}"
            );
            previous = key;
        }
        Ok(())
    }

    #[test]
    fn summary_target_keeps_identifying_fields_and_drops_every_prompt() {
        let helper = json!({
            "target_kind": "mob",
            "type": "spawn_helper",
            "mob_id": "mob-1",
            "member_id": "helper-1",
            "prompt": "do the long task",
            "options": { "tool_access_policy": "inherit" },
        });
        assert_eq!(
            Value::Object(summary_target(&helper)),
            json!({
                "target_kind": "mob",
                "type": "spawn_helper",
                "mob_id": "mob-1",
                "member_id": "helper-1",
            })
        );
        let runnable = json!({
            "target_kind": "host_runnable",
            "runnable": "nightly-report",
            "params": { "window": "24h" },
        });
        assert_eq!(
            Value::Object(summary_target(&runnable)),
            json!({ "target_kind": "host_runnable", "runnable": "nightly-report" })
        );
        let identity = json!({
            "target_kind": "identity",
            "type": "resumable_identity",
            "identity": "member-1",
            "action": { "type": "prompt", "prompt": "run the check" },
        });
        assert_eq!(
            Value::Object(summary_target(&identity)),
            json!({
                "target_kind": "identity",
                "type": "resumable_identity",
                "identity": "member-1",
            })
        );
    }

    fn new_session_target_update() -> UpdateScheduleRequest {
        // schedule_request() mints a fresh session id, so this is a real
        // target change that keeps the trigger: the next revision re-plans the
        // same instants.
        UpdateScheduleRequest {
            target: Some(schedule_request().target),
            ..UpdateScheduleRequest::default()
        }
    }

    async fn all_rows_in_key_order(
        service: &ScheduleService,
        schedule_id: &str,
    ) -> Result<Vec<Value>, String> {
        let rows = rows_of(
            &read_occurrences(service, json!({ "schedule_id": schedule_id }))
                .await
                .map_err(|error| format!("{error:?}"))?,
        )?;
        let mut keyed = Vec::new();
        for row in rows {
            keyed.push((row_key(&row)?, row));
        }
        keyed.sort_by_key(|(key, _)| *key);
        Ok(keyed.into_iter().map(|(_, row)| row).collect())
    }

    /// Pages from `cursor` (or the start) to the end, returning every row and
    /// each page's (rows, has_more).
    async fn read_all_pages(
        service: &ScheduleService,
        schedule_id: &str,
        limit: usize,
        mut cursor: Option<String>,
    ) -> Result<(Vec<Value>, Vec<(usize, bool)>), String> {
        let mut rows = Vec::new();
        let mut pages = Vec::new();
        for _ in 0..64 {
            let mut args = json!({ "schedule_id": schedule_id, "limit": limit, "view": "summary" });
            if let Some(cursor) = &cursor {
                args["cursor"] = json!(cursor);
            }
            let reply = read_occurrences(service, args)
                .await
                .map_err(|error| format!("{error:?}"))?;
            let page_rows = rows_of(&reply)?;
            let has_more = reply["page"]["has_more"].as_bool().ok_or("page.has_more")?;
            pages.push((page_rows.len(), has_more));
            rows.extend(page_rows);
            if !has_more {
                return Ok((rows, pages));
            }
            cursor = Some(
                reply["page"]["next_cursor"]
                    .as_str()
                    .ok_or("has_more without next_cursor")?
                    .to_string(),
            );
        }
        Err("paging did not finish".into())
    }

    #[tokio::test]
    async fn a_same_instant_replan_between_pages_continues_at_the_cursor_instant()
    -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let schedule_id = create_for_bounded_reads(&service, 6).await?;
        let first = read_occurrences(
            &service,
            json!({ "schedule_id": schedule_id, "limit": 2, "view": "summary" }),
        )
        .await
        .map_err(|error| format!("{error:?}"))?;
        let first_rows = rows_of(&first)?;
        let boundary = row_key(first_rows.last().ok_or("first page is empty")?)?;
        assert_eq!(boundary.schedule_revision, 1);
        let cursor = first["page"]["next_cursor"]
            .as_str()
            .ok_or("first page should continue")?
            .to_string();

        let parsed_id = parse_schedule_id(&schedule_id).map_err(|error| error.message)?;
        service
            .update(&parsed_id, new_session_target_update())
            .await
            .map_err(|error| error.to_string())?;

        let (after_cursor, pages) = read_all_pages(&service, &schedule_id, 2, Some(cursor)).await?;
        let next = after_cursor.first().ok_or("nothing after the cursor")?;
        let next_key = row_key(next)?;
        assert_eq!(
            next_key.due_at_ms, boundary.due_at_ms,
            "the next page starts at the cursor's own instant"
        );
        assert_eq!(
            next_key.schedule_revision, 2,
            "with the re-planned row: {next}"
        );

        // No skip, no repeat: exactly the unbounded listing after the cursor.
        let mut expected = Vec::new();
        for row in all_rows_in_key_order(&service, &schedule_id).await? {
            if row_key(&row)? > boundary {
                expected.push(row);
            }
        }
        assert_eq!(ids_of(&after_cursor), ids_of(&expected));
        let last = pages.last().ok_or("no pages")?;
        assert!(!last.1, "only the last page has has_more false: {pages:?}");
        assert!(
            pages.iter().rev().skip(1).all(|(_, has_more)| *has_more),
            "{pages:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn limit_one_pages_walk_every_revision_at_a_shared_instant() -> Result<(), String> {
        // Three revisions planned at the same two instants: a cursor page
        // whose own instant holds more dropped rows than its first read must
        // widen the read instead of ending early or skipping.
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let schedule_id = create_for_bounded_reads(&service, 2).await?;
        let parsed_id = parse_schedule_id(&schedule_id).map_err(|error| error.message)?;
        for _ in 0..2 {
            service
                .update(&parsed_id, new_session_target_update())
                .await
                .map_err(|error| error.to_string())?;
        }
        let everything = all_rows_in_key_order(&service, &schedule_id).await?;
        assert_eq!(everything.len(), 6, "two instants under three revisions");

        let (paged, pages) = read_all_pages(&service, &schedule_id, 1, None).await?;
        assert_eq!(ids_of(&paged), ids_of(&everything));
        assert_eq!(
            pages,
            vec![
                (1, true),
                (1, true),
                (1, true),
                (1, true),
                (1, true),
                (1, false)
            ]
        );
        Ok(())
    }

    #[tokio::test]
    async fn page_sizes_default_to_50_cap_at_200_and_end_exactly() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let schedule_id = create_for_bounded_reads(&service, 120).await?;
        for (mut args, returned, has_more) in [
            (json!({}), 50, true),
            (json!({ "view": "summary" }), 50, true),
            (json!({ "limit": 200 }), 120, false),
            (json!({ "limit": 120 }), 120, false),
            (json!({ "limit": 119 }), 119, true),
        ] {
            args["schedule_id"] = json!(schedule_id);
            let reply = read_occurrences(&service, args.clone())
                .await
                .map_err(|error| format!("{error:?}"))?;
            assert_eq!(rows_of(&reply)?.len(), returned, "{args}");
            assert_eq!(
                reply["page"]["returned"].as_u64(),
                Some(returned as u64),
                "{args}"
            );
            assert_eq!(
                reply["page"]["has_more"].as_bool(),
                Some(has_more),
                "{args}"
            );
            assert_eq!(
                reply["page"]["next_cursor"].is_string(),
                has_more,
                "a cursor exactly when more rows follow: {args}"
            );
        }
        Ok(())
    }

    #[test]
    fn summary_receipts_drop_detail_and_payload() {
        let mut receipt = DeliveryReceipt::new(
            crate::OccurrenceId::new(),
            1,
            crate::DeliveryReceiptStage::Completed,
        );
        receipt.detail = Some("delivery detail text".into());
        receipt.correlation_id = Some("correlation-1".into());
        let summary = receipt_summary(&receipt);
        assert!(summary.get("detail").is_none());
        assert!(summary.get("correlation_id").is_none());
        assert!(summary.get("runtime_outcome").is_none());
        assert_eq!(summary["stage"], "completed");
        assert_eq!(summary["attempt"], 1);
        assert!(
            summary["materialized_session_id"].is_null(),
            "an unknown runtime session reads as null"
        );
    }

    #[test]
    fn page_cursor_round_trips_and_orders_by_due_revision_ordinal() {
        let key = OccurrencePageKey {
            due_at_ms: 1_792_941_300_000,
            schedule_revision: 3,
            occurrence_ordinal: 78,
        };
        let cursor = key.encode();
        assert_eq!(OccurrencePageKey::decode(&cursor).ok(), Some(key));
        assert!(
            !cursor.contains('.') && !cursor.contains("1792941300000"),
            "the cursor is opaque: {cursor}"
        );
        let superseding = OccurrencePageKey {
            schedule_revision: 4,
            occurrence_ordinal: 79,
            ..key
        };
        assert!(
            superseding > key,
            "a later revision at the same instant sorts after"
        );
        let later = OccurrencePageKey {
            due_at_ms: key.due_at_ms + 1,
            schedule_revision: 1,
            occurrence_ordinal: 1,
        };
        assert!(later > superseding, "due time decides first");
        let unrepresentable = OccurrencePageKey {
            due_at_ms: i64::MAX,
            schedule_revision: 1,
            occurrence_ordinal: 1,
        };
        assert!(
            OccurrencePageKey::decode(&unrepresentable.encode()).is_err(),
            "a cursor instant chrono cannot represent is refused"
        );
        // "c1" + hex of "1.2", "1.2.3.4" and "a.2.3"; then broken hex.
        for bad in [
            "",
            "c1",
            "c1312e32",
            "c1312e322e332e34",
            "c1612e322e33",
            "c1z",
            "c1zz",
            "1.2.3",
        ] {
            assert!(OccurrencePageKey::decode(bad).is_err(), "{bad:?} decoded");
        }
    }

    /// Only malformed options are refused: a zero, negative or non-integer
    /// limit, a cursor no occurrence page wrote (a schedule listing's cursor
    /// included), bad due bounds, an occurrence id that is not one, and an
    /// unknown view. A limit over the maximum returns 200 rows instead
    /// (`a_limit_over_the_maximum_returns_a_page_of_200`).
    #[tokio::test]
    async fn malformed_bounded_options_are_refused() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let schedule_id = create_for_bounded_reads(&service, 2).await?;
        // A schedule listing's cursor names a schedule, not an occurrence.
        create_for_bounded_reads(&service, 1).await?;
        let listed = call_tool(&service, "meerkat_schedule_list", json!({ "limit": 1 })).await?;
        let schedule_cursor = listed["page"]["next_cursor"]
            .as_str()
            .ok_or("the schedule listing continues")?
            .to_string();
        let cases = [
            json!({ "limit": 0 }),
            json!({ "limit": -1 }),
            json!({ "limit": 2.5 }),
            json!({ "limit": "ten" }),
            json!({ "cursor": "c1zz" }),
            json!({ "limit": 2, "cursor": "not-a-cursor" }),
            json!({ "cursor": schedule_cursor }),
            json!({ "due_after_utc": "yesterday" }),
            json!({
                "due_after_utc": "2026-10-26T00:00:00Z",
                "due_before_utc": "2026-10-25T00:00:00Z",
            }),
            json!({ "occurrence_id": "not-a-uuid" }),
            json!({ "view": "everything" }),
        ];
        for mut case in cases {
            case["schedule_id"] = json!(schedule_id);
            match read_occurrences(&service, case.clone()).await {
                Err(error) => assert_eq!(error.code, INVALID_ARGUMENTS, "{case}: {error:?}"),
                Ok(reply) => return Err(format!("{case} was accepted: {reply}")),
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn schedule_list_describes_and_omits_deleted_schedules() -> Result<(), String> {
        let list_tool = schedule_tools_list()
            .into_iter()
            .find(|tool| tool["name"] == "meerkat_schedule_list")
            .ok_or("list tool")?;
        let description = list_tool["description"].as_str().ok_or("description")?;
        assert!(description.contains("deleted schedules are not listed"));

        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let kept = create_for_bounded_reads(&service, 1).await?;
        let deleted = create_for_bounded_reads(&service, 1).await?;
        handle_schedule_tools_call(
            &service,
            "meerkat_schedule_delete",
            &json!({ "schedule_id": deleted }),
        )
        .await
        .map_err(|error| format!("{error:?}"))?;

        let listed = handle_schedule_tools_call(&service, "meerkat_schedule_list", &json!({}))
            .await
            .map_err(|error| format!("{error:?}"))?;
        let ids: Vec<&str> = listed["schedules"]
            .as_array()
            .ok_or("schedules array")?
            .iter()
            .filter_map(|schedule| schedule["schedule_id"].as_str())
            .collect();
        assert!(ids.contains(&kept.as_str()));
        assert!(!ids.contains(&deleted.as_str()));
        Ok(())
    }

    // --- bounded schedule replies --------------------------------------------

    fn prompt_target(prompt: &str) -> TargetBinding {
        TargetBinding::session(SessionTargetBinding::ExactSession {
            session_id: SessionId::new(),
            action: ScheduledSessionAction::Prompt {
                prompt: ContentInput::from(prompt),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        })
    }

    /// `schedule_request()` with a session prompt target of `prompt`.
    fn prompt_schedule_request(prompt: &str) -> CreateScheduleRequest {
        CreateScheduleRequest {
            target: prompt_target(prompt),
            ..schedule_request()
        }
    }

    async fn call_tool(
        service: &ScheduleService,
        name: &str,
        arguments: Value,
    ) -> Result<Value, String> {
        handle_schedule_tools_call(service, name, &arguments)
            .await
            .map_err(|error| format!("{name}: {error:?}"))
    }

    /// The schedule ids of one `meerkat_schedule_list` page, in order.
    fn listed_ids(reply: &Value) -> Result<Vec<String>, String> {
        reply["schedules"]
            .as_array()
            .ok_or_else(|| format!("reply has no schedules array: {reply}"))?
            .iter()
            .map(|row| {
                row["schedule_id"]
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| format!("row has no schedule_id: {row}"))
            })
            .collect()
    }

    /// A listed schedule is a bounded summary: what it is, when it fires,
    /// what it targets and the head of its action text. The persistence
    /// shape the list used to return carried the prompt twice (the target,
    /// and the machine state's escaped target key) and the superseded acks
    /// of every revision twice; for this 4,000-character prompt revised
    /// twice that row was over 8 KB.
    #[tokio::test]
    async fn schedule_list_rows_are_bounded_summaries() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let prompt = "p".repeat(4_000);
        let schedule = service
            .create(prompt_schedule_request(&prompt))
            .await
            .map_err(|error| error.to_string())?;
        for revision in 1..=2 {
            service
                .update(
                    &schedule.schedule_id,
                    UpdateScheduleRequest {
                        target: Some(prompt_target(&format!("{prompt}{revision}"))),
                        ..UpdateScheduleRequest::default()
                    },
                )
                .await
                .map_err(|error| error.to_string())?;
        }
        let revised = service
            .get(&schedule.schedule_id)
            .await
            .map_err(|error| error.to_string())?;
        assert!(
            !revised.superseded_ack_ids.is_empty(),
            "the revisions superseded planned occurrences"
        );

        let listed = call_tool(&service, "meerkat_schedule_list", json!({})).await?;
        let rows = listed["schedules"].as_array().ok_or("schedules array")?;
        assert_eq!(rows.len(), 1, "{listed}");
        let row = &rows[0];
        for dropped in [
            "machine_state",
            "superseded_ack_ids",
            "next_occurrence_ordinal",
            "planning_cursor_utc",
            "misfire_policy",
        ] {
            assert!(
                row.get(dropped).is_none(),
                "a summary keeps {dropped}: {row}"
            );
        }
        assert!(
            row["target"].get("action").is_none(),
            "the action stays out of a summary: {row}"
        );
        assert_eq!(row["target"]["target_kind"], "session");
        assert_eq!(row["target"]["type"], "exact_session");
        assert!(row["target"]["session_id"].is_string(), "{row}");
        assert_eq!(row["schedule_id"], json!(schedule.schedule_id));
        assert_eq!(row["name"], "heartbeat");
        assert_eq!(row["phase"], "active");
        assert_eq!(row["revision"], 3);
        assert_eq!(row["trigger"]["type"], "interval");
        let head = row["action_head"].as_str().ok_or("action_head")?;
        assert!(head.starts_with("ppp"), "{head}");
        assert!(head.chars().count() < 200, "the head is bounded: {head}");
        assert_eq!(row["action_chars"], 4_001);
        let row_bytes = row.to_string().len();
        assert!(
            row_bytes < 1_024,
            "a summary row is bounded: {row_bytes} bytes"
        );
        Ok(())
    }

    /// Sixty schedules list as a page of 50 and a page of 10 in creation
    /// order (creation time, then schedule id), each schedule once; the
    /// second page continues from the first page's opaque cursor.
    #[tokio::test]
    async fn schedule_list_pages_in_creation_order_with_an_opaque_cursor() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let mut created = Vec::new();
        for _ in 0..60 {
            let schedule = service
                .create(bounded_read_request(interval_trigger(60), 1))
                .await
                .map_err(|error| error.to_string())?;
            created.push((schedule.config.created_at_utc, schedule.schedule_id));
        }
        created.sort();
        let expected: Vec<String> = created.iter().map(|(_, id)| id.to_string()).collect();

        let first = call_tool(&service, "meerkat_schedule_list", json!({})).await?;
        let first_ids = listed_ids(&first)?;
        assert_eq!(first_ids.len(), 50, "the default page");
        assert_eq!(first["page"]["returned"].as_u64(), Some(50), "{first}");
        assert_eq!(first["page"]["has_more"].as_bool(), Some(true), "{first}");
        let cursor = first["page"]["next_cursor"]
            .as_str()
            .ok_or("the first page continues")?
            .to_string();
        assert!(
            first_ids.iter().all(|id| !cursor.contains(id.as_str())),
            "the cursor is opaque: {cursor}"
        );

        let second = call_tool(
            &service,
            "meerkat_schedule_list",
            json!({ "cursor": cursor }),
        )
        .await?;
        let second_ids = listed_ids(&second)?;
        assert_eq!(second_ids.len(), 10);
        assert_eq!(second["page"]["returned"].as_u64(), Some(10), "{second}");
        assert_eq!(
            second["page"]["has_more"].as_bool(),
            Some(false),
            "{second}"
        );
        assert!(second["page"]["next_cursor"].is_null(), "{second}");

        let mut paged = first_ids;
        paged.extend(second_ids);
        assert_eq!(paged, expected, "every schedule once, in creation order");

        let small = call_tool(&service, "meerkat_schedule_list", json!({ "limit": 7 })).await?;
        assert_eq!(listed_ids(&small)?, expected[..7].to_vec());
        assert_eq!(small["page"]["has_more"].as_bool(), Some(true), "{small}");
        Ok(())
    }

    /// `phase` and `target_id` list only the matching schedules, before the
    /// page cut: a page holds only matches and its cursor continues them.
    #[tokio::test]
    async fn schedule_list_filters_by_phase_and_target_before_paging() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let mut created = Vec::new();
        for index in 0..4 {
            let schedule = service
                .create(prompt_schedule_request(&format!("prompt {index}")))
                .await
                .map_err(|error| error.to_string())?;
            created.push(schedule);
        }
        service
            .pause(&created[1].schedule_id)
            .await
            .map_err(|error| error.to_string())?;
        let all = call_tool(&service, "meerkat_schedule_list", json!({})).await?;
        let rows = all["schedules"].as_array().ok_or("schedules array")?;
        let session_of = |id: &ScheduleId| -> Result<String, String> {
            rows.iter()
                .find(|row| row["schedule_id"] == json!(id))
                .and_then(|row| row["target"]["session_id"].as_str())
                .map(str::to_string)
                .ok_or_else(|| format!("no session id for {id}"))
        };

        let paused = call_tool(
            &service,
            "meerkat_schedule_list",
            json!({ "phase": "paused" }),
        )
        .await?;
        assert_eq!(
            listed_ids(&paused)?,
            vec![created[1].schedule_id.to_string()]
        );

        let session = session_of(&created[2].schedule_id)?;
        let one = call_tool(
            &service,
            "meerkat_schedule_list",
            json!({ "target_id": session }),
        )
        .await?;
        assert_eq!(listed_ids(&one)?, vec![created[2].schedule_id.to_string()]);
        let none = call_tool(
            &service,
            "meerkat_schedule_list",
            json!({ "target_id": session, "phase": "paused" }),
        )
        .await?;
        assert!(listed_ids(&none)?.is_empty(), "{none}");

        let mut expected: Vec<_> = created
            .iter()
            .filter(|schedule| schedule.schedule_id != created[1].schedule_id)
            .map(|schedule| {
                (
                    schedule.config.created_at_utc,
                    schedule.schedule_id.to_string(),
                )
            })
            .collect();
        expected.sort();
        let expected: Vec<String> = expected.into_iter().map(|(_, id)| id).collect();
        let first = call_tool(
            &service,
            "meerkat_schedule_list",
            json!({ "phase": "active", "limit": 2 }),
        )
        .await?;
        assert_eq!(first["page"]["has_more"].as_bool(), Some(true), "{first}");
        let cursor = first["page"]["next_cursor"]
            .as_str()
            .ok_or("cursor")?
            .to_string();
        let second = call_tool(
            &service,
            "meerkat_schedule_list",
            json!({ "phase": "active", "limit": 2, "cursor": cursor }),
        )
        .await?;
        assert_eq!(
            second["page"]["has_more"].as_bool(),
            Some(false),
            "{second}"
        );
        let mut paged = listed_ids(&first)?;
        paged.extend(listed_ids(&second)?);
        assert_eq!(
            paged, expected,
            "the active schedules, each once, in creation order"
        );

        for case in [
            json!({ "phase": "deleted" }),
            json!({ "phase": "sleeping" }),
            json!({ "target_id": "" }),
            json!({ "target_id": 7 }),
        ] {
            match handle_schedule_tools_call(&service, "meerkat_schedule_list", &case).await {
                Err(error) => assert_eq!(error.code, INVALID_ARGUMENTS, "{case}: {error:?}"),
                Ok(reply) => return Err(format!("{case} was accepted: {reply}")),
            }
        }
        Ok(())
    }

    /// The schedule ids `meerkat_schedule_list` lists for `target_id`, in
    /// order.
    async fn listed_by_target(
        service: &ScheduleService,
        target_id: &str,
    ) -> Result<Vec<String>, String> {
        let reply = call_tool(
            service,
            "meerkat_schedule_list",
            json!({ "target_id": target_id, "limit": 200 }),
        )
        .await?;
        listed_ids(&reply)
    }

    /// `target_id` is matched exactly once its surrounding whitespace is
    /// trimmed: the id with spaces, a tab or a newline around it lists the
    /// schedule naming it; a part of the id, the id extended, or the id with
    /// whitespace inside lists nothing; and a `target_id` that is only
    /// whitespace is refused as an empty one is.
    #[tokio::test]
    async fn schedule_list_target_id_is_matched_exactly_after_trimming() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let schedule = service
            .create(prompt_schedule_request("named"))
            .await
            .map_err(|error| error.to_string())?;
        service
            .create(prompt_schedule_request("other"))
            .await
            .map_err(|error| error.to_string())?;
        let session = target_session(&schedule)?;
        let expected = vec![schedule.schedule_id.to_string()];
        for padded in [
            format!("  {session}"),
            format!("{session}\t"),
            format!("\n{session} "),
        ] {
            assert_eq!(
                listed_by_target(&service, &padded).await?,
                expected,
                "{padded:?}"
            );
        }
        let (head, tail) = session.split_at(session.len() / 2);
        for near in [
            head.to_string(),
            format!("{session}0"),
            format!("{head} {tail}"),
        ] {
            assert!(
                listed_by_target(&service, &near).await?.is_empty(),
                "{near:?} is not the id"
            );
        }
        for blank in [" ", "\t\n"] {
            let case = json!({ "target_id": blank });
            match handle_schedule_tools_call(&service, "meerkat_schedule_list", &case).await {
                Err(error) => assert_eq!(error.code, INVALID_ARGUMENTS, "{case}: {error:?}"),
                Ok(reply) => return Err(format!("{case} was accepted: {reply}")),
            }
        }
        Ok(())
    }

    /// `target_id` lists exactly the schedules whose summary shows that id:
    /// each id a summary keeps (a session, an identity, a mob, a member, a
    /// source member, a flow, a host runnable) lists every schedule showing
    /// it, and no schedule is listed by an id its summary does not show. A
    /// mob member's own `current_session` schedule targets the member's
    /// identity form (`mob_member:` and its JSON key): its whole identity
    /// lists it, its mob id and member id do not.
    #[tokio::test]
    async fn schedule_list_target_id_matches_every_id_a_summary_shows() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        service
            .create(prompt_schedule_request("session"))
            .await
            .map_err(|error| error.to_string())?;
        // The identity form the facade mints for member `agent-a` of mob
        // `team` (`mob_member_schedule_identity`).
        let member_identity = r#"mob_member:{"schema":"meerkat.schedule.mob_member_identity.v2","mob_id":"team","member":"agent-a"}"#;
        let prompt = json!({ "type": "prompt", "prompt": "check in" });
        for target in [
            json!({
                "target_kind": "identity",
                "type": "resumable_identity",
                "identity": "domain:security",
                "action": prompt,
            }),
            json!({
                "target_kind": "identity",
                "type": "resumable_identity",
                "identity": member_identity,
                "action": prompt,
            }),
            json!({
                "target_kind": "mob",
                "type": "flow",
                "mob_id": "ops",
                "flow_id": "nightly",
                "params": {},
            }),
            json!({
                "target_kind": "mob",
                "type": "fork_helper",
                "mob_id": "ops",
                "source_member_id": "planner-1",
                "member_id": "helper-2",
                "prompt": "fork a helper",
            }),
            json!({ "target_kind": "host_runnable", "runnable": "nightly-report" }),
        ] {
            let mut args =
                serde_json::to_value(schedule_request()).map_err(|error| error.to_string())?;
            args["target"] = target;
            call_tool(&service, "meerkat_schedule_create", args).await?;
        }
        call_tool(
            &service,
            "meerkat_schedule_create",
            spawn_helper_create_args(None),
        )
        .await?;

        let all = call_tool(&service, "meerkat_schedule_list", json!({ "limit": 200 })).await?;
        let rows = all["schedules"].as_array().ok_or("schedules array")?;
        let mut shown: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut keys = BTreeSet::new();
        for row in rows {
            let schedule_id = row["schedule_id"].as_str().ok_or("schedule id")?;
            let target = row["target"].as_object().ok_or("summary target")?;
            for (key, value) in target {
                keys.insert(key.clone());
                if key == "target_kind" || key == "type" {
                    continue;
                }
                let id = value
                    .as_str()
                    .ok_or_else(|| format!("{key} is not an id: {row}"))?;
                shown
                    .entry(id.to_string())
                    .or_default()
                    .insert(schedule_id.to_string());
            }
        }
        assert_eq!(
            keys,
            [
                "target_kind",
                "type",
                "session_id",
                "identity",
                "mob_id",
                "flow_id",
                "source_member_id",
                "member_id",
                "runnable",
            ]
            .into_iter()
            .map(str::to_string)
            .collect::<BTreeSet<_>>(),
            "the summaries show every kind of id these targets name"
        );
        for (id, schedules) in &shown {
            let listed: BTreeSet<String> =
                listed_by_target(&service, id).await?.into_iter().collect();
            assert_eq!(&listed, schedules, "target_id {id}");
        }

        let member_schedule = shown
            .get(member_identity)
            .ok_or("the member's identity is shown")?;
        assert_eq!(member_schedule.len(), 1);
        for part in ["team", "agent-a"] {
            assert!(
                listed_by_target(&service, part).await?.is_empty(),
                "{part} is not the identity the member's schedule targets"
            );
        }
        Ok(())
    }

    /// The fields the `target_id` filter compares are the id fields a
    /// summary keeps: the summary's list after its two kind fields, so
    /// neither kind field is compared.
    #[test]
    fn the_target_id_fields_are_the_summary_id_fields() {
        assert_eq!(&SUMMARY_TARGET_KEYS[..2], ["target_kind", "type"]);
        assert_eq!(TARGET_ID_KEYS, &SUMMARY_TARGET_KEYS[2..]);
        assert!(
            TARGET_ID_KEYS
                .iter()
                .all(|key| !matches!(*key, "target_kind" | "type")),
            "{TARGET_ID_KEYS:?}"
        );
    }

    /// Malformed page options are refused as invalid arguments, never
    /// ignored: a zero, negative or non-integer limit, and a cursor this
    /// listing did not write. A limit over the maximum returns 200 rows
    /// instead (`a_limit_over_the_maximum_returns_a_page_of_200`).
    #[tokio::test]
    async fn schedule_list_refuses_malformed_page_options() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let schedule_id = create_for_bounded_reads(&service, 2).await?;
        // A valid occurrences cursor names an occurrence, not a schedule.
        let occurrences =
            read_occurrences(&service, json!({ "schedule_id": schedule_id, "limit": 1 }))
                .await
                .map_err(|error| format!("{error:?}"))?;
        let occurrence_cursor = occurrences["page"]["next_cursor"]
            .as_str()
            .ok_or("the occurrences page continues")?
            .to_string();
        for case in [
            json!({ "limit": 0 }),
            json!({ "limit": -1 }),
            json!({ "limit": 2.5 }),
            json!({ "limit": "ten" }),
            json!({ "cursor": "x" }),
            json!({ "cursor": 7 }),
            json!({ "cursor": occurrence_cursor }),
        ] {
            match handle_schedule_tools_call(&service, "meerkat_schedule_list", &case).await {
                Err(error) => assert_eq!(error.code, INVALID_ARGUMENTS, "{case}: {error:?}"),
                Ok(reply) => return Err(format!("{case} was accepted: {reply}")),
            }
        }
        Ok(())
    }

    /// Every schedule tool that returns one schedule returns it in the
    /// public shape of `schedule/get`: the full target with its prompt once,
    /// and no machine state, which repeated the target and the trigger as
    /// escaped keys.
    #[tokio::test]
    async fn schedule_get_and_mutations_return_detail_without_machine_state() -> Result<(), String>
    {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let first_prompt = "first detail prompt ".repeat(30);
        let second_prompt = "second detail prompt ".repeat(30);
        let request = serde_json::to_value(prompt_schedule_request(&first_prompt))
            .map_err(|error| error.to_string())?;
        let created = call_tool(&service, "meerkat_schedule_create", request).await?;
        let schedule_id = created["schedule_id"]
            .as_str()
            .ok_or("create returns schedule_id")?
            .to_string();
        let by_id = json!({ "schedule_id": schedule_id });
        let mut update = serde_json::to_value(UpdateScheduleRequest {
            target: Some(prompt_target(&second_prompt)),
            ..UpdateScheduleRequest::default()
        })
        .map_err(|error| error.to_string())?;
        update["schedule_id"] = json!(schedule_id);

        let replies = [
            ("create", first_prompt.as_str(), created),
            (
                "get",
                first_prompt.as_str(),
                call_tool(&service, "meerkat_schedule_get", by_id.clone()).await?,
            ),
            (
                "update",
                second_prompt.as_str(),
                call_tool(&service, "meerkat_schedule_update", update).await?,
            ),
            (
                "pause",
                second_prompt.as_str(),
                call_tool(&service, "meerkat_schedule_pause", by_id.clone()).await?,
            ),
            (
                "resume",
                second_prompt.as_str(),
                call_tool(&service, "meerkat_schedule_resume", by_id.clone()).await?,
            ),
            (
                "delete",
                second_prompt.as_str(),
                call_tool(&service, "meerkat_schedule_delete", by_id).await?,
            ),
        ];
        for (tool, prompt, reply) in &replies {
            assert!(
                reply.get("machine_state").is_none(),
                "the {tool} reply carries machine state: {reply}"
            );
            assert_eq!(reply["schedule_id"], json!(schedule_id), "{tool}");
            assert_eq!(
                reply["target"]["action"]["prompt"],
                json!(prompt),
                "{tool}: the full target"
            );
            assert_eq!(
                reply.to_string().matches(prompt).count(),
                1,
                "{tool}: the prompt once"
            );
            assert!(reply["next_occurrence_ordinal"].is_u64(), "{tool}: {reply}");
            assert!(
                reply["planning_horizon_days"].is_u64(),
                "{tool}: the flattened configuration: {reply}"
            );
        }
        assert_eq!(replies[3].2["phase"], "paused");
        assert_eq!(replies[4].2["phase"], "active");
        assert_eq!(replies[5].2["phase"], "deleted");
        Ok(())
    }

    /// `args` with the option that asks a tool that writes a schedule for
    /// the whole schedule: for a test that reads the stored target or name
    /// out of the answer of an agent's write, which answers a receipt
    /// otherwise.
    fn asking_for_the_whole(args: &Value) -> Value {
        let mut args = args.clone();
        args["answer"] = json!("full");
        args
    }

    /// One call through the schedule tool dispatcher an agent calls: the
    /// answer as JSON and its size in bytes as the model receives it.
    async fn dispatched(
        dispatcher: &ScheduleToolDispatcher,
        name: &str,
        arguments: &Value,
    ) -> Result<(Value, usize), String> {
        let raw =
            RawValue::from_string(arguments.to_string()).map_err(|error| error.to_string())?;
        let outcome = dispatcher
            .dispatch(tool_call("receipt-call", name, raw.as_ref()))
            .await
            .map_err(|error| format!("{name}: {error:?}"))?;
        let text = outcome.result.text_content();
        let value = serde_json::from_str(&text).map_err(|error| format!("{name}: {error}"))?;
        Ok((value, text.len()))
    }

    /// The members of a receipt of a schedule write, and no other.
    const RECEIPT_MEMBERS: [&str; 5] = [
        "changed",
        "next_occurrence_ordinal",
        "phase",
        "revision",
        "schedule_id",
    ];

    /// The members of the receipt of a write that stated a target: a create,
    /// and an update that set one.
    const TARGET_RECEIPT_MEMBERS: [&str; 6] = [
        "changed",
        "next_occurrence_ordinal",
        "phase",
        "revision",
        "schedule_id",
        "target",
    ];

    /// The members the receipt of `name` holds in rows whose update sets the
    /// target.
    fn receipt_members(name: &str) -> &'static [&'static str] {
        match name {
            "meerkat_schedule_create" | "meerkat_schedule_update" => &TARGET_RECEIPT_MEMBERS,
            _ => &RECEIPT_MEMBERS,
        }
    }

    /// The names of an answer's members, sorted.
    fn members(answer: &Value) -> Vec<String> {
        let mut names: Vec<String> = answer
            .as_object()
            .map(|object| object.keys().cloned().collect())
            .unwrap_or_default();
        names.sort();
        names
    }

    /// A SCHEDULE MUTATION ANSWERS A SHORT RECEIPT, NOT THE SCHEDULE.
    /// Through the dispatcher an agent calls, a schedule with a
    /// 4,000-character prompt is created, given another prompt as long,
    /// paused, resumed and deleted. Every one of those calls answers a
    /// receipt: the schedule's id, its phase and revision after the write,
    /// what the write changed, and the ordinal its next occurrence gets, flat,
    /// under the names the whole schedule gives the same facts. A write that
    /// stated a target (the create, and the update, which sets one) also
    /// answers where the schedule is aimed as it is stored: the target's
    /// kind and ids, exactly the `target` of the schedule's row in
    /// `meerkat_schedule_list`, and nothing of its action. It never answers
    /// the schedule: no trigger, no policy, no prompt, and the answer stays
    /// under a fixed size however long the action is. The whole schedule is
    /// one `meerkat_schedule_get` away.
    #[tokio::test]
    async fn a_schedule_mutation_answers_a_short_receipt_and_not_the_schedule() -> Result<(), String>
    {
        /// The most bytes a receipt's answer takes.
        const RECEIPT_BYTES: usize = 512;

        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let dispatcher = ScheduleToolDispatcher::new(service);
        let first_prompt = "first receipt prompt ".repeat(200);
        let second_prompt = "second receipt prompt ".repeat(200);
        let create = serde_json::to_value(prompt_schedule_request(&first_prompt))
            .map_err(|error| error.to_string())?;
        let mut update = serde_json::to_value(UpdateScheduleRequest {
            target: Some(prompt_target(&second_prompt)),
            ..UpdateScheduleRequest::default()
        })
        .map_err(|error| error.to_string())?;

        let mut schedule_id: Option<String> = None;
        let mut last_revision = 0;
        let calls = [
            ("meerkat_schedule_create", "created", "active"),
            ("meerkat_schedule_update", "updated", "active"),
            ("meerkat_schedule_pause", "paused", "paused"),
            ("meerkat_schedule_resume", "resumed", "active"),
            ("meerkat_schedule_delete", "deleted", "deleted"),
        ];
        for (name, kind, phase) in calls {
            let arguments = match (name, &schedule_id) {
                ("meerkat_schedule_create", _) => create.clone(),
                ("meerkat_schedule_update", Some(id)) => {
                    update["schedule_id"] = json!(id);
                    update.clone()
                }
                (_, Some(id)) => json!({ "schedule_id": id }),
                (_, None) => return Err(format!("{name}: no schedule yet")),
            };
            let (receipt, bytes) = dispatched(&dispatcher, name, &arguments).await?;
            for whole in ["trigger", "misfire_policy", "planning_horizon_days"] {
                assert!(
                    receipt.get(whole).is_none(),
                    "{name} answers the schedule's {whole}, not a receipt: {bytes} bytes"
                );
            }
            assert_eq!(
                members(&receipt),
                receipt_members(name),
                "{name}: a receipt's members and no other: {receipt}"
            );
            if receipt_members(name).contains(&"target") {
                let (listed, _) =
                    dispatched(&dispatcher, "meerkat_schedule_list", &json!({})).await?;
                let row_target = listed["schedules"]
                    .as_array()
                    .and_then(|rows| {
                        rows.iter()
                            .find(|row| row["schedule_id"] == receipt["schedule_id"])
                    })
                    .map(|row| row["target"].clone())
                    .ok_or_else(|| format!("{name}: the schedule's row: {listed}"))?;
                assert!(
                    row_target["target_kind"].is_string(),
                    "{name}: the row names its target's kind: {row_target}"
                );
                assert_eq!(
                    receipt["target"], row_target,
                    "{name}: the receipt's target is the schedule's row target"
                );
                assert!(
                    receipt["target"].get("action").is_none(),
                    "{name}: the receipt's target carries no action: {receipt}"
                );
            }
            assert!(
                bytes <= RECEIPT_BYTES,
                "{name}: the receipt takes {bytes} bytes, more than {RECEIPT_BYTES}: {receipt}"
            );
            assert!(
                !receipt.to_string().contains("receipt prompt"),
                "{name}: the receipt repeats the action's text: {receipt}"
            );
            let id = receipt["schedule_id"]
                .as_str()
                .ok_or_else(|| format!("{name}: the receipt's schedule_id: {receipt}"))?
                .to_string();
            assert_eq!(schedule_id.get_or_insert_with(|| id.clone()), &id, "{name}");
            let revision = receipt["revision"]
                .as_u64()
                .ok_or_else(|| format!("{name}: the receipt's revision: {receipt}"))?;
            // An update moves the revision; of the other writes this asks
            // only that it never goes back, and reads it against the
            // schedule at the end.
            assert!(
                if kind == "updated" {
                    revision > last_revision
                } else {
                    revision >= last_revision
                },
                "{name}: the revision after the write: {receipt}"
            );
            last_revision = revision;
            assert_eq!(receipt["phase"], phase, "{name}: {receipt}");
            assert_eq!(
                receipt["changed"]["kind"], kind,
                "{name}: what the write changed: {receipt}"
            );
            if kind == "updated" {
                assert_eq!(
                    receipt["changed"]["fields"],
                    json!(["target"]),
                    "an update names the fields it changed: {receipt}"
                );
            }
            assert!(
                receipt["next_occurrence_ordinal"].is_u64(),
                "{name}: the ordinal the next occurrence gets: {receipt}"
            );
        }

        // The whole schedule is one read away, as it was.
        let id = schedule_id.ok_or("the schedule's id")?;
        let (read, read_bytes) = dispatched(
            &dispatcher,
            "meerkat_schedule_get",
            &json!({ "schedule_id": id }),
        )
        .await?;
        assert_eq!(read["schedule_id"], json!(id));
        assert_eq!(read["revision"], json!(last_revision));
        assert_eq!(read["phase"], "deleted");
        assert_eq!(read["target"]["action"]["prompt"], json!(second_prompt));
        assert!(
            read_bytes > 4 * RECEIPT_BYTES,
            "the schedule itself is large: {read_bytes} bytes"
        );
        Ok(())
    }

    /// A RECEIPT NAMES THE STORED TARGET ONLY FOR A WRITE THAT STATED ONE.
    /// An update that sets a name and no target answers the receipt without
    /// a target; an update that sets the target answers the target the
    /// schedule holds after it, by its kind and ids.
    #[tokio::test]
    async fn a_receipt_names_the_stored_target_only_for_a_write_that_stated_one()
    -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let dispatcher = ScheduleToolDispatcher::new(service.clone());
        let create = serde_json::to_value(prompt_schedule_request("a first prompt"))
            .map_err(|error| error.to_string())?;
        let (created, _) = dispatched(&dispatcher, "meerkat_schedule_create", &create).await?;
        let id = created["schedule_id"]
            .as_str()
            .ok_or_else(|| format!("the created schedule's id: {created}"))?
            .to_string();
        let stored = service
            .list()
            .await
            .map_err(|error| error.to_string())?
            .into_iter()
            .next()
            .ok_or("the stored schedule")?;
        let stored_target =
            serde_json::to_value(&stored.target).map_err(|error| error.to_string())?;
        assert_eq!(
            created["target"]["target_kind"], stored_target["target_kind"],
            "the create's receipt names the kind of the stored target: {created}"
        );
        assert_eq!(
            Value::Object(summary_target(&stored_target)),
            created["target"],
            "the create's receipt carries the stored target's kind and ids"
        );

        let (renamed, _) = dispatched(
            &dispatcher,
            "meerkat_schedule_update",
            &json!({ "schedule_id": id, "name": "renamed" }),
        )
        .await?;
        assert_eq!(
            members(&renamed),
            RECEIPT_MEMBERS,
            "an update that sets no target answers no target: {renamed}"
        );

        let mut retarget = serde_json::to_value(UpdateScheduleRequest {
            target: Some(prompt_target("a second prompt")),
            ..UpdateScheduleRequest::default()
        })
        .map_err(|error| error.to_string())?;
        retarget["schedule_id"] = json!(id);
        let (retargeted, _) = dispatched(&dispatcher, "meerkat_schedule_update", &retarget).await?;
        assert_eq!(
            members(&retargeted),
            TARGET_RECEIPT_MEMBERS,
            "an update that sets the target answers it: {retargeted}"
        );
        assert!(
            !retargeted.to_string().contains("a second prompt"),
            "the receipt's target carries no action text: {retargeted}"
        );
        Ok(())
    }

    /// WHICH WRITES MOVE A SCHEDULE'S REVISION, as the description of
    /// `meerkat_schedule_update` states it. Through the dispatcher an agent
    /// calls: an update of the name, the description, the labels or the
    /// planning horizon keeps the revision, and so do an update that sets the
    /// trigger, the target and the three policies to what the schedule
    /// holds, a pause and a resume. An update that changes the trigger, the
    /// target or one of the three policies moves it up by one, each of them,
    /// and so do an update that sets an expiry and one that names another
    /// overdue choice; an update of what a wake reads keeps it.
    #[tokio::test]
    async fn an_update_moves_the_revision_only_when_it_changes_the_trigger_the_target_a_policy_the_expiry_or_the_overdue_choice()
    -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let dispatcher = ScheduleToolDispatcher::new(service);
        let request = prompt_schedule_request("revision row");
        let create = serde_json::to_value(&request).map_err(|error| error.to_string())?;
        let (created, _) = dispatched(&dispatcher, "meerkat_schedule_create", &create).await?;
        let id = created["schedule_id"].clone();
        let revision_of = |answer: &Value| {
            answer["revision"]
                .as_u64()
                .ok_or_else(|| format!("the answer names no revision: {answer}"))
        };
        let update = |request: UpdateScheduleRequest| -> Result<Value, String> {
            let mut arguments = serde_json::to_value(request).map_err(|error| error.to_string())?;
            arguments["schedule_id"] = id.clone();
            Ok(arguments)
        };
        let by_id = json!({ "schedule_id": id });
        let mut revision = revision_of(&created)?;

        let keeping = [
            (
                "a rename",
                "meerkat_schedule_update",
                update(UpdateScheduleRequest {
                    name: Some("renamed".into()),
                    ..UpdateScheduleRequest::default()
                })?,
            ),
            (
                "another description",
                "meerkat_schedule_update",
                update(UpdateScheduleRequest {
                    description: Some("described again".into()),
                    ..UpdateScheduleRequest::default()
                })?,
            ),
            (
                "other labels",
                "meerkat_schedule_update",
                update(UpdateScheduleRequest {
                    labels: Some(BTreeMap::from([("team".to_string(), "a".to_string())])),
                    ..UpdateScheduleRequest::default()
                })?,
            ),
            (
                "another planning horizon",
                "meerkat_schedule_update",
                update(UpdateScheduleRequest {
                    planning_horizon_days: Some(3),
                    planning_horizon_occurrences: Some(4),
                    ..UpdateScheduleRequest::default()
                })?,
            ),
            (
                "the trigger, the target and the policies the schedule holds",
                "meerkat_schedule_update",
                update(UpdateScheduleRequest {
                    trigger: Some(request.trigger.clone()),
                    target: Some(request.target.clone()),
                    misfire_policy: Some(request.misfire_policy.clone()),
                    overlap_policy: Some(request.overlap_policy.clone()),
                    missing_target_policy: Some(request.missing_target_policy.clone()),
                    ..UpdateScheduleRequest::default()
                })?,
            ),
            ("a pause", "meerkat_schedule_pause", by_id.clone()),
            ("a resume", "meerkat_schedule_resume", by_id.clone()),
        ];
        for (what, name, arguments) in keeping {
            let (receipt, _) = dispatched(&dispatcher, name, &arguments).await?;
            assert_eq!(
                revision_of(&receipt)?,
                revision,
                "{what} keeps the revision: {receipt}"
            );
        }

        let moving = [
            (
                "another trigger",
                UpdateScheduleRequest {
                    trigger: Some(interval_trigger(120)),
                    ..UpdateScheduleRequest::default()
                },
            ),
            (
                "another target",
                UpdateScheduleRequest {
                    target: Some(prompt_target("another revision row")),
                    ..UpdateScheduleRequest::default()
                },
            ),
            (
                "another misfire policy",
                UpdateScheduleRequest {
                    misfire_policy: Some(MisfirePolicy::CatchUpWithin { window_seconds: 60 }),
                    ..UpdateScheduleRequest::default()
                },
            ),
            (
                "another overlap policy",
                UpdateScheduleRequest {
                    overlap_policy: Some(OverlapPolicy::AllowConcurrent),
                    ..UpdateScheduleRequest::default()
                },
            ),
            (
                "another missing target policy",
                UpdateScheduleRequest {
                    missing_target_policy: Some(MissingTargetPolicy::Skip),
                    ..UpdateScheduleRequest::default()
                },
            ),
        ];
        for (what, request) in moving {
            let (receipt, _) =
                dispatched(&dispatcher, "meerkat_schedule_update", &update(request)?).await?;
            revision += 1;
            assert_eq!(
                revision_of(&receipt)?,
                revision,
                "{what} moves the revision up by one: {receipt}"
            );
        }

        // The members beside the released request, as the description names
        // them: an expiry and another overdue choice move the revision, each
        // by one (the misfire policy catches up since the row above), and
        // what a wake reads keeps it.
        let stated = |member: &str, value: Value| {
            let mut arguments = by_id.clone();
            arguments[member] = value;
            arguments
        };
        for (what, arguments) in [
            (
                "an expiry",
                stated("expires_at_utc", json!("2099-01-01T00:00:00Z")),
            ),
            (
                "another overdue choice",
                stated("overdue", json!("latest_only")),
            ),
        ] {
            let (receipt, _) =
                dispatched(&dispatcher, "meerkat_schedule_update", &arguments).await?;
            revision += 1;
            assert_eq!(
                revision_of(&receipt)?,
                revision,
                "{what} moves the revision up by one: {receipt}"
            );
        }
        let (receipt, _) = dispatched(
            &dispatcher,
            "meerkat_schedule_update",
            &stated(
                "read_at_wake",
                json!([{ "kind": "file", "path": "notes.md" }]),
            ),
        )
        .await?;
        assert_eq!(
            revision_of(&receipt)?,
            revision,
            "what a wake reads keeps the revision: {receipt}"
        );
        Ok(())
    }

    /// The five writes of one schedule, in order, with the arguments each
    /// takes once the schedule's id is known: create, an update of the
    /// target, pause, resume, delete.
    fn five_writes(
        first_prompt: &str,
        second_prompt: &str,
    ) -> Result<Vec<(&'static str, Value)>, String> {
        let create = serde_json::to_value(prompt_schedule_request(first_prompt))
            .map_err(|error| error.to_string())?;
        let update = serde_json::to_value(UpdateScheduleRequest {
            target: Some(prompt_target(second_prompt)),
            ..UpdateScheduleRequest::default()
        })
        .map_err(|error| error.to_string())?;
        Ok(vec![
            ("meerkat_schedule_create", create),
            ("meerkat_schedule_update", update),
            ("meerkat_schedule_pause", json!({})),
            ("meerkat_schedule_resume", json!({})),
            ("meerkat_schedule_delete", json!({})),
        ])
    }

    /// AN AGENT'S WRITE ASKED FOR THE WHOLE SCHEDULE ANSWERS WHAT THE READ
    /// ANSWERS. Through the dispatcher an agent calls, each of the five
    /// writes with `answer: "full"` answers the whole schedule: byte for
    /// byte what `meerkat_schedule_get` answers right after it. An `answer`
    /// that is neither word is refused and nothing is written.
    #[tokio::test]
    async fn a_schedule_mutation_asked_for_the_whole_answers_what_the_read_answers()
    -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let dispatcher = ScheduleToolDispatcher::new(service.clone());
        let mut schedule_id: Option<String> = None;
        for (name, mut arguments) in five_writes("first whole prompt", "second whole prompt")? {
            if let Some(id) = &schedule_id {
                arguments["schedule_id"] = json!(id);
            }
            arguments["answer"] = json!("full");
            let (whole, _) = dispatched(&dispatcher, name, &arguments).await?;
            let id = whole["schedule_id"]
                .as_str()
                .ok_or_else(|| format!("{name}: the whole schedule's id: {whole}"))?
                .to_string();
            assert!(
                whole["target"]["action"]["prompt"].is_string(),
                "{name}: the whole schedule carries its target: {whole}"
            );
            let (read, _) = dispatched(
                &dispatcher,
                "meerkat_schedule_get",
                &json!({ "schedule_id": id }),
            )
            .await?;
            assert_eq!(
                whole.to_string(),
                read.to_string(),
                "{name}: the whole answer is byte for byte the read's"
            );
            schedule_id = Some(id);
        }

        let other = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let other_dispatcher = ScheduleToolDispatcher::new(other.clone());
        let mut unknown = serde_json::to_value(prompt_schedule_request("an unknown answer"))
            .map_err(|error| error.to_string())?;
        unknown["answer"] = json!("brief");
        let refused = dispatched(&other_dispatcher, "meerkat_schedule_create", &unknown)
            .await
            .err()
            .ok_or("an unknown answer is refused")?;
        assert!(refused.contains("answer must be"), "{refused}");
        assert!(
            other
                .list()
                .await
                .map_err(|error| error.to_string())?
                .is_empty(),
            "a refused answer writes nothing"
        );
        Ok(())
    }

    /// A HOST'S DIRECT CALL ANSWERS THE WHOLE SCHEDULE UNLESS IT ASKS FOR
    /// THE RECEIPT. `handle_schedule_tools_call` is the call behind
    /// `schedule/call`, `POST /schedule/call` and the MCP server's schedule
    /// tools. A write that names no answer answers there what it always
    /// answered: the whole schedule, byte for byte the read's. With
    /// `answer: "receipt"` it answers the receipt, and each member the
    /// receipt shares with the whole schedule holds the same value.
    #[tokio::test]
    async fn a_direct_schedule_call_answers_the_whole_schedule_unless_it_asks_for_the_receipt()
    -> Result<(), String> {
        for asked in [None, Some("receipt"), Some("full")] {
            let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
            let mut schedule_id: Option<String> = None;
            for (name, mut arguments) in five_writes("first direct prompt", "second direct prompt")?
            {
                if let Some(id) = &schedule_id {
                    arguments["schedule_id"] = json!(id);
                }
                if let Some(asked) = asked {
                    arguments["answer"] = json!(asked);
                }
                let answer = call_tool(&service, name, arguments).await?;
                let id = answer["schedule_id"]
                    .as_str()
                    .ok_or_else(|| format!("{name} ({asked:?}): the schedule's id: {answer}"))?
                    .to_string();
                let read = call_tool(
                    &service,
                    "meerkat_schedule_get",
                    json!({ "schedule_id": id }),
                )
                .await?;
                if asked == Some("receipt") {
                    assert_eq!(
                        members(&answer),
                        receipt_members(name),
                        "{name}: asked for the receipt, a direct call answers it: {answer}"
                    );
                    for shared in [
                        "schedule_id",
                        "phase",
                        "revision",
                        "next_occurrence_ordinal",
                    ] {
                        assert_eq!(
                            answer[shared], read[shared],
                            "{name}: the receipt's {shared} is the schedule's"
                        );
                    }
                } else {
                    assert_eq!(
                        answer.to_string(),
                        read.to_string(),
                        "{name} ({asked:?}): a direct call answers the whole schedule, as released"
                    );
                }
                schedule_id = Some(id);
            }
        }
        Ok(())
    }

    /// A summary heads each target kind's action text: a session prompt (cut
    /// at 160 characters), a helper's prompt and an event's type. A host
    /// runnable carries params and has no action text; neither its params
    /// nor a helper's options reach the summary.
    #[tokio::test]
    async fn schedule_list_heads_each_target_kinds_action_text() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        service
            .create(CreateScheduleRequest {
                name: Some("long-prompt".into()),
                ..prompt_schedule_request(&"h".repeat(300))
            })
            .await
            .map_err(|error| error.to_string())?;
        service
            .create(CreateScheduleRequest {
                name: Some("event".into()),
                target: TargetBinding::session(SessionTargetBinding::ExactSession {
                    session_id: SessionId::new(),
                    action: ScheduledSessionAction::Event {
                        event_type: "nightly.check".into(),
                        payload: json!({ "window": "24h" }),
                        render_metadata: None,
                    },
                }),
                ..schedule_request()
            })
            .await
            .map_err(|error| error.to_string())?;
        call_tool(
            &service,
            "meerkat_schedule_create",
            spawn_helper_create_args(None),
        )
        .await?;
        let mut host =
            serde_json::to_value(schedule_request()).map_err(|error| error.to_string())?;
        host["name"] = json!("host");
        host["target"] = json!({
            "target_kind": "host_runnable",
            "runnable": "nightly-report",
            "params": { "window": "24h" },
        });
        call_tool(&service, "meerkat_schedule_create", host).await?;

        let listed = call_tool(&service, "meerkat_schedule_list", json!({})).await?;
        let rows = listed["schedules"].as_array().ok_or("schedules array")?;
        let row = |name: &str| {
            rows.iter()
                .find(|row| row["name"] == name)
                .ok_or_else(|| format!("no {name} row: {listed}"))
        };
        let long = row("long-prompt")?;
        assert_eq!(
            long["action_head"],
            json!(format!("{}...", "h".repeat(160)))
        );
        assert_eq!(long["action_chars"], 300);
        let event = row("event")?;
        assert_eq!(event["action_head"], "nightly.check");
        assert_eq!(event["action_chars"], 13);
        assert!(event["target"].get("action").is_none(), "{event}");
        let helper = row("gated-helper")?;
        assert_eq!(helper["action_head"], "do scheduled work");
        assert_eq!(helper["action_chars"], 17);
        assert_eq!(
            helper["target"],
            json!({
                "target_kind": "mob",
                "type": "spawn_helper",
                "mob_id": "ops",
                "member_id": "helper-1",
            })
        );
        let host = row("host")?;
        assert!(
            host.get("action_head").is_none() && host.get("action_chars").is_none(),
            "{host}"
        );
        assert_eq!(
            host["target"],
            json!({ "target_kind": "host_runnable", "runnable": "nightly-report" })
        );
        Ok(())
    }

    /// A host's filter applies before the order, the cursor and the page cut:
    /// with every third of 30 schedules left out, pages of 7 are full (7, 7,
    /// 6), the cursor continues over admitted schedules only, nothing left out
    /// is listed, and the rows are the tool's own. Malformed options are
    /// refused as the tool refuses them.
    #[tokio::test]
    async fn schedule_list_where_filters_before_the_page_cut() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let mut created = Vec::new();
        for _ in 0..30 {
            let schedule = service
                .create(bounded_read_request(interval_trigger(60), 1))
                .await
                .map_err(|error| error.to_string())?;
            created.push((schedule.config.created_at_utc, schedule.schedule_id));
        }
        created.sort();
        let hidden: BTreeSet<ScheduleId> = created
            .iter()
            .step_by(3)
            .map(|(_, id)| id.clone())
            .collect();
        let expected: Vec<String> = created
            .iter()
            .filter(|(_, id)| !hidden.contains(id))
            .map(|(_, id)| id.to_string())
            .collect();
        assert_eq!(expected.len(), 20);
        let keep = |schedule: &Schedule| !hidden.contains(&schedule.schedule_id);
        let list = |args: Value| {
            let service = service.clone();
            let keep = &keep;
            async move {
                let raw = RawValue::from_string(args.to_string())
                    .map_err(|error| ToolError::execution_failed(error.to_string()))?;
                let outcome = dispatch_schedule_list_where(
                    &service,
                    ToolCallView {
                        id: "call-1",
                        name: "meerkat_schedule_list",
                        args: &raw,
                    },
                    keep,
                )
                .await?;
                serde_json::from_str::<Value>(&outcome.result.text_content())
                    .map_err(|error| ToolError::execution_failed(error.to_string()))
            }
        };

        let unfiltered =
            call_tool(&service, "meerkat_schedule_list", json!({ "limit": 200 })).await?;
        let core_rows: Vec<Value> = unfiltered["schedules"]
            .as_array()
            .ok_or("schedules")?
            .iter()
            .filter(|row| expected.iter().any(|id| row["schedule_id"] == json!(id)))
            .cloned()
            .collect();

        let mut paged = Vec::new();
        let mut rows = Vec::new();
        let mut sizes = Vec::new();
        let mut cursor: Option<String> = None;
        // Bounded: a cursor that never ends the walk fails here, not by timeout.
        let mut finished = false;
        for _ in 0..10 {
            let mut args = json!({ "limit": 7 });
            if let Some(cursor) = &cursor {
                args["cursor"] = json!(cursor);
            }
            let page = list(args).await.map_err(|error| error.to_string())?;
            let ids = listed_ids(&page)?;
            sizes.push(ids.len());
            paged.extend(ids);
            rows.extend(page["schedules"].as_array().ok_or("schedules")?.clone());
            match page["page"]["next_cursor"].as_str() {
                Some(next) => {
                    assert_eq!(page["page"]["has_more"].as_bool(), Some(true), "{page}");
                    cursor = Some(next.to_string());
                }
                None => {
                    assert_eq!(page["page"]["has_more"].as_bool(), Some(false), "{page}");
                    finished = true;
                    break;
                }
            }
        }
        assert!(finished, "the page walk ends within 10 pages: {sizes:?}");
        assert_eq!(sizes, vec![7, 7, 6], "full pages over admitted schedules");
        assert_eq!(paged, expected, "each admitted schedule once, in order");
        assert_eq!(rows, core_rows, "the rows are the tool's own summaries");

        let default_page = list(json!({})).await.map_err(|error| error.to_string())?;
        assert_eq!(listed_ids(&default_page)?.len(), 20, "default page");
        for args in [
            json!({ "limit": 0 }),
            json!({ "limit": -1 }),
            json!({ "cursor": "not-a-cursor" }),
        ] {
            let refused = list(args.clone()).await.expect_err("refused");
            assert!(
                matches!(refused, ToolError::InvalidArguments { .. }),
                "{args}: {refused:?}"
            );
        }
        Ok(())
    }

    /// One `meerkat_schedule_list` page through `dispatch_schedule_list_where`
    /// with the host filter `keep`.
    async fn list_where(
        service: &ScheduleService,
        keep: &(dyn Fn(&Schedule) -> bool + Send + Sync),
        args: Value,
    ) -> Result<Value, String> {
        let raw = RawValue::from_string(args.to_string()).map_err(|error| error.to_string())?;
        let outcome = dispatch_schedule_list_where(
            service,
            ToolCallView {
                id: "call-1",
                name: "meerkat_schedule_list",
                args: &raw,
            },
            keep,
        )
        .await
        .map_err(|error| format!("{args}: {error:?}"))?;
        serde_json::from_str::<Value>(&outcome.result.text_content())
            .map_err(|error| error.to_string())
    }

    /// The session a session-targeted schedule's target names.
    fn target_session(schedule: &Schedule) -> Result<String, String> {
        let target = serde_json::to_value(&schedule.target).map_err(|error| error.to_string())?;
        target["session_id"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| format!("the target names no session: {target}"))
    }

    /// `phase` and `target_id` apply after a host's filter, and the page cut
    /// after every filter: no filter of the call lists a schedule the host
    /// hides, whatever it names, and a page holds as many of the schedules
    /// every filter admits as its limit allows, its cursor continuing over
    /// those only. Of five schedules in creation order the second and fourth
    /// are paused, and the host hides the third (active) and the fourth
    /// (paused).
    #[tokio::test]
    async fn schedule_list_filters_never_list_what_a_host_filter_hides() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let mut created = Vec::new();
        for index in 0..5 {
            let schedule = service
                .create(prompt_schedule_request(&format!("prompt {index}")))
                .await
                .map_err(|error| error.to_string())?;
            let session = target_session(&schedule)?;
            created.push((
                schedule.config.created_at_utc,
                schedule.schedule_id,
                session,
            ));
        }
        created.sort();
        let id = |index: usize| created[index].1.to_string();
        let session = |index: usize| created[index].2.clone();
        for index in [1, 3] {
            service
                .pause(&created[index].1)
                .await
                .map_err(|error| error.to_string())?;
        }
        let hidden: BTreeSet<ScheduleId> = [2, 3].iter().map(|&i| created[i].1.clone()).collect();
        let keep = |schedule: &Schedule| !hidden.contains(&schedule.schedule_id);

        for args in [
            json!({ "target_id": session(2) }),
            json!({ "target_id": session(3) }),
            json!({ "target_id": session(3), "phase": "paused" }),
            json!({ "target_id": session(2), "phase": "active" }),
        ] {
            let page = list_where(&service, &keep, args.clone()).await?;
            assert!(listed_ids(&page)?.is_empty(), "{args}: {page}");
            assert_eq!(page["page"]["has_more"].as_bool(), Some(false), "{args}");
        }
        let paused = list_where(&service, &keep, json!({ "phase": "paused" })).await?;
        assert_eq!(listed_ids(&paused)?, vec![id(1)], "{paused}");
        let named = list_where(&service, &keep, json!({ "target_id": session(4) })).await?;
        assert_eq!(listed_ids(&named)?, vec![id(4)], "{named}");

        // The active schedules the host keeps are the first and the fifth: a
        // cut before any filter would leave the hidden third or the paused
        // second on a page, or short pages.
        let both = list_where(&service, &keep, json!({ "phase": "active", "limit": 2 })).await?;
        assert_eq!(listed_ids(&both)?, vec![id(0), id(4)], "{both}");
        assert_eq!(both["page"]["has_more"].as_bool(), Some(false), "{both}");
        let first = list_where(&service, &keep, json!({ "phase": "active", "limit": 1 })).await?;
        assert_eq!(listed_ids(&first)?, vec![id(0)], "{first}");
        assert_eq!(first["page"]["has_more"].as_bool(), Some(true), "{first}");
        let cursor = first["page"]["next_cursor"]
            .as_str()
            .ok_or("a page with more names its cursor")?;
        let second = list_where(
            &service,
            &keep,
            json!({ "phase": "active", "limit": 1, "cursor": cursor }),
        )
        .await?;
        assert_eq!(listed_ids(&second)?, vec![id(4)], "{second}");
        assert_eq!(
            second["page"]["has_more"].as_bool(),
            Some(false),
            "{second}"
        );
        Ok(())
    }

    /// The serialized UTF-8 bytes one `meerkat_schedule_list` row can take,
    /// derived from the summary's own bounds: fixed fields (ids, phase,
    /// revision, two timestamps, action_chars and the keys) in 512 bytes; a
    /// name and an action head of at most `SUMMARY_NAME_CHARS` and
    /// `ACTION_HEAD_CHARS` characters plus "...", each character at most 6
    /// bytes once JSON-escaped (a control character is `\u00XX`); a trigger
    /// of at most `SUMMARY_TRIGGER_BYTES`, or the named fallback (its type,
    /// `trigger_chars` and a timezone cut like an id), whichever is larger;
    /// and every `SUMMARY_TARGET_KEYS` key with an id of at most
    /// `SUMMARY_ID_CHARS` characters plus "...".
    const SUMMARY_ROW_MAX_BYTES: usize = 512
        + 6 * (SUMMARY_NAME_CHARS + 3)
        + 6 * (ACTION_HEAD_CHARS + 3)
        + NAMED_TRIGGER_MAX_BYTES
        + SUMMARY_TARGET_KEYS.len() * (24 + 6 * (SUMMARY_ID_CHARS + 3));
    /// The trigger term of the bound.
    const NAMED_TRIGGER_MAX_BYTES: usize = {
        let named = 96 + 6 * (SUMMARY_ID_CHARS + 3);
        if named > SUMMARY_TRIGGER_BYTES {
            named
        } else {
            SUMMARY_TRIGGER_BYTES
        }
    };
    // The bound is at most 17 KiB a row.
    const _: () = assert!(SUMMARY_ROW_MAX_BYTES <= 17 * 1024);

    /// Every summary row stays within `SUMMARY_ROW_MAX_BYTES` whatever its
    /// schedule carries: a long name and a 40 KB prompt of characters JSON
    /// escapes to 6 bytes, the longest target ids of each target kind, a
    /// calendar trigger with 10,000 values, and a large superseded-ack set.
    /// So a page of `limit` rows stays within `limit` times the bound.
    #[tokio::test]
    async fn a_schedule_summary_row_has_a_byte_bound() -> Result<(), String> {
        let worst = "\u{1}".repeat(40_000);
        let long_id = "\u{1}".repeat(5_000);
        let prompt = || ScheduledSessionAction::Prompt {
            prompt: ContentInput::from(worst.clone()),
            system_prompt: None,
            render_metadata: None,
            skill_refs: Vec::new(),
            additional_instructions: Vec::new(),
        };
        let targets = [
            TargetBinding::session(SessionTargetBinding::ExactSession {
                session_id: SessionId::new(),
                action: prompt(),
            }),
            TargetBinding::Mob(Box::new(MobTargetBinding::Member {
                mob_id: long_id.clone(),
                member_id: long_id.clone(),
                action: ScheduledMobAction::Send {
                    content: ContentInput::from(worst.clone()),
                    render_metadata: None,
                },
            })),
        ];
        let trigger = TriggerSpec::Calendar(crate::CalendarTriggerSpec {
            timezone: "Europe/Stockholm".into(),
            minute: crate::CalendarFieldSpec::Values((0..10_000).map(|value| value % 60).collect()),
            hour: crate::CalendarFieldSpec::Any,
            day_of_month: crate::CalendarFieldSpec::Any,
            month: crate::CalendarFieldSpec::Any,
            day_of_week: crate::CalendarFieldSpec::Any,
            year: None,
        });
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let mut schedule = service
            .create(bounded_read_request(interval_trigger(60), 1))
            .await
            .map_err(|error| error.to_string())?;
        // A paused schedule's timezone is not validated: 50,000 characters.
        let long_timezone = TriggerSpec::Calendar(crate::CalendarTriggerSpec {
            timezone: "\u{1}".repeat(50_000),
            minute: crate::CalendarFieldSpec::Any,
            hour: crate::CalendarFieldSpec::Any,
            day_of_month: crate::CalendarFieldSpec::Any,
            month: crate::CalendarFieldSpec::Any,
            day_of_week: crate::CalendarFieldSpec::Any,
            year: None,
        });
        schedule.config.name = Some(worst.clone());
        schedule.superseded_ack_ids = (0..1_000).map(|_| OccurrenceId::new()).collect();
        for (target, trigger) in targets
            .iter()
            .flat_map(|target| [(target, &trigger), (target, &long_timezone)])
        {
            schedule.target = target.clone();
            schedule.trigger = trigger.clone();
            let row = schedule_summary(&schedule).map_err(|error| error.message)?;
            let bytes = row.to_string().len();
            assert!(
                bytes <= SUMMARY_ROW_MAX_BYTES,
                "a row is {bytes} bytes, over {SUMMARY_ROW_MAX_BYTES}: {}",
                row["target"]
            );
            assert!(row.get("superseded_ack_ids").is_none());
            assert!(row.get("machine_state").is_none());
        }
        Ok(())
    }

    /// A stored timezone is validated only when occurrences are planned, so
    /// a paused schedule can hold a 50,000-character one. Its summary cuts
    /// the timezone like an id: the row stays small.
    #[tokio::test]
    async fn an_oversized_trigger_summary_cuts_its_timezone() -> Result<(), String> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let mut schedule = service
            .create(bounded_read_request(interval_trigger(60), 1))
            .await
            .map_err(|error| error.to_string())?;
        schedule.trigger = TriggerSpec::Calendar(crate::CalendarTriggerSpec {
            timezone: "z".repeat(50_000),
            minute: crate::CalendarFieldSpec::Any,
            hour: crate::CalendarFieldSpec::Any,
            day_of_month: crate::CalendarFieldSpec::Any,
            month: crate::CalendarFieldSpec::Any,
            day_of_week: crate::CalendarFieldSpec::Any,
            year: None,
        });
        let row = schedule_summary(&schedule).map_err(|error| error.message)?;
        let timezone = row["trigger"]["timezone"].as_str().ok_or("timezone")?;
        assert!(
            timezone.starts_with("zzz") && timezone.chars().count() <= SUMMARY_ID_CHARS + 3,
            "{} characters",
            timezone.chars().count()
        );
        assert_eq!(row["trigger"]["type"], "calendar", "{row}");
        let bytes = row.to_string().len();
        assert!(bytes < 2_048, "the row is {bytes} bytes");
        Ok(())
    }

    /// A judge that answers one verdict and keeps what it was asked.
    struct RecordingJudge {
        verdict: crate::ScheduleWriteVerdict,
        asked: Mutex<Vec<(SessionId, TargetBinding)>>,
    }

    impl RecordingJudge {
        fn answering(verdict: crate::ScheduleWriteVerdict) -> Arc<Self> {
            Arc::new(Self {
                verdict,
                asked: Mutex::new(Vec::new()),
            })
        }

        fn asked(&self) -> Vec<(SessionId, TargetBinding)> {
            self.asked.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl crate::ScheduleWriteJudge for RecordingJudge {
        async fn judge_schedule_write(
            &self,
            writer_session: &SessionId,
            target: &TargetBinding,
        ) -> crate::ScheduleWriteVerdict {
            self.asked
                .lock()
                .unwrap()
                .push((writer_session.clone(), target.clone()));
            self.verdict
        }
    }

    /// A schedule service whose host judges writes with `verdict`, and the
    /// agent-facing tools over it.
    fn judged_tools(
        verdict: crate::ScheduleWriteVerdict,
    ) -> (ScheduleService, Arc<RecordingJudge>, ScheduleToolDispatcher) {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let judge = RecordingJudge::answering(verdict);
        service.attach_write_judge(judge.clone());
        let tools = ScheduleToolDispatcher::new(service.clone());
        (service, judge, tools)
    }

    /// The dispatch context of a tool call the turn of `session` makes.
    fn turn_of(session: &SessionId) -> meerkat_core::ToolDispatchContext {
        meerkat_core::ToolDispatchContext::default().with_runtime_identity(session.clone(), None)
    }

    /// One schedule tool call `name` with `args` under `context`.
    async fn judged_call(
        tools: &dyn AgentToolDispatcher,
        context: &meerkat_core::ToolDispatchContext,
        name: &str,
        args: Value,
    ) -> Result<Value, ToolError> {
        let raw = RawValue::from_string(args.to_string()).unwrap();
        let outcome = tools
            .dispatch_with_context(tool_call("judged", name, &raw), context)
            .await?;
        Ok(serde_json::from_str(&outcome.result.text_content()).unwrap())
    }

    fn is_not_a_peer(answer: &Result<Value, ToolError>) -> bool {
        matches!(
            answer,
            Err(ToolError::PolicyDenied { denial }) if denial.code == SCHEDULE_TARGET_NOT_A_PEER
        )
    }

    /// A create the turn of a session makes is put to the host's judge with
    /// that session and the target it writes: refused as a target that is
    /// not a peer when the judge finds it out of reach, as temporarily
    /// unavailable when the judge cannot read it, and stored only when the
    /// judge accepts it.
    #[tokio::test]
    async fn a_sessions_schedule_create_is_judged_on_the_target_it_writes() {
        let writer = SessionId::new();
        let request = serde_json::to_value(schedule_request()).unwrap();
        let written = schedule_request().target;

        let (service, judge, tools) = judged_tools(crate::ScheduleWriteVerdict::OutOfReach);
        let refused = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_create",
            request.clone(),
        )
        .await;
        assert!(is_not_a_peer(&refused), "{refused:?}");
        assert!(
            service.list().await.unwrap().is_empty(),
            "nothing is stored"
        );
        let asked = judge.asked();
        assert_eq!(asked.len(), 1, "the judge is asked once");
        assert_eq!(asked[0].0, writer, "with the session whose turn it is");
        assert_eq!(
            serde_json::to_value(&asked[0].1).unwrap()["target_kind"],
            serde_json::to_value(&written).unwrap()["target_kind"],
            "and the target the call writes"
        );

        let (service, _judge, tools) = judged_tools(crate::ScheduleWriteVerdict::Unavailable);
        let unread = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_create",
            request.clone(),
        )
        .await;
        assert!(
            matches!(&unread, Err(ToolError::Unavailable { .. })),
            "a reach that cannot be read is never read as in reach: {unread:?}"
        );
        assert!(
            service.list().await.unwrap().is_empty(),
            "nothing is stored"
        );

        let (service, _judge, tools) = judged_tools(crate::ScheduleWriteVerdict::Accepted);
        let created = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_create",
            request,
        )
        .await;
        assert!(created.is_ok(), "{created:?}");
        assert_eq!(service.list().await.unwrap().len(), 1);
    }

    /// An update that names no target is judged on the target the schedule
    /// holds; a refused update changes nothing; an update of an id no
    /// schedule holds is the tools' own refusal, and the judge is not asked.
    #[tokio::test]
    async fn an_update_that_names_no_target_is_judged_on_the_schedules_own() {
        let writer = SessionId::new();
        let (service, judge, tools) = judged_tools(crate::ScheduleWriteVerdict::OutOfReach);
        let stored = service.create(schedule_request()).await.unwrap();

        let refused = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_update",
            json!({ "schedule_id": stored.schedule_id, "name": "renamed" }),
        )
        .await;
        assert!(is_not_a_peer(&refused), "{refused:?}");
        let asked = judge.asked();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].1, stored.target, "the schedule's own target");
        assert_eq!(
            service.get(&stored.schedule_id).await.unwrap().config.name,
            stored.config.name,
            "the refused update changes nothing"
        );

        let absent = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_update",
            json!({ "schedule_id": ScheduleId::new(), "name": "renamed" }),
        )
        .await;
        assert!(
            absent.is_err() && !is_not_a_peer(&absent),
            "an id no schedule holds is the tools' own refusal: {absent:?}"
        );
        assert_eq!(judge.asked().len(), 1, "and the judge is not asked");

        service.delete(&stored.schedule_id).await.unwrap();
        let deleted = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_update",
            json!({ "schedule_id": stored.schedule_id, "name": "renamed" }),
        )
        .await;
        assert!(
            !is_not_a_peer(&deleted),
            "an update of a deleted schedule is the tools' own to answer: {deleted:?}"
        );
        assert_eq!(judge.asked().len(), 1, "and the judge is not asked");
    }

    /// An update whose `target` is JSON null names no target, as an update
    /// without the field does: it is judged on the target the schedule
    /// holds. An update whose `target` reads as no target at all is refused.
    /// Neither changes a schedule aimed out of the writer's reach, through
    /// the tools themselves or through the tools built for a session.
    #[tokio::test]
    async fn an_update_whose_target_is_null_or_does_not_read_changes_nothing_out_of_reach() {
        let writer = SessionId::new();
        let (service, judge, tools) = judged_tools(crate::ScheduleWriteVerdict::OutOfReach);
        let stored = service.create(schedule_request()).await.unwrap();
        let scoped = CurrentSessionScheduleToolDispatcher::new(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            writer.clone(),
        );
        let forms: [(
            &str,
            &dyn AgentToolDispatcher,
            meerkat_core::ToolDispatchContext,
        ); 2] = [
            ("the tools", &tools, turn_of(&writer)),
            (
                "the tools built for the session",
                &scoped,
                meerkat_core::ToolDispatchContext::default(),
            ),
        ];
        let cases: [(&str, Option<Value>, bool); 6] = [
            ("no target", None, true),
            ("a null target", Some(Value::Null), true),
            ("a number", Some(json!(7)), false),
            ("a string", Some(json!("someone")), false),
            ("a list", Some(json!([])), false),
            (
                "an object that is no target",
                Some(json!({ "target_kind": "nobody" })),
                false,
            ),
        ];
        for (form, dispatcher, context) in &forms {
            for (case, target, names_the_stored_one) in &cases {
                let mut args = json!({ "schedule_id": stored.schedule_id, "name": "renamed" });
                if let Some(target) = target {
                    args["target"] = target.clone();
                }
                let asked_before = judge.asked().len();
                let answer =
                    judged_call(*dispatcher, context, "meerkat_schedule_update", args).await;
                assert!(
                    answer.is_err(),
                    "{form}, {case}: the update is refused: {answer:?}"
                );
                assert_eq!(
                    service.get(&stored.schedule_id).await.unwrap(),
                    stored,
                    "{form}, {case}: the schedule is as it was"
                );
                let asked = judge.asked();
                if *names_the_stored_one {
                    assert!(is_not_a_peer(&answer), "{form}, {case}: {answer:?}");
                    assert_eq!(
                        asked.len(),
                        asked_before + 1,
                        "{form}, {case}: the judge is asked"
                    );
                    assert_eq!(
                        asked[asked_before],
                        (writer.clone(), stored.target.clone()),
                        "{form}, {case}: about the writer and the schedule's own target"
                    );
                } else {
                    assert!(
                        matches!(&answer, Err(ToolError::InvalidArguments { .. })),
                        "{form}, {case}: the tools' own refusal of the arguments: {answer:?}"
                    );
                    assert_eq!(
                        asked.len(),
                        asked_before,
                        "{form}, {case}: nothing readable to judge"
                    );
                }
            }
        }
    }

    /// Only a create or an update the turn of a session makes is judged: a
    /// call that belongs to no session's turn is the host's own, and the
    /// other verbs write no target. The resume of a schedule into another
    /// session asks the judge once, who the writer is: a member's resume
    /// is then taken whatever its reach, as before.
    #[tokio::test]
    async fn a_schedule_write_of_no_sessions_turn_is_not_judged() {
        let (service, judge, tools) = judged_tools(crate::ScheduleWriteVerdict::OutOfReach);
        let created = judged_call(
            &tools,
            &meerkat_core::ToolDispatchContext::default(),
            "meerkat_schedule_create",
            serde_json::to_value(schedule_request()).unwrap(),
        )
        .await
        .unwrap();
        let schedule_id = created["schedule_id"].clone();
        let mut asked_once = 0;
        for verb in [
            "meerkat_schedule_get",
            "meerkat_schedule_pause",
            "meerkat_schedule_resume",
            "meerkat_schedule_delete",
        ] {
            let answered = judged_call(
                &tools,
                &turn_of(&SessionId::new()),
                verb,
                json!({ "schedule_id": schedule_id }),
            )
            .await;
            assert!(answered.is_ok(), "{verb}: {answered:?}");
            if verb == "meerkat_schedule_resume" {
                asked_once = 1;
            }
            assert_eq!(
                judge.asked().len(),
                asked_once,
                "{verb}: only the resume asks, and only who the writer is"
            );
        }
        drop(service);
    }

    /// The reusable tool surface puts a session's create to the host's judge
    /// as the tools do: refused out of reach with nothing stored, and the
    /// host's own call is not judged.
    #[tokio::test]
    async fn the_tool_surface_puts_a_sessions_write_to_the_judge() {
        let writer = SessionId::new();
        let (service, judge, _tools) = judged_tools(crate::ScheduleWriteVerdict::OutOfReach);
        let surface = crate::ScheduleToolSurface::new(service.clone());
        let request = serde_json::to_value(schedule_request()).unwrap();

        let refused = judged_call(
            &surface,
            &turn_of(&writer),
            "meerkat_schedule_create",
            request.clone(),
        )
        .await;
        assert!(is_not_a_peer(&refused), "{refused:?}");
        assert!(
            service.list().await.unwrap().is_empty(),
            "nothing is stored"
        );
        assert_eq!(judge.asked().len(), 1, "the judge is asked");

        let hosts = judged_call(
            &surface,
            &meerkat_core::ToolDispatchContext::default(),
            "meerkat_schedule_create",
            request,
        )
        .await;
        assert!(hosts.is_ok(), "the host's own call: {hosts:?}");
        assert_eq!(judge.asked().len(), 1, "and is not judged");
    }

    /// The denial code of a session's schedule that would create a session.
    const SESSION_CREATION_NOT_ALLOWED: &str = "schedule_session_creation_not_allowed";

    /// A schedule request whose target is a session created on demand.
    fn session_creating_request() -> Value {
        let mut request = serde_json::to_value(schedule_request()).unwrap();
        request["target"] = json!({
            "target_kind": "session",
            "type": "materialize_on_demand_session",
            "create": { "model": "claude-sonnet-4-5" },
            "action": { "type": "prompt", "prompt": "Run the report." },
        });
        request
    }

    /// The refusals of the schedule write rules read as sentences: single
    /// spaces, no line break.
    #[test]
    fn the_schedule_write_refusals_read_as_sentences() {
        for refusal in [
            schedule_target_not_a_peer("meerkat_schedule_create"),
            schedule_session_creation_not_allowed("meerkat_schedule_create"),
            schedule_helper_creation_not_allowed("meerkat_schedule_create"),
            schedule_other_session_not_allowed("meerkat_schedule_create"),
        ] {
            assert!(
                matches!(
                    &refusal,
                    ToolError::PolicyDenied { denial }
                        if !denial.message.contains("  ") && !denial.message.contains('\n')
                ),
                "a policy denial in one run of text: {refusal:?}"
            );
        }
    }

    fn is_session_creation_refusal(answer: &Result<Value, ToolError>) -> bool {
        matches!(
            answer,
            Err(ToolError::PolicyDenied { denial }) if denial.code == SESSION_CREATION_NOT_ALLOWED
        )
    }

    /// A schedule whose target is a session created on demand is the host's
    /// to write. A session's turn that writes one is refused unless the
    /// dispatch carries the host's own statements about that session, which
    /// no call made here carries: through the tools themselves, with or
    /// without a judge that accepts the target, through the tools built for
    /// a session, and through the reusable tool surface. Nothing is stored.
    /// Words in the arguments state nothing. The host's own call, of no
    /// session's turn, writes one as before.
    #[tokio::test]
    async fn a_sessions_schedule_that_creates_a_session_is_refused() {
        let writer = SessionId::new();
        let unjudged = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let (judged, judge, judged_dispatcher) =
            judged_tools(crate::ScheduleWriteVerdict::Accepted);
        let plain = ScheduleToolDispatcher::new(unjudged.clone());
        let scoped = CurrentSessionScheduleToolDispatcher::new(
            Arc::new(ScheduleToolDispatcher::new(unjudged.clone())),
            writer.clone(),
        );
        let surface = crate::ScheduleToolSurface::new(unjudged.clone());
        let forms: [(
            &str,
            &dyn AgentToolDispatcher,
            meerkat_core::ToolDispatchContext,
        ); 4] = [
            ("the tools", &plain, turn_of(&writer)),
            (
                "the tools over a judge that accepts",
                &judged_dispatcher,
                turn_of(&writer),
            ),
            (
                "the tools built for the session",
                &scoped,
                meerkat_core::ToolDispatchContext::default(),
            ),
            ("the tool surface", &surface, turn_of(&writer)),
        ];
        for (form, dispatcher, context) in &forms {
            let answer = judged_call(
                *dispatcher,
                context,
                "meerkat_schedule_create",
                session_creating_request(),
            )
            .await;
            assert!(
                is_session_creation_refusal(&answer),
                "{form}: a session's schedule that creates a session is refused: {answer:?}"
            );
        }
        assert!(
            judge.asked().is_empty(),
            "refused before the judge is asked about it"
        );

        for stated in [
            json!({ "writer_build": "host_default" }),
            json!({ "host_default_build": true }),
            json!({ "allow_session_creation": true }),
        ] {
            let mut request = session_creating_request();
            for (key, value) in stated.as_object().unwrap() {
                request[key.as_str()] = value.clone();
            }
            let answer = judged_call(
                &plain,
                &turn_of(&writer),
                "meerkat_schedule_create",
                request,
            )
            .await;
            assert!(
                answer.is_err(),
                "words in the arguments state nothing: {stated}: {answer:?}"
            );
        }
        assert!(
            unjudged.list().await.unwrap().is_empty(),
            "nothing is stored"
        );
        assert!(judged.list().await.unwrap().is_empty(), "nothing is stored");

        let hosts = judged_call(
            &plain,
            &meerkat_core::ToolDispatchContext::default(),
            "meerkat_schedule_create",
            session_creating_request(),
        )
        .await;
        assert!(hosts.is_ok(), "the host's own call writes one: {hosts:?}");
        assert_eq!(unjudged.list().await.unwrap().len(), 1);
    }

    /// Every change a session's turn makes to a schedule whose target is a
    /// session created on demand is a write of one: an update of its name
    /// alone, an update of its prompt, an update that turns another
    /// schedule's target into that form, and the resume of a paused one are
    /// refused and change nothing. A read of it, and an update of a schedule
    /// with another target, are answered as before.
    #[tokio::test]
    async fn a_sessions_change_of_a_schedule_that_creates_a_session_is_refused() {
        let writer = SessionId::new();
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let tools = ScheduleToolDispatcher::new(service.clone());
        let hosts = meerkat_core::ToolDispatchContext::default();
        let created = judged_call(
            &tools,
            &hosts,
            "meerkat_schedule_create",
            session_creating_request(),
        )
        .await
        .unwrap();
        let creating = ScheduleId::parse(created["schedule_id"].as_str().unwrap()).unwrap();
        let ordinary = service.create(schedule_request_for(&writer)).await.unwrap();
        let stored = service.get(&creating).await.unwrap();

        let mut reprompted = session_creating_request()["target"].clone();
        reprompted["action"]["prompt"] = json!("Run another report.");
        for (case, args) in [
            (
                "its name alone",
                json!({ "schedule_id": creating, "name": "renamed" }),
            ),
            (
                "its prompt",
                json!({ "schedule_id": creating, "target": reprompted }),
            ),
        ] {
            let answer =
                judged_call(&tools, &turn_of(&writer), "meerkat_schedule_update", args).await;
            assert!(is_session_creation_refusal(&answer), "{case}: {answer:?}");
            assert_eq!(
                service.get(&creating).await.unwrap(),
                stored,
                "{case}: the schedule is as it was"
            );
        }
        let turned = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_update",
            json!({
                "schedule_id": ordinary.schedule_id,
                "target": session_creating_request()["target"],
            }),
        )
        .await;
        assert!(is_session_creation_refusal(&turned), "{turned:?}");
        assert_eq!(
            service.get(&ordinary.schedule_id).await.unwrap(),
            ordinary,
            "the other schedule is as it was"
        );

        let paused = service.pause(&creating).await.unwrap();
        let resumed = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_resume",
            json!({ "schedule_id": creating }),
        )
        .await;
        assert!(is_session_creation_refusal(&resumed), "{resumed:?}");
        assert_eq!(
            service.get(&creating).await.unwrap().phase,
            paused.phase,
            "the schedule stays paused"
        );

        let read = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_get",
            json!({ "schedule_id": creating }),
        )
        .await;
        assert!(read.is_ok(), "a read is answered as before: {read:?}");
        let renamed = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_update",
            json!({ "schedule_id": ordinary.schedule_id, "name": "renamed" }),
        )
        .await;
        assert!(
            renamed.is_ok(),
            "a schedule with another target is updated as before: {renamed:?}"
        );
    }

    /// A session can still stop a schedule that creates a session: its pause
    /// and its delete are taken as before, and so are its reads, with no
    /// statement about the writer and no allowance on the host. Only the
    /// calls that make such a schedule run, or change what it runs, are
    /// refused.
    #[tokio::test]
    async fn a_session_still_pauses_and_deletes_a_schedule_that_creates_a_session() {
        let writer = SessionId::new();
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let tools = ScheduleToolDispatcher::new(service.clone());
        let hosts = meerkat_core::ToolDispatchContext::default();
        let created = judged_call(
            &tools,
            &hosts,
            "meerkat_schedule_create",
            session_creating_request(),
        )
        .await
        .unwrap();
        let creating = ScheduleId::parse(created["schedule_id"].as_str().unwrap()).unwrap();
        let active = service.get(&creating).await.unwrap();

        for name in [
            "meerkat_schedule_get",
            "meerkat_schedule_occurrences",
            "meerkat_schedule_list",
        ] {
            let args = if name == "meerkat_schedule_list" {
                json!({})
            } else {
                json!({ "schedule_id": creating })
            };
            let read = judged_call(&tools, &turn_of(&writer), name, args).await;
            assert!(read.is_ok(), "{name} is answered as before: {read:?}");
        }
        assert_eq!(service.get(&creating).await.unwrap(), active);

        let paused = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_pause",
            json!({ "schedule_id": creating }),
        )
        .await;
        assert!(paused.is_ok(), "the pause is taken: {paused:?}");
        assert_ne!(
            service.get(&creating).await.unwrap().phase,
            active.phase,
            "the schedule is paused"
        );

        let deleted = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_delete",
            json!({ "schedule_id": creating }),
        )
        .await;
        assert!(deleted.is_ok(), "the delete is taken: {deleted:?}");
        assert!(
            service
                .list()
                .await
                .unwrap()
                .iter()
                .all(|schedule| schedule.schedule_id != creating || schedule.phase != active.phase),
            "the schedule no longer runs"
        );
    }

    /// A schedule whose target spawns or forks a helper, in one mob.
    fn helper_creating_request(kind: &str) -> Value {
        let mut request = serde_json::to_value(schedule_request()).unwrap();
        request["target"] = json!({
            "target_kind": "mob",
            "type": kind,
            "mob_id": "ops",
            "member_id": "helper-1",
            "prompt": "Do the scheduled work.",
        });
        if kind == "fork_helper" {
            request["target"]["source_member_id"] = json!("anna");
        }
        request
    }

    /// A schedule whose target spawns or forks a helper has the host create
    /// a helper at the fire, from the role the schedule names. A session's
    /// turn that writes one is refused unless the dispatch carries the
    /// host's statement that the writer holds the mob tools, which no call
    /// made here carries: by a create of either kind, by an update of one
    /// (its name alone included), by an update that turns another schedule
    /// into one, and by the resume of a paused one. Nothing is stored or
    /// changed. The host's own call, of no session's turn, writes one as
    /// before, and the session still reads, pauses and deletes it.
    #[tokio::test]
    async fn a_sessions_schedule_that_creates_a_helper_is_refused() {
        let writer = SessionId::new();
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let tools = ScheduleToolDispatcher::new(service.clone());
        for kind in ["spawn_helper", "fork_helper"] {
            let answer = judged_call(
                &tools,
                &turn_of(&writer),
                "meerkat_schedule_create",
                helper_creating_request(kind),
            )
            .await;
            assert!(is_session_creation_refusal(&answer), "{kind}: {answer:?}");
        }
        assert!(
            service.list().await.unwrap().is_empty(),
            "nothing is stored"
        );

        let hosts = meerkat_core::ToolDispatchContext::default();
        let created = judged_call(
            &tools,
            &hosts,
            "meerkat_schedule_create",
            helper_creating_request("spawn_helper"),
        )
        .await
        .expect("the host's own call writes one");
        let helper = ScheduleId::parse(created["schedule_id"].as_str().unwrap()).unwrap();
        let ordinary = service.create(schedule_request()).await.unwrap();
        let stored = service.get(&helper).await.unwrap();

        let renamed = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_update",
            json!({ "schedule_id": helper, "name": "renamed" }),
        )
        .await;
        assert!(is_session_creation_refusal(&renamed), "{renamed:?}");
        assert_eq!(service.get(&helper).await.unwrap(), stored);
        let turned = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_update",
            json!({
                "schedule_id": ordinary.schedule_id,
                "target": helper_creating_request("fork_helper")["target"],
            }),
        )
        .await;
        assert!(is_session_creation_refusal(&turned), "{turned:?}");
        assert_eq!(
            service.get(&ordinary.schedule_id).await.unwrap(),
            ordinary,
            "the other schedule is as it was"
        );

        let read = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_get",
            json!({ "schedule_id": helper }),
        )
        .await;
        assert!(read.is_ok(), "a read is answered as before: {read:?}");
        let paused = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_pause",
            json!({ "schedule_id": helper }),
        )
        .await;
        assert!(paused.is_ok(), "the pause is taken: {paused:?}");
        let resumed = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_resume",
            json!({ "schedule_id": helper }),
        )
        .await;
        assert!(is_session_creation_refusal(&resumed), "{resumed:?}");
        let deleted = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_delete",
            json!({ "schedule_id": helper }),
        )
        .await;
        assert!(deleted.is_ok(), "the delete is taken: {deleted:?}");
    }

    /// The tools built for a session name their session as the writer of a
    /// resume, as they do for a create and an update: a resume that reaches
    /// them with no session named is that session's and is judged, not
    /// passed on as the host's own call.
    #[tokio::test]
    async fn the_per_session_tools_name_their_session_as_the_writer_of_a_resume() {
        let writer = SessionId::new();
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let tools = ScheduleToolDispatcher::new(service.clone());
        let created = judged_call(
            &tools,
            &meerkat_core::ToolDispatchContext::default(),
            "meerkat_schedule_create",
            session_creating_request(),
        )
        .await
        .expect("the host's own call writes one");
        let id = ScheduleId::parse(created["schedule_id"].as_str().unwrap()).unwrap();
        let paused = service.pause(&id).await.unwrap();

        let scoped = CurrentSessionScheduleToolDispatcher::new(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            writer,
        );
        let resumed = judged_call(
            &scoped,
            &meerkat_core::ToolDispatchContext::default(),
            "meerkat_schedule_resume",
            json!({ "schedule_id": id }),
        )
        .await;
        assert!(is_session_creation_refusal(&resumed), "{resumed:?}");
        assert_eq!(
            service.get(&id).await.unwrap().phase,
            paused.phase,
            "the schedule stays paused"
        );
    }

    /// A session's schedule that spawns or forks a helper is taken when the
    /// dispatch carries the host's statement that the writer holds the mob
    /// tools, and on a host that allows it by name. The tools built for a
    /// session state it for that session's turn only, only when the
    /// composition that built them said so, and keep no statement that
    /// arrives with the call.
    #[tokio::test]
    async fn a_session_that_holds_the_mob_tools_schedules_a_helper() {
        let writer = SessionId::new();
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let tools = ScheduleToolDispatcher::new(service.clone());
        for kind in ["spawn_helper", "fork_helper"] {
            let refused = judged_call(
                &tools,
                &turn_of(&writer).with_mob_tools_held_stated(false),
                "meerkat_schedule_create",
                helper_creating_request(kind),
            )
            .await;
            assert!(is_session_creation_refusal(&refused), "{kind}: {refused:?}");
            let taken = judged_call(
                &tools,
                &turn_of(&writer).with_mob_tools_held_stated(true),
                "meerkat_schedule_create",
                helper_creating_request(kind),
            )
            .await;
            assert!(taken.is_ok(), "{kind}, the mob tools held: {taken:?}");
        }
        assert_eq!(service.list().await.unwrap().len(), 2);

        let silent = CurrentSessionScheduleToolDispatcher::new(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            writer.clone(),
        );
        let stating = CurrentSessionScheduleToolDispatcher::new(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            writer.clone(),
        )
        .with_mob_tools_held(true);
        let other = SessionId::new();
        for (case, dispatcher, context) in [
            (
                "tools whose composition said nothing",
                &silent,
                turn_of(&writer),
            ),
            (
                "a statement that arrives with the call",
                &silent,
                turn_of(&writer).with_mob_tools_held_stated(true),
            ),
            (
                "another session's turn through tools built for this one",
                &stating,
                turn_of(&other),
            ),
        ] {
            let answer = judged_call(
                dispatcher,
                &context,
                "meerkat_schedule_create",
                helper_creating_request("spawn_helper"),
            )
            .await;
            assert!(is_session_creation_refusal(&answer), "{case}: {answer:?}");
        }
        let taken = judged_call(
            &stating,
            &turn_of(&writer),
            "meerkat_schedule_create",
            helper_creating_request("spawn_helper"),
        )
        .await;
        assert!(
            taken.is_ok(),
            "the tools state it for their session's turn: {taken:?}"
        );
        assert_eq!(service.list().await.unwrap().len(), 3);

        service.allow_agent_session_creation(true);
        let allowed = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_create",
            helper_creating_request("fork_helper"),
        )
        .await;
        assert!(
            allowed.is_ok(),
            "a host that allows it by name: {allowed:?}"
        );
    }

    /// A session's schedule that creates a session is taken when the
    /// dispatch carries both of the host's statements about the writer: its
    /// build is the host's default build, and no live layer narrows its
    /// tools at this round. Either one missing, a live layer that narrows,
    /// and a reading that is unknown all leave it refused. The tools built
    /// for a session state the first for that session's turn only, and only
    /// when the composition that built them said so.
    #[tokio::test]
    async fn a_session_the_host_states_unrestricted_schedules_a_session() {
        let writer = SessionId::new();
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let tools = ScheduleToolDispatcher::new(service.clone());
        let default_build = || turn_of(&writer).with_host_default_build_stated();
        for (case, context) in [
            ("no statement", turn_of(&writer)),
            ("the build alone", default_build()),
            (
                "the live layers alone",
                turn_of(&writer).with_live_tool_narrowing(Some(false)),
            ),
            (
                "a live layer that narrows",
                default_build().with_live_tool_narrowing(Some(true)),
            ),
            (
                "live layers that could not be read",
                default_build().with_live_tool_narrowing(None),
            ),
        ] {
            let answer = judged_call(
                &tools,
                &context,
                "meerkat_schedule_create",
                session_creating_request(),
            )
            .await;
            assert!(is_session_creation_refusal(&answer), "{case}: {answer:?}");
        }
        assert!(
            service.list().await.unwrap().is_empty(),
            "nothing is stored"
        );

        let stated = default_build().with_live_tool_narrowing(Some(false));
        let taken = judged_call(
            &tools,
            &stated,
            "meerkat_schedule_create",
            session_creating_request(),
        )
        .await;
        assert!(taken.is_ok(), "both statements: {taken:?}");
        assert_eq!(service.list().await.unwrap().len(), 1);

        // The tools built for a session: the composition's word about the
        // build, for that session's turn only.
        let unrestricted_round =
            || meerkat_core::ToolDispatchContext::default().with_live_tool_narrowing(Some(false));
        let silent = CurrentSessionScheduleToolDispatcher::new(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            writer.clone(),
        );
        let stating = CurrentSessionScheduleToolDispatcher::new(
            Arc::new(ScheduleToolDispatcher::new(service.clone())),
            writer.clone(),
        )
        .with_host_default_build(true);
        let other = SessionId::new();
        for (case, dispatcher, context) in [
            (
                "tools whose composition said nothing",
                &silent,
                unrestricted_round(),
            ),
            (
                "a statement that arrives with the call, through tools whose composition said nothing",
                &silent,
                unrestricted_round().with_host_default_build_stated(),
            ),
            (
                "another session's turn through tools built for this one",
                &stating,
                unrestricted_round().with_runtime_identity(other.clone(), None),
            ),
            (
                "tools that state the build, in a round a live layer narrows",
                &stating,
                meerkat_core::ToolDispatchContext::default().with_live_tool_narrowing(Some(true)),
            ),
        ] {
            let answer = judged_call(
                dispatcher,
                &context,
                "meerkat_schedule_create",
                session_creating_request(),
            )
            .await;
            assert!(is_session_creation_refusal(&answer), "{case}: {answer:?}");
        }
        let taken = judged_call(
            &stating,
            &unrestricted_round(),
            "meerkat_schedule_create",
            session_creating_request(),
        )
        .await;
        assert!(
            taken.is_ok(),
            "the tools state the build for their session's turn: {taken:?}"
        );
        assert_eq!(service.list().await.unwrap().len(), 2);

        // A resume through the tools built for a session is judged on the
        // same word as a create.
        let stored = ScheduleId::parse(taken.unwrap()["schedule_id"].as_str().unwrap()).unwrap();
        service.pause(&stored).await.unwrap();
        let turn = || unrestricted_round().with_runtime_identity(writer.clone(), None);
        let refused = judged_call(
            &silent,
            &turn(),
            "meerkat_schedule_resume",
            json!({ "schedule_id": stored }),
        )
        .await;
        assert!(
            is_session_creation_refusal(&refused),
            "a resume through tools whose composition said nothing: {refused:?}"
        );
        let resumed = judged_call(
            &stating,
            &turn(),
            "meerkat_schedule_resume",
            json!({ "schedule_id": stored }),
        )
        .await;
        assert!(
            resumed.is_ok(),
            "a resume through tools that state the build: {resumed:?}"
        );
    }

    /// The denial code of a session's schedule write whose create spec
    /// carries what a session's turn may not write.
    const SESSION_SPEC_NOT_ALLOWED: &str = "schedule_session_spec_not_allowed";

    fn is_session_spec_refusal(answer: &Result<Value, ToolError>) -> bool {
        matches!(
            answer,
            Err(ToolError::PolicyDenied { denial }) if denial.code == SESSION_SPEC_NOT_ALLOWED
        )
    }

    /// A schedule request whose target is a session created on demand from
    /// `create`.
    fn session_creating_request_with(create: Value) -> Value {
        let mut request = session_creating_request();
        request["target"]["create"] = create;
        request
    }

    /// The create specs a session's turn may not write, each with the member
    /// that is refused.
    fn create_specs_a_turn_may_not_write() -> Vec<(&'static str, Value)> {
        const MODEL: &str = "claude-sonnet-4-5";
        vec![
            (
                "a comms name",
                json!({ "model": MODEL, "comms_name": "scheduled-worker" }),
            ),
            (
                "a comms name of a mob member's form",
                json!({ "model": MODEL, "comms_name": "ops/worker/w1" }),
            ),
            (
                "a realm, where the composition stated none for the writer",
                json!({ "model": MODEL, "realm_id": "another" }),
            ),
            (
                "an instance id",
                json!({ "model": MODEL, "instance_id": "instance-1" }),
            ),
            ("a backend", json!({ "model": MODEL, "backend": "sqlite" })),
            (
                "a config generation",
                json!({ "model": MODEL, "config_generation": 3 }),
            ),
            (
                "the label mob_id",
                json!({ "model": MODEL, "labels": { "mob_id": "ops" } }),
            ),
            (
                "the label agent_identity",
                json!({ "model": MODEL, "labels": { "agent_identity": "w1" } }),
            ),
            (
                "the label role",
                json!({ "model": MODEL, "labels": { "role": "worker" } }),
            ),
            (
                "the label meerkat_id",
                json!({ "model": MODEL, "labels": { "meerkat_id": "w1" } }),
            ),
            (
                "a reserved label in another letter case",
                json!({ "model": MODEL, "labels": { "Mob_Id": "ops" } }),
            ),
            (
                "a label of the reserved namespace",
                json!({ "model": MODEL, "labels": { "meerkat.runtime_id": "r-1" } }),
            ),
            (
                "a reserved peer-metadata label",
                json!({
                    "model": MODEL,
                    "peer_meta": { "labels": { "agent_identity": "w1" } },
                }),
            ),
            (
                "the label profile_name",
                json!({ "model": MODEL, "labels": { "profile_name": "worker" } }),
            ),
            (
                "the label profile_name in another letter case",
                json!({ "model": MODEL, "labels": { "Profile_Name": "worker" } }),
            ),
            (
                "the peer-metadata label profile_name",
                json!({
                    "model": MODEL,
                    "peer_meta": { "labels": { "profile_name": "worker" } },
                }),
            ),
            (
                "an app-context key of the reserved namespace",
                json!({ "model": MODEL, "app_context": { "meerkat.runtime_id": "r-1" } }),
            ),
        ]
    }

    /// WHAT A SESSION'S TURN MAY WRITE IN A CREATE SPEC. The session a
    /// schedule creates is the host's to name and to place. A create spec
    /// written from a session's turn carries no comms name, no realm but the
    /// writer's own (none is stated for this writer, so none is taken), no
    /// instance id, no backend, no config generation, and no label,
    /// peer-metadata label or app-context key the host reserves.
    /// Each is refused with one code, on a create and on an update that
    /// writes the target, for a writer the host states unrestricted and for
    /// one the host's allowance admits: the allowance admits the writer, not
    /// the members. Nothing is stored. A spec with none of them is stored
    /// as before, with its own labels, peer metadata and app context, and
    /// with `keep_alive` as the turn wrote it.
    #[tokio::test]
    async fn a_sessions_create_spec_carries_no_name_no_other_realm_and_no_reserved_key() {
        let writer = SessionId::new();
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let tools = ScheduleToolDispatcher::new(service.clone());
        let unrestricted = || {
            turn_of(&writer)
                .with_host_default_build_stated()
                .with_live_tool_narrowing(Some(false))
        };
        let refused = create_specs_a_turn_may_not_write();

        for (case, create) in &refused {
            let answer = judged_call(
                &tools,
                &unrestricted(),
                "meerkat_schedule_create",
                session_creating_request_with(create.clone()),
            )
            .await;
            assert!(is_session_spec_refusal(&answer), "{case}: {answer:?}");
        }
        assert!(
            service.list().await.unwrap().is_empty(),
            "nothing is stored"
        );

        // A spec with none of them, and members of its own, as before.
        let ordinary = json!({
            "model": "claude-sonnet-4-5",
            "system_prompt": "Report.",
            "labels": { "team": "infra" },
            "peer_meta": { "description": "Reports.", "labels": { "lang": "rust" } },
            "app_context": { "client_ref": "r-1" },
            "keep_alive": true,
        });
        let taken = judged_call(
            &tools,
            &unrestricted(),
            "meerkat_schedule_create",
            session_creating_request_with(ordinary),
        )
        .await;
        assert!(
            taken.is_ok(),
            "a spec with none of them is stored: {taken:?}"
        );
        let stored = ScheduleId::parse(taken.unwrap()["schedule_id"].as_str().unwrap()).unwrap();
        let before = service.get(&stored).await.unwrap();
        assert_eq!(
            before
                .target
                .session_creation_spec()
                .map(|create| create.keep_alive),
            Some(true),
            "keep_alive is stored as the turn wrote it"
        );

        // An update that writes the target writes the spec.
        for (case, create) in &refused {
            let answer = judged_call(
                &tools,
                &unrestricted(),
                "meerkat_schedule_update",
                json!({
                    "schedule_id": stored,
                    "target": session_creating_request_with(create.clone())["target"],
                }),
            )
            .await;
            assert!(
                is_session_spec_refusal(&answer),
                "an update, {case}: {answer:?}"
            );
        }
        assert_eq!(
            service.get(&stored).await.unwrap(),
            before,
            "the schedule is as it was"
        );

        // The host's allowance admits the writer, not the members.
        service.allow_agent_session_creation(true);
        for (case, create) in &refused {
            let answer = judged_call(
                &tools,
                &turn_of(&writer),
                "meerkat_schedule_create",
                session_creating_request_with(create.clone()),
            )
            .await;
            assert!(
                is_session_spec_refusal(&answer),
                "a writer the host's allowance admits, {case}: {answer:?}"
            );
        }
        assert_eq!(
            service.list().await.unwrap().len(),
            1,
            "nothing more is stored"
        );
    }

    /// WHAT A HOST'S OWN CALL MAY WRITE IN A CREATE SPEC. A call of no
    /// session's turn keeps the members a session's turn may not write: a
    /// comms name, a realm where it is the realm the schedule's service
    /// stands in, an instance id, a backend and a config generation. It is
    /// held to the rule every door that takes
    /// labels from a caller asks: no label, peer-metadata label or
    /// app-context key the host reserves for facts it owns. And it names no
    /// session by a mob member's form of comms name. Each such spec is
    /// refused as the call's arguments, on a create and on an update that
    /// writes the target, and nothing is stored for it.
    #[tokio::test]
    async fn a_hosts_create_spec_keeps_its_name_and_realm_and_carries_no_reserved_key() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        // The realm the realm case names is the schedule's own here.
        service.stand_in_realm(Some(meerkat_core::RealmId::parse("another").unwrap()));
        let tools = ScheduleToolDispatcher::new(service.clone());
        let hosts = meerkat_core::ToolDispatchContext::default();
        let kept = |case: &str| {
            case == "a comms name"
                || case.starts_with("a realm")
                || matches!(case, "an instance id" | "a backend" | "a config generation")
        };
        let is_refused_arguments = |answer: &Result<Value, ToolError>| {
            matches!(answer, Err(ToolError::InvalidArguments { .. }))
        };

        let mut stored = Vec::new();
        for (case, create) in create_specs_a_turn_may_not_write() {
            let answer = judged_call(
                &tools,
                &hosts,
                "meerkat_schedule_create",
                session_creating_request_with(create),
            )
            .await;
            if kept(case) {
                assert!(
                    answer.is_ok(),
                    "{case}: a host's own call keeps this member: {answer:?}"
                );
                let answer = answer.unwrap();
                stored.push(ScheduleId::parse(answer["schedule_id"].as_str().unwrap()).unwrap());
            } else {
                assert!(is_refused_arguments(&answer), "{case}: {answer:?}");
            }
        }
        assert_eq!(
            service.list().await.unwrap().len(),
            stored.len(),
            "only the specs a host may write are stored"
        );
        assert_eq!(
            stored.len(),
            5,
            "a comms name, a realm, an instance id, a backend and a config generation"
        );

        // An update that writes the target writes the spec.
        let before = service.get(&stored[0]).await.unwrap();
        for (case, create) in create_specs_a_turn_may_not_write() {
            if kept(case) {
                continue;
            }
            let answer = judged_call(
                &tools,
                &hosts,
                "meerkat_schedule_update",
                json!({
                    "schedule_id": stored[0],
                    "target": session_creating_request_with(create)["target"],
                }),
            )
            .await;
            assert!(
                is_refused_arguments(&answer),
                "an update, {case}: {answer:?}"
            );
        }
        assert_eq!(
            service.get(&stored[0]).await.unwrap(),
            before,
            "the schedule is as it was"
        );
    }

    /// A REALM IN A CREATE SPEC IS THE WRITER'S OWN OR NONE. A session's
    /// turn writes a spec that names a realm only when that realm is the
    /// one the composition that built the writer's tools states for it.
    /// Another realm is refused. The tools built for a session state the
    /// realm for that session's turn only, and a statement that arrives
    /// with a call is not kept. The service of these cases stands in the
    /// writer's realm, so the realm the writer names is the schedule's own
    /// too (`a_sessions_create_spec_names_no_realm_but_the_schedules_own`).
    #[tokio::test]
    async fn a_sessions_create_spec_names_no_realm_but_the_writers_own() {
        let realm = |slug: &str| meerkat_core::RealmId::parse(slug).unwrap();
        let naming = |slug: &str| {
            session_creating_request_with(json!({ "model": "claude-sonnet-4-5", "realm_id": slug }))
        };
        let writer = SessionId::new();
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        service.stand_in_realm(Some(realm("writers")));
        let tools = ScheduleToolDispatcher::new(service.clone());
        let stated = || {
            turn_of(&writer)
                .with_host_default_build_stated()
                .with_live_tool_narrowing(Some(false))
                .with_session_realm_stated(Some(realm("writers")))
        };

        let other = judged_call(
            &tools,
            &stated(),
            "meerkat_schedule_create",
            naming("another"),
        )
        .await;
        assert!(is_session_spec_refusal(&other), "another realm: {other:?}");
        let own = judged_call(
            &tools,
            &stated(),
            "meerkat_schedule_create",
            naming("writers"),
        )
        .await;
        assert!(own.is_ok(), "the writer's own realm: {own:?}");
        assert_eq!(service.list().await.unwrap().len(), 1);

        // The tools built for a session: the composition's word, for that
        // session's turn only.
        let unrestricted_round =
            || meerkat_core::ToolDispatchContext::default().with_live_tool_narrowing(Some(false));
        let built = |writer_realm: Option<meerkat_core::RealmId>| {
            CurrentSessionScheduleToolDispatcher::new(
                Arc::new(ScheduleToolDispatcher::new(service.clone())),
                writer.clone(),
            )
            .with_host_default_build(true)
            .with_writer_realm(writer_realm)
        };
        let silent = built(None);
        let stating = built(Some(realm("writers")));
        for (case, dispatcher, context) in [
            (
                "tools whose composition stated no realm",
                &silent,
                unrestricted_round(),
            ),
            (
                "a realm that arrives with the call, through tools whose composition stated none",
                &silent,
                unrestricted_round().with_session_realm_stated(Some(realm("writers"))),
            ),
        ] {
            let answer = judged_call(
                dispatcher,
                &context,
                "meerkat_schedule_create",
                naming("writers"),
            )
            .await;
            assert!(is_session_spec_refusal(&answer), "{case}: {answer:?}");
        }
        let taken = judged_call(
            &stating,
            &unrestricted_round(),
            "meerkat_schedule_create",
            naming("writers"),
        )
        .await;
        assert!(
            taken.is_ok(),
            "the tools state the realm for their session's turn: {taken:?}"
        );
        let refused = judged_call(
            &stating,
            &unrestricted_round(),
            "meerkat_schedule_create",
            naming("another"),
        )
        .await;
        assert!(
            is_session_spec_refusal(&refused),
            "another realm through tools that state the writer's: {refused:?}"
        );
        assert_eq!(service.list().await.unwrap().len(), 2);
    }

    /// A LABEL THE HOST KEEPS IS NO MEMBER OF A CREATE SPEC A TURN WRITES.
    /// Over a service whose host kept a session label, a session's turn
    /// writes no create spec that carries it, as a label or as a label of
    /// the peer metadata, in any letter case: the call is refused as the
    /// other members a turn may not write are, and nothing is stored.
    /// Another label is taken.
    #[tokio::test]
    async fn a_sessions_create_spec_carries_no_label_the_host_keeps() {
        let writer = SessionId::new();
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        service.reserve_session_label("desk.owner");
        let tools = ScheduleToolDispatcher::new(service.clone());
        let stated = || {
            turn_of(&writer)
                .with_host_default_build_stated()
                .with_live_tool_narrowing(Some(false))
        };

        for (case, create) in [
            (
                "the kept label",
                json!({ "model": "claude-sonnet-4-5", "labels": { "desk.owner": "someone" } }),
            ),
            (
                "the kept label in another letter case",
                json!({ "model": "claude-sonnet-4-5", "labels": { "Desk.Owner": "someone" } }),
            ),
            (
                "the kept label among the peer metadata's labels",
                json!({
                    "model": "claude-sonnet-4-5",
                    "peer_meta": { "labels": { "desk.owner": "someone" } },
                }),
            ),
        ] {
            let answer = judged_call(
                &tools,
                &stated(),
                "meerkat_schedule_create",
                session_creating_request_with(create),
            )
            .await;
            assert!(is_session_spec_refusal(&answer), "{case}: {answer:?}");
        }
        assert!(
            service.list().await.unwrap().is_empty(),
            "nothing is stored"
        );

        let taken = judged_call(
            &tools,
            &stated(),
            "meerkat_schedule_create",
            session_creating_request_with(
                json!({ "model": "claude-sonnet-4-5", "labels": { "team": "reports" } }),
            ),
        )
        .await;
        assert!(taken.is_ok(), "another label is taken: {taken:?}");
    }

    /// A REALM A TURN NAMES IS ALSO THE SCHEDULE'S OWN. A session's turn that
    /// names its own realm writes a schedule only where that realm is the
    /// realm the schedule service stands in. Over a service that stands in
    /// another realm, or states none, the call is refused as the other
    /// members a turn may not write are, and nothing is stored, so no
    /// schedule is stored whose fire could never build its session. A spec
    /// that names no realm is taken on each.
    #[tokio::test]
    async fn a_sessions_create_spec_names_no_realm_but_the_schedules_own() {
        let realm = |slug: &str| meerkat_core::RealmId::parse(slug).unwrap();
        let writer = SessionId::new();
        let stated = || {
            turn_of(&writer)
                .with_host_default_build_stated()
                .with_live_tool_narrowing(Some(false))
                .with_session_realm_stated(Some(realm("writers")))
        };
        let naming = |named: Option<&str>| {
            let mut create = json!({ "model": "claude-sonnet-4-5" });
            if let Some(named) = named {
                create["realm_id"] = json!(named);
            }
            session_creating_request_with(create)
        };
        for (case, schedules_realm, taken) in [
            (
                "a service that stands in the writer's realm",
                Some("writers"),
                true,
            ),
            (
                "a service that stands in another realm",
                Some("home"),
                false,
            ),
            ("a service that states no realm", None, false),
        ] {
            let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
            service.stand_in_realm(schedules_realm.map(realm));
            let tools = ScheduleToolDispatcher::new(service.clone());

            let own = judged_call(
                &tools,
                &stated(),
                "meerkat_schedule_create",
                naming(Some("writers")),
            )
            .await;
            if taken {
                assert!(own.is_ok(), "{case}: the writer's own realm: {own:?}");
            } else {
                assert!(
                    is_session_spec_refusal(&own),
                    "{case}: the writer's own realm: {own:?}"
                );
                assert!(
                    service.list().await.unwrap().is_empty(),
                    "{case}: nothing is stored"
                );
            }
            let none =
                judged_call(&tools, &stated(), "meerkat_schedule_create", naming(None)).await;
            assert!(
                none.is_ok(),
                "{case}: a spec that names no realm is taken: {none:?}"
            );
        }
    }

    /// A host that allows it by name lets every session's turn write, update
    /// and resume a schedule that creates a session, with no statement about
    /// the writer; the host can take the allowance back.
    #[tokio::test]
    async fn a_host_that_allows_it_lets_its_agents_schedule_a_session() {
        let writer = SessionId::new();
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let tools = ScheduleToolDispatcher::new(service.clone());
        service.allow_agent_session_creation(true);
        let created = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_create",
            session_creating_request(),
        )
        .await
        .unwrap();
        let schedule_id = created["schedule_id"].clone();
        let renamed = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_update",
            json!({ "schedule_id": schedule_id, "name": "renamed" }),
        )
        .await;
        assert!(renamed.is_ok(), "{renamed:?}");
        service
            .pause(&ScheduleId::parse(schedule_id.as_str().unwrap()).unwrap())
            .await
            .unwrap();
        let resumed = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_resume",
            json!({ "schedule_id": schedule_id }),
        )
        .await;
        assert!(resumed.is_ok(), "{resumed:?}");

        service.allow_agent_session_creation(false);
        let refused = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_create",
            session_creating_request(),
        )
        .await;
        assert!(is_session_creation_refusal(&refused), "{refused:?}");
    }

    /// The arguments of a create whose target is the session `session`, in
    /// the form `form` (`exact_session` or `resumable_session`), with the
    /// action `action`.
    fn session_request(form: &str, session: &SessionId, action: &Value) -> Value {
        json!({
            "name": "a note for a session",
            "trigger": {
                "type": "once",
                "due_at_utc": (Utc::now() + Duration::days(1)).to_rfc3339(),
            },
            "target": {
                "target_kind": "session",
                "type": form,
                "session_id": session.to_string(),
                "action": action,
            },
        })
    }

    /// The two forms of a session target that names a session by id, with
    /// each kind of action.
    fn session_requests(session: &SessionId) -> Vec<(String, Value)> {
        let actions = [
            (
                "a prompt",
                json!({ "type": "prompt", "prompt": "Run the report." }),
            ),
            (
                "an event",
                json!({ "type": "event", "event_type": "report.due", "payload": {} }),
            ),
        ];
        let mut requests = Vec::new();
        for form in ["exact_session", "resumable_session"] {
            for (kind, action) in &actions {
                requests.push((
                    format!("{kind} for {form}"),
                    session_request(form, session, action),
                ));
            }
        }
        requests
    }

    /// Whether `answer` is the refusal of a schedule into another session:
    /// the code of a schedule that creates a session, in a sentence that
    /// names the host's allowance.
    fn is_other_session_refusal(answer: &Result<Value, ToolError>) -> bool {
        matches!(
            answer,
            Err(ToolError::PolicyDenied { denial })
                if denial.code == SESSION_CREATION_NOT_ALLOWED
                    && denial.message.contains("another session")
                    && denial.message.contains("agent_schedules_may_create_sessions")
        )
    }

    /// A schedule that sends into a session other than the writer's own is
    /// the host's to write where the writer is no member of a mob the host
    /// holds: a session's turn that writes one is refused unless the
    /// dispatch carries the host's own statements about that session, which
    /// no call made here carries. It is refused through the tools
    /// themselves on a host that attached no judge, over a judge that
    /// answers that the writer is no member, through the tools built for a
    /// session, and through the reusable tool surface, for both forms of a
    /// session target and both kinds of action. Nothing is stored. The
    /// host's own call, of no session's turn, writes one as before.
    #[tokio::test]
    async fn a_sessions_schedule_into_another_session_is_refused() {
        let writer = SessionId::new();
        let other = SessionId::new();
        let unjudged = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let (judged, judge, judged_dispatcher) =
            judged_tools(crate::ScheduleWriteVerdict::NotAMember);
        let plain = ScheduleToolDispatcher::new(unjudged.clone());
        let scoped = CurrentSessionScheduleToolDispatcher::new(
            Arc::new(ScheduleToolDispatcher::new(unjudged.clone())),
            writer.clone(),
        );
        let surface = crate::ScheduleToolSurface::new(unjudged.clone());
        let forms: [(
            &str,
            &dyn AgentToolDispatcher,
            meerkat_core::ToolDispatchContext,
        ); 4] = [
            ("the tools", &plain, turn_of(&writer)),
            (
                "the tools over a judge that holds no such member",
                &judged_dispatcher,
                turn_of(&writer),
            ),
            (
                "the tools built for the session",
                &scoped,
                meerkat_core::ToolDispatchContext::default(),
            ),
            ("the tool surface", &surface, turn_of(&writer)),
        ];
        for (form, dispatcher, context) in &forms {
            for (case, request) in session_requests(&other) {
                let answer =
                    judged_call(*dispatcher, context, "meerkat_schedule_create", request).await;
                assert!(
                    is_other_session_refusal(&answer),
                    "{form}: a session's schedule of {case} of another session is refused: \
                     {answer:?}"
                );
            }
        }
        assert!(
            unjudged.list().await.unwrap().is_empty(),
            "nothing is stored"
        );
        assert!(judged.list().await.unwrap().is_empty(), "nothing is stored");
        assert_eq!(
            judge.asked().len(),
            session_requests(&other).len(),
            "the host's judge is asked who the writer is"
        );

        for (case, request) in session_requests(&other) {
            let hosts = judged_call(
                &plain,
                &meerkat_core::ToolDispatchContext::default(),
                "meerkat_schedule_create",
                request,
            )
            .await;
            assert!(
                hosts.is_ok(),
                "the host's own call writes {case}: {hosts:?}"
            );
        }
        assert_eq!(unjudged.list().await.unwrap().len(), 4);
    }

    /// Every change a session's turn makes to a schedule into another
    /// session is a write of one, where the writer is no member: an update
    /// that moves the writer's own schedule to another session, an update
    /// of the name alone or of the prompt of a schedule into another
    /// session, and the resume of a paused one are refused and change
    /// nothing, on a host without a judge and over a judge that answers
    /// that the writer is no member. The session still reads, pauses and
    /// deletes such a schedule.
    #[tokio::test]
    async fn a_sessions_change_of_a_schedule_into_another_session_is_refused() {
        let prompt = json!({ "type": "prompt", "prompt": "Run the report." });
        for judged in [false, true] {
            let writer = SessionId::new();
            let other = SessionId::new();
            let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
            if judged {
                service.attach_write_judge(RecordingJudge::answering(
                    crate::ScheduleWriteVerdict::NotAMember,
                ));
            }
            let tools = ScheduleToolDispatcher::new(service.clone());
            let hosts = meerkat_core::ToolDispatchContext::default();
            let own = judged_call(
                &tools,
                &turn_of(&writer),
                "meerkat_schedule_create",
                session_request("resumable_session", &writer, &prompt),
            )
            .await
            .expect("a session schedules into its own session");
            let into_other = judged_call(
                &tools,
                &hosts,
                "meerkat_schedule_create",
                session_request("resumable_session", &other, &prompt),
            )
            .await
            .expect("the host's own call writes one");
            let own_id = own["schedule_id"].clone();
            let other_id = into_other["schedule_id"].clone();
            let stored = service.list().await.unwrap();

            let moved = session_request("resumable_session", &other, &prompt)["target"].clone();
            let mut reprompted = moved.clone();
            reprompted["action"]["prompt"] = json!("Run another report.");
            for (case, args) in [
                (
                    "a move of its own schedule to another session",
                    json!({ "schedule_id": own_id, "target": moved }),
                ),
                (
                    "the name alone",
                    json!({ "schedule_id": other_id, "name": "renamed" }),
                ),
                (
                    "the prompt",
                    json!({ "schedule_id": other_id, "target": reprompted }),
                ),
            ] {
                let answer =
                    judged_call(&tools, &turn_of(&writer), "meerkat_schedule_update", args).await;
                assert!(
                    is_other_session_refusal(&answer),
                    "judged={judged}: an update of {case} is refused: {answer:?}"
                );
            }
            assert_eq!(
                service.list().await.unwrap(),
                stored,
                "judged={judged}: nothing is changed"
            );

            let by_id = json!({ "schedule_id": other_id });
            let read = judged_call(
                &tools,
                &turn_of(&writer),
                "meerkat_schedule_get",
                by_id.clone(),
            )
            .await;
            assert!(
                read.is_ok(),
                "judged={judged}: a read is answered: {read:?}"
            );
            let paused = judged_call(
                &tools,
                &turn_of(&writer),
                "meerkat_schedule_pause",
                by_id.clone(),
            )
            .await;
            assert!(
                paused.is_ok(),
                "judged={judged}: a pause passes: {paused:?}"
            );
            let resumed = judged_call(
                &tools,
                &turn_of(&writer),
                "meerkat_schedule_resume",
                by_id.clone(),
            )
            .await;
            assert!(
                is_other_session_refusal(&resumed),
                "judged={judged}: the resume of a paused one is refused: {resumed:?}"
            );
            let schedule = ScheduleId::parse(other_id.as_str().unwrap()).unwrap();
            assert_eq!(
                service.get(&schedule).await.unwrap().phase,
                SchedulePhase::Paused,
                "judged={judged}: the schedule stays paused"
            );
            let deleted =
                judged_call(&tools, &turn_of(&writer), "meerkat_schedule_delete", by_id).await;
            assert!(
                deleted.is_ok(),
                "judged={judged}: a delete passes: {deleted:?}"
            );
        }
    }

    /// A session schedules into its own session as before, with no
    /// statement about it: its own id written out in either form of a
    /// session target, with either kind of action, and the tools built for
    /// it by the `current_session` shortcut.
    #[tokio::test]
    async fn a_session_schedules_into_its_own_session_by_id() {
        let writer = SessionId::new();
        for judged in [false, true] {
            let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
            if judged {
                service.attach_write_judge(RecordingJudge::answering(
                    crate::ScheduleWriteVerdict::NotAMember,
                ));
            }
            let tools = ScheduleToolDispatcher::new(service.clone());
            for (case, request) in session_requests(&writer) {
                let answer = judged_call(
                    &tools,
                    &turn_of(&writer),
                    "meerkat_schedule_create",
                    request,
                )
                .await;
                assert!(
                    answer.is_ok(),
                    "judged={judged}: {case} of its own session: {answer:?}"
                );
            }
            let scoped = CurrentSessionScheduleToolDispatcher::new(
                Arc::new(ScheduleToolDispatcher::new(service.clone())),
                writer.clone(),
            );
            let mut shortcut = session_request(
                "current_session",
                &writer,
                &json!({ "type": "prompt", "prompt": "Run the report." }),
            );
            shortcut["target"]
                .as_object_mut()
                .unwrap()
                .remove("session_id");
            let answer = judged_call(
                &scoped,
                &meerkat_core::ToolDispatchContext::default(),
                "meerkat_schedule_create",
                shortcut,
            )
            .await;
            assert!(
                answer.is_ok(),
                "judged={judged}: the current_session shortcut: {answer:?}"
            );
            assert_eq!(service.list().await.unwrap().len(), 5);
        }
    }

    /// A session's schedule into another session is taken when the dispatch
    /// carries both of the host's statements about the writer: its build is
    /// the host's default build, and no live layer narrows its tools at
    /// this round. Either one missing, a live layer that narrows, and a
    /// reading that is unknown all leave it refused. Its later update and
    /// the resume of it are held to the same statements.
    #[tokio::test]
    async fn a_session_the_host_states_unrestricted_schedules_into_another_session() {
        let writer = SessionId::new();
        let other = SessionId::new();
        let prompt = json!({ "type": "prompt", "prompt": "Run the report." });
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let tools = ScheduleToolDispatcher::new(service.clone());
        let default_build = || turn_of(&writer).with_host_default_build_stated();
        for (case, context) in [
            ("no statement", turn_of(&writer)),
            ("the build alone", default_build()),
            (
                "the live layers alone",
                turn_of(&writer).with_live_tool_narrowing(Some(false)),
            ),
            (
                "a live layer that narrows",
                default_build().with_live_tool_narrowing(Some(true)),
            ),
            (
                "live layers that could not be read",
                default_build().with_live_tool_narrowing(None),
            ),
        ] {
            let answer = judged_call(
                &tools,
                &context,
                "meerkat_schedule_create",
                session_request("resumable_session", &other, &prompt),
            )
            .await;
            assert!(is_other_session_refusal(&answer), "{case}: {answer:?}");
        }
        assert!(
            service.list().await.unwrap().is_empty(),
            "nothing is stored"
        );

        let stated = default_build().with_live_tool_narrowing(Some(false));
        let taken = judged_call(
            &tools,
            &stated,
            "meerkat_schedule_create",
            session_request("resumable_session", &other, &prompt),
        )
        .await
        .expect("a writer the host states unrestricted schedules into another session");
        let by_id = json!({ "schedule_id": taken["schedule_id"] });
        let mut renamed = by_id.clone();
        renamed["name"] = json!("renamed");
        let refused = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_update",
            renamed.clone(),
        )
        .await;
        assert!(
            is_other_session_refusal(&refused),
            "an update without the statements: {refused:?}"
        );
        let updated = judged_call(&tools, &stated, "meerkat_schedule_update", renamed).await;
        assert!(updated.is_ok(), "{updated:?}");
        let paused = judged_call(&tools, &stated, "meerkat_schedule_pause", by_id.clone()).await;
        assert!(paused.is_ok(), "{paused:?}");
        let resumed = judged_call(&tools, &stated, "meerkat_schedule_resume", by_id).await;
        assert!(resumed.is_ok(), "{resumed:?}");
    }

    /// A host that allows it by name lets every session's turn write,
    /// update and resume a schedule into another session, with no statement
    /// about the writer; the host can take the allowance back.
    #[tokio::test]
    async fn a_host_that_allows_it_lets_its_agents_schedule_into_another_session() {
        let writer = SessionId::new();
        let other = SessionId::new();
        let prompt = json!({ "type": "prompt", "prompt": "Run the report." });
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let tools = ScheduleToolDispatcher::new(service.clone());
        service.allow_agent_session_creation(true);
        let created = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_create",
            session_request("exact_session", &other, &prompt),
        )
        .await
        .unwrap();
        let schedule_id = created["schedule_id"].clone();
        let renamed = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_update",
            json!({ "schedule_id": schedule_id, "name": "renamed" }),
        )
        .await;
        assert!(renamed.is_ok(), "{renamed:?}");
        service
            .pause(&ScheduleId::parse(schedule_id.as_str().unwrap()).unwrap())
            .await
            .unwrap();
        let resumed = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_resume",
            json!({ "schedule_id": schedule_id }),
        )
        .await;
        assert!(resumed.is_ok(), "{resumed:?}");

        service.allow_agent_session_creation(false);
        let refused = judged_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_create",
            session_request("exact_session", &other, &prompt),
        )
        .await;
        assert!(is_other_session_refusal(&refused), "{refused:?}");
    }

    /// A member's schedule into another session is answered by its reach
    /// alone, as before: taken where the host's judge accepts the target,
    /// with no statement about the writer, refused as a target that is not
    /// a peer where the judge finds it out of reach, and its update and
    /// the resume of a paused one are taken as before.
    #[tokio::test]
    async fn a_members_schedule_into_another_session_is_answered_by_its_reach() {
        let member = SessionId::new();
        let other = SessionId::new();
        let prompt = json!({ "type": "prompt", "prompt": "Run the report." });

        let (service, _judge, tools) = judged_tools(crate::ScheduleWriteVerdict::Accepted);
        for (case, request) in session_requests(&other) {
            let answer = judged_call(
                &tools,
                &turn_of(&member),
                "meerkat_schedule_create",
                request,
            )
            .await;
            assert!(answer.is_ok(), "a member's {case} in its reach: {answer:?}");
        }
        let stored = service.list().await.unwrap();
        assert_eq!(stored.len(), 4);
        let by_id = json!({ "schedule_id": stored[0].schedule_id });
        let mut renamed = by_id.clone();
        renamed["name"] = json!("renamed");
        let updated = judged_call(
            &tools,
            &turn_of(&member),
            "meerkat_schedule_update",
            renamed,
        )
        .await;
        assert!(
            updated.is_ok(),
            "a member's update in its reach: {updated:?}"
        );
        service.pause(&stored[0].schedule_id).await.unwrap();
        let resumed =
            judged_call(&tools, &turn_of(&member), "meerkat_schedule_resume", by_id).await;
        assert!(resumed.is_ok(), "a member's resume: {resumed:?}");

        let (service, _judge, tools) = judged_tools(crate::ScheduleWriteVerdict::OutOfReach);
        let refused = judged_call(
            &tools,
            &turn_of(&member),
            "meerkat_schedule_create",
            session_request("resumable_session", &other, &prompt),
        )
        .await;
        assert!(
            is_not_a_peer(&refused),
            "a member's schedule out of its reach: {refused:?}"
        );
        let hosts = service
            .create(schedule_request())
            .await
            .expect("the host's own schedule into a session");
        service.pause(&hosts.schedule_id).await.unwrap();
        let resumed = judged_call(
            &tools,
            &turn_of(&member),
            "meerkat_schedule_resume",
            json!({ "schedule_id": hosts.schedule_id }),
        )
        .await;
        assert!(
            resumed.is_ok(),
            "a member's resume is not asked about its reach, as before: {resumed:?}"
        );
    }

    /// A pin of what the helper rule asks today: whether the writer's build
    /// mounts the mob tools, not whether they are open to it at this round.
    /// A dispatch that carries the host's statement that the mob tools are
    /// held is taken for a schedule that spawns or forks a helper whatever
    /// the live reading of the writer's tools says: nothing narrows them, a
    /// live layer narrows them, or the reading is unknown.
    #[tokio::test]
    async fn a_helper_schedule_is_taken_from_a_holder_of_the_mob_tools_whatever_narrows_them() {
        let writer = SessionId::new();
        let holder = || turn_of(&writer).with_mob_tools_held_stated(true);
        for (case, context) in [
            (
                "nothing narrows its tools",
                holder().with_live_tool_narrowing(Some(false)),
            ),
            (
                "a live layer narrows its tools",
                holder().with_live_tool_narrowing(Some(true)),
            ),
            (
                "the live reading is unknown",
                holder().with_live_tool_narrowing(None),
            ),
        ] {
            let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
            let tools = ScheduleToolDispatcher::new(service.clone());
            for kind in ["spawn_helper", "fork_helper"] {
                let taken = judged_call(
                    &tools,
                    &context,
                    "meerkat_schedule_create",
                    helper_creating_request(kind),
                )
                .await;
                assert!(taken.is_ok(), "{kind}, {case}: {taken:?}");
            }
            assert_eq!(
                service.list().await.unwrap().len(),
                2,
                "{case}: both helper schedules are stored"
            );
        }
    }

    /// The tools built for a session name that session as the writer on a
    /// dispatch that carries none, and leave a session the dispatch names.
    #[tokio::test]
    async fn the_per_session_tools_name_their_session_as_the_writer() {
        let built_for = SessionId::new();
        let (_service, judge, tools) = judged_tools(crate::ScheduleWriteVerdict::Accepted);
        let scoped = CurrentSessionScheduleToolDispatcher::new(Arc::new(tools), built_for.clone());
        let request = serde_json::to_value(schedule_request()).unwrap();

        judged_call(
            &scoped,
            &meerkat_core::ToolDispatchContext::default(),
            "meerkat_schedule_create",
            request.clone(),
        )
        .await
        .unwrap();
        let named = SessionId::new();
        judged_call(
            &scoped,
            &turn_of(&named),
            "meerkat_schedule_create",
            request,
        )
        .await
        .unwrap();
        let writers = judge
            .asked()
            .into_iter()
            .map(|(writer, _)| writer)
            .collect::<Vec<_>>();
        assert_eq!(writers, vec![built_for, named]);
    }

    /// A runnable name the host keeps as its own in these tests.
    const HOST_OWNED: &str = "host.owned.v1";
    /// A runnable name the host reserves, and no more, in these tests.
    const HOST_RESERVED: &str = "host.reserved.v1";

    /// A service whose host reserved [`HOST_RESERVED`] and keeps the
    /// schedules on [`HOST_OWNED`] as its own.
    fn service_with_both_host_classes() -> ScheduleService {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        service.reserve_host_runnable(
            crate::HostRunnableName::parse(HOST_RESERVED).expect("runnable name"),
        );
        service.reserve_host_owned_runnable(
            crate::HostRunnableName::parse(HOST_OWNED).expect("runnable name"),
        );
        service
    }

    /// A schedule on the host runnable `runnable`, written as a host writes
    /// its own: through the service, never through the tools.
    async fn hosts_own_schedule(service: &ScheduleService, runnable: &str) -> Schedule {
        let mut own = schedule_request();
        own.target = TargetBinding::host_runnable(crate::HostRunnableTargetBinding {
            runnable: crate::HostRunnableName::parse(runnable).expect("runnable name"),
            params: None,
        });
        service.create(own).await.expect("the host's own schedule")
    }

    /// The bytes of a tool error on the wire.
    fn wire(error: &ScheduleToolError) -> String {
        serde_json::to_string(error).expect("a tool error as JSON")
    }

    /// The two names of the WorkGraph wait host are kept by every schedule
    /// service from its construction, whoever made the service, and both
    /// as the host's own. A second service over the same store, as another
    /// composition of the process, another process on the realm or a host
    /// started again holds one, keeps them as the host's own service does:
    /// over it neither a wait's timer nor its carrier is listed, a read and
    /// every write of either answer byte for byte as for an id that names
    /// nothing, the occurrence reads of either answer as for such an id,
    /// and a caller's create on either name is refused. The host's own
    /// calls, through any service, are never refused.
    #[tokio::test]
    async fn every_service_keeps_the_wait_hosts_names_from_its_construction() {
        const TIMER: &str = "meerkat.workgraph.wait.v1";
        const CARRIER: &str = "meerkat.workgraph.wait.carrier.v1";
        let store: Arc<dyn crate::ScheduleStore> = Arc::new(MemoryScheduleStore::default());
        let host = ScheduleService::new(Arc::clone(&store));
        let other = ScheduleService::new(Arc::clone(&store));
        let carrier = hosts_own_schedule(&host, CARRIER).await;
        let timer = hosts_own_schedule(&host, TIMER).await;
        let unknown = ScheduleId::new().to_string();

        let listed = handle_schedule_tools_call(&other, "meerkat_schedule_list", &json!({}))
            .await
            .expect("list");
        assert_eq!(
            listed_ids(&listed),
            Ok(Vec::new()),
            "neither the wait's timer nor its carrier is listed"
        );

        let calls = [
            ("meerkat_schedule_get", json!({})),
            ("meerkat_schedule_update", json!({"name": "renamed"})),
            ("meerkat_schedule_pause", json!({})),
            ("meerkat_schedule_resume", json!({})),
            ("meerkat_schedule_delete", json!({})),
        ];
        for (what, own) in [("timer", &timer), ("carrier", &carrier)] {
            assert!(
                other.is_host_owned(own),
                "a service that was handed no name keeps the {what}'s as the host's own"
            );
            let own_id = own.schedule_id.to_string();
            for (tool, args) in &calls {
                let of = |id: &str| {
                    let mut args = args.clone();
                    args["schedule_id"] = json!(id);
                    args
                };
                let nothing = handle_schedule_tools_call(&other, tool, &of(&unknown))
                    .await
                    .expect_err("an id that names nothing");
                assert_eq!(nothing.code, NOT_FOUND, "{tool}");
                let hidden = handle_schedule_tools_call(&other, tool, &of(&own_id))
                    .await
                    .expect_err("a schedule of the wait host is not a caller's to read or write");
                assert_eq!(wire(&hidden), wire(&nothing), "{tool} of the {what}");
            }

            // A page of its occurrences, and one occurrence of it by id.
            let occurrences = host
                .list_occurrences(&own.schedule_id)
                .await
                .expect("the occurrences of the host's schedule");
            assert!(
                !occurrences.is_empty(),
                "the wait's {what} has planned occurrences"
            );
            let page = |id: &str| {
                let args = json!({ "schedule_id": id });
                let other = &other;
                async move {
                    handle_schedule_tools_call(other, "meerkat_schedule_occurrences", &args)
                        .await
                        .expect("a page of occurrences")
                        .to_string()
                }
            };
            assert_eq!(
                page(&own_id).await,
                page(&unknown).await,
                "a page of the {what}'s occurrences"
            );
            let occurrence_id = occurrences[0].occurrence_id.to_string();
            let one = |id: &str| {
                let args = json!({ "schedule_id": id, "occurrence_id": occurrence_id });
                let other = &other;
                async move {
                    handle_schedule_tools_call(other, "meerkat_schedule_occurrences", &args).await
                }
            };
            let nothing_of_it = one(&unknown)
                .await
                .expect_err("an occurrence of another schedule");
            assert_eq!(nothing_of_it.code, NOT_FOUND);
            let hidden_occurrence = one(&own_id)
                .await
                .expect_err("an occurrence of the wait host's schedule is not a caller's to read");
            assert_eq!(
                wire(&hidden_occurrence),
                wire(&nothing_of_it),
                "one occurrence of the {what}"
            );

            assert_eq!(
                &host.get(&own.schedule_id).await.expect("stored"),
                own,
                "the wait's {what} is as it was"
            );
        }

        for runnable in [TIMER, CARRIER] {
            let mut request = serde_json::to_value(schedule_request()).expect("valid request");
            request["target"] = json!({"target_kind": "host_runnable", "runnable": runnable});
            let refused = handle_schedule_tools_call(&other, "meerkat_schedule_create", &request)
                .await
                .expect_err("a caller's create on a name of the wait host is refused");
            assert_eq!(refused.code, INVALID_ARGUMENTS, "{runnable}");
            assert!(refused.message.contains(runnable), "{}", refused.message);
        }

        // The host's own calls, through any service: a read, a pause, a
        // resume and a delete of either.
        for own in [&timer, &carrier] {
            assert_eq!(
                &other
                    .get(&own.schedule_id)
                    .await
                    .expect("a host's own read"),
                own
            );
            other
                .pause(&own.schedule_id)
                .await
                .expect("a host's own pause, through any service, is not refused");
            other
                .resume(&own.schedule_id)
                .await
                .expect("a host's own resume, through any service, is not refused");
            other
                .delete(&own.schedule_id)
                .await
                .expect("a host's own delete, through any service, is not refused");
        }
    }

    /// A schedule on a runnable the host keeps as its own is not a caller's
    /// to see. The list leaves it out, under a host's own filter too. A get
    /// of it, a page of its occurrences and a read of one of its occurrences
    /// answer byte for byte as the same call answers for an id that names
    /// nothing, on the wire and through an agent's dispatch, while it is
    /// live and after the host deleted it. A schedule on a name the host
    /// only reserved is listed and read as before, and the two names sit in
    /// their own classes.
    #[tokio::test]
    async fn a_host_owned_schedule_is_not_listed_and_reads_as_an_id_that_names_nothing() {
        let service = service_with_both_host_classes();
        let names = |listed: Vec<crate::HostRunnableName>| {
            listed
                .iter()
                .map(|name| name.as_str().to_string())
                .collect::<Vec<_>>()
        };
        // The host's own class holds the name handed in beside the two
        // names of the wait host, which every service keeps from its
        // construction; the reserved class holds the name handed in alone.
        assert_eq!(
            names(service.host_owned_runnables()),
            vec![
                HOST_OWNED,
                crate::WORKGRAPH_WAIT_CARRIER_RUNNABLE,
                crate::WORKGRAPH_WAIT_RUNNABLE
            ]
        );
        assert_eq!(
            names(service.reserved_host_runnables()),
            vec![HOST_RESERVED]
        );
        let owned = hosts_own_schedule(&service, HOST_OWNED).await;
        let reserved = hosts_own_schedule(&service, HOST_RESERVED).await;
        assert!(service.is_host_owned(&owned));
        assert!(!service.is_host_owned(&reserved));
        let owned_id = owned.schedule_id.to_string();
        let reserved_id = reserved.schedule_id.to_string();
        let unknown = ScheduleId::new().to_string();
        let dispatcher = ScheduleToolDispatcher::new(service.clone());
        let dispatched = |name: &'static str, args: Value| {
            let dispatcher = &dispatcher;
            async move {
                let raw = RawValue::from_string(args.to_string()).expect("raw arguments");
                dispatcher
                    .dispatch(tool_call("host-owned", name, raw.as_ref()))
                    .await
                    .map(|outcome| outcome.result.text_content())
                    .map_err(|error| format!("{error:?}"))
            }
        };

        // The list, and the list under a host's filter that admits all.
        let listed = handle_schedule_tools_call(&service, "meerkat_schedule_list", &json!({}))
            .await
            .expect("list");
        assert_eq!(listed_ids(&listed), Ok(vec![reserved_id.clone()]));
        assert_eq!(listed["page"]["returned"], json!(1));
        let raw = RawValue::from_string("{}".to_string()).expect("raw arguments");
        let filtered = dispatch_schedule_list_where(
            &service,
            tool_call("host-owned", "meerkat_schedule_list", raw.as_ref()),
            &|_| true,
        )
        .await
        .expect("list under a host's filter");
        let filtered: Value =
            serde_json::from_str(&filtered.result.text_content()).expect("the list reply");
        assert_eq!(listed_ids(&filtered), Ok(vec![reserved_id.clone()]));

        // A get.
        let get = |id: &str| {
            let args = json!({ "schedule_id": id });
            let service = &service;
            async move { handle_schedule_tools_call(service, "meerkat_schedule_get", &args).await }
        };
        let nothing = get(&unknown).await.expect_err("an id that names nothing");
        assert_eq!(nothing.code, NOT_FOUND);
        let hidden = get(&owned_id)
            .await
            .expect_err("the host's own schedule is not a caller's to read");
        assert_eq!(wire(&hidden), wire(&nothing));
        assert_eq!(
            dispatched("meerkat_schedule_get", json!({ "schedule_id": owned_id })).await,
            dispatched("meerkat_schedule_get", json!({ "schedule_id": unknown })).await,
        );
        let read = get(&reserved_id)
            .await
            .expect("a schedule on a reserved name is read as before");
        assert_eq!(read["schedule_id"], json!(reserved_id));

        // A page of its occurrences, and one occurrence of it by id.
        let occurrences = service
            .list_occurrences(&owned.schedule_id)
            .await
            .expect("the occurrences of the host's schedule");
        assert!(
            !occurrences.is_empty(),
            "the host's schedule has planned occurrences"
        );
        let page = |id: &str| {
            let args = json!({ "schedule_id": id });
            let service = &service;
            async move {
                handle_schedule_tools_call(service, "meerkat_schedule_occurrences", &args).await
            }
        };
        assert_eq!(
            page(&owned_id)
                .await
                .expect("a page of occurrences")
                .to_string(),
            page(&unknown)
                .await
                .expect("a page of occurrences")
                .to_string(),
        );
        assert_eq!(
            dispatched(
                "meerkat_schedule_occurrences",
                json!({ "schedule_id": owned_id })
            )
            .await,
            dispatched(
                "meerkat_schedule_occurrences",
                json!({ "schedule_id": unknown })
            )
            .await,
        );
        let shown = page(&reserved_id).await.expect("a page of occurrences");
        assert!(
            !shown["occurrences"]
                .as_array()
                .expect("occurrences")
                .is_empty(),
            "the occurrences of a schedule on a reserved name are read as before"
        );
        let occurrence_id = occurrences[0].occurrence_id.to_string();
        let one = |id: &str| {
            let args = json!({ "schedule_id": id, "occurrence_id": occurrence_id });
            let service = &service;
            async move {
                handle_schedule_tools_call(service, "meerkat_schedule_occurrences", &args).await
            }
        };
        let nothing_of_it = one(&unknown)
            .await
            .expect_err("an occurrence of another schedule");
        assert_eq!(nothing_of_it.code, NOT_FOUND);
        let hidden_occurrence = one(&owned_id)
            .await
            .expect_err("an occurrence of the host's own schedule is not a caller's to read");
        assert_eq!(wire(&hidden_occurrence), wire(&nothing_of_it));

        // The host deletes its own schedule through the service; what is
        // left of it is not a caller's to read either.
        let deleted = service
            .delete(&owned.schedule_id)
            .await
            .expect("the host deletes its own schedule");
        assert_eq!(deleted.phase, SchedulePhase::Deleted);
        let hidden = get(&owned_id)
            .await
            .expect_err("a deleted schedule of the host's is not a caller's to read");
        assert_eq!(wire(&hidden), wire(&nothing));
    }

    /// A caller cannot write to a schedule the host keeps as its own, nor
    /// make one. A create on the host-owned name and an update that
    /// retargets a schedule to it are refused as on a reserved name: the
    /// call's arguments, naming the runnable. Any other update, a pause, a
    /// resume and a delete of the host's schedule answer byte for byte as
    /// the same call answers for an id that names nothing, the host's
    /// schedule stays as it was, and the host's judge is not asked about
    /// it. The service's own calls are the host's and are never refused.
    #[tokio::test]
    async fn a_callers_write_to_a_host_owned_schedule_is_refused_as_one_that_does_not_exist() {
        let service = service_with_both_host_classes();
        let owned = hosts_own_schedule(&service, HOST_OWNED).await;
        let owned_id = owned.schedule_id.to_string();
        let unknown = ScheduleId::new().to_string();
        let onto_owned = json!({"target_kind": "host_runnable", "runnable": HOST_OWNED});

        // A create on the name, and a retarget to it.
        let mut request = serde_json::to_value(schedule_request()).expect("valid request");
        request["target"] = onto_owned.clone();
        let refused = handle_schedule_tools_call(&service, "meerkat_schedule_create", &request)
            .await
            .expect_err("a caller's create on a host-owned runnable is refused");
        assert_eq!(refused.code, INVALID_ARGUMENTS);
        assert!(refused.message.contains(HOST_OWNED), "{}", refused.message);
        let ordinary = service
            .create(schedule_request())
            .await
            .expect("an ordinary schedule");
        let refused = handle_schedule_tools_call(
            &service,
            "meerkat_schedule_update",
            &json!({"schedule_id": ordinary.schedule_id, "target": onto_owned}),
        )
        .await
        .expect_err("an update that retargets to a host-owned runnable is refused");
        assert_eq!(refused.code, INVALID_ARGUMENTS);
        assert!(refused.message.contains(HOST_OWNED), "{}", refused.message);
        assert_eq!(
            service.get(&ordinary.schedule_id).await.expect("stored"),
            ordinary,
            "nothing was written"
        );

        // Every other write, on the wire.
        let writes = [
            ("meerkat_schedule_update", json!({"name": "renamed"})),
            ("meerkat_schedule_pause", json!({})),
            ("meerkat_schedule_resume", json!({})),
            ("meerkat_schedule_delete", json!({})),
        ];
        let call = |args: &Value, id: &str| {
            let mut args = args.clone();
            args["schedule_id"] = json!(id);
            args
        };
        for (tool, args) in &writes {
            let nothing = handle_schedule_tools_call(&service, tool, &call(args, &unknown))
                .await
                .expect_err("an id that names nothing");
            assert_eq!(nothing.code, NOT_FOUND, "{tool}");
            let hidden = handle_schedule_tools_call(&service, tool, &call(args, &owned_id))
                .await
                .expect_err("the host's own schedule is not a caller's to write");
            assert_eq!(wire(&hidden), wire(&nothing), "{tool}");
        }
        assert_eq!(
            service.get(&owned.schedule_id).await.expect("stored"),
            owned,
            "the host's schedule is as it was"
        );

        // An update whose target the service refuses before it reads the
        // schedule (the host that judged identity targets stopped) answers
        // alike for both.
        struct VouchingProbe;
        #[async_trait]
        impl crate::ScheduleIdentityTargetProbe for VouchingProbe {
            async fn probe_identity_target(
                &self,
                _binding: &IdentityTargetBinding,
            ) -> Result<crate::IdentityTargetDeliverability, ScheduleDomainError> {
                Ok(crate::IdentityTargetDeliverability::Deliverable)
            }
        }
        let stopped = service_with_both_host_classes();
        let owned_there = hosts_own_schedule(&stopped, HOST_OWNED).await;
        let probe: Arc<dyn crate::ScheduleIdentityTargetProbe> = Arc::new(VouchingProbe);
        stopped.attach_identity_target_probe(&probe);
        drop(probe);
        let to_an_identity =
            serde_json::to_value(TargetBinding::identity(IdentityTargetBinding::resumable(
                "domain:ops",
                ScheduledSessionAction::Prompt {
                    prompt: ContentInput::from("tool surface"),
                    system_prompt: None,
                    render_metadata: None,
                    skill_refs: Vec::new(),
                    additional_instructions: Vec::new(),
                },
            )))
            .expect("an identity target");
        let retarget = |id: String| {
            let args = json!({"schedule_id": id, "target": to_an_identity});
            let stopped = &stopped;
            async move {
                handle_schedule_tools_call(stopped, "meerkat_schedule_update", &args)
                    .await
                    .expect_err("no host judges identity targets")
            }
        };
        let nothing = retarget(unknown.clone()).await;
        assert_eq!(nothing.code, CAPABILITY_UNAVAILABLE);
        assert_eq!(
            wire(&retarget(owned_there.schedule_id.to_string()).await),
            wire(&nothing)
        );

        // Through an agent's dispatch, in a session's turn, over a host
        // whose judge finds every target out of reach: the judge is not
        // asked about the host's schedule, and the answer is the one for an
        // id that names nothing.
        let (judged, judge, tools) = judged_tools(crate::ScheduleWriteVerdict::OutOfReach);
        judged.reserve_host_owned_runnable(
            crate::HostRunnableName::parse(HOST_OWNED).expect("runnable name"),
        );
        let owned_here = hosts_own_schedule(&judged, HOST_OWNED).await;
        let writer = SessionId::new();
        for (tool, args) in &writes {
            let nothing = judged_call(&tools, &turn_of(&writer), tool, call(args, &unknown))
                .await
                .expect_err("an id that names nothing");
            let hidden = judged_call(
                &tools,
                &turn_of(&writer),
                tool,
                call(args, &owned_here.schedule_id.to_string()),
            )
            .await
            .expect_err("the host's own schedule is not a caller's to write");
            assert_eq!(format!("{hidden:?}"), format!("{nothing:?}"), "{tool}");
        }
        assert!(
            judge.asked().is_empty(),
            "the judge is not asked about the host's own schedule: {:?}",
            judge.asked()
        );
        assert_eq!(
            judged.get(&owned_here.schedule_id).await.expect("stored"),
            owned_here,
            "the host's schedule is as it was"
        );

        // The host's own calls go through the service and are never
        // refused: it revises, pauses, resumes and deletes its schedule.
        let revised = service
            .update(
                &owned.schedule_id,
                UpdateScheduleRequest {
                    trigger: Some(TriggerSpec::Once {
                        due_at_utc: Utc::now() + Duration::hours(1),
                    }),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("the host revises its own schedule");
        assert!(revised.revision > owned.revision);
        service
            .pause(&owned.schedule_id)
            .await
            .expect("the host pauses its own schedule");
        service
            .resume(&owned.schedule_id)
            .await
            .expect("the host resumes its own schedule");
        let deleted = service
            .delete(&owned.schedule_id)
            .await
            .expect("the host deletes its own schedule");
        assert_eq!(deleted.phase, SchedulePhase::Deleted);
    }

    /// A schedule on a name the host only reserved stays a caller's: the
    /// tools read it, update it without a new target, pause it, resume it
    /// and delete it, as they do any schedule.
    #[tokio::test]
    async fn a_schedule_on_a_reserved_runnable_stays_a_callers_to_pause_and_delete() {
        let service = service_with_both_host_classes();
        let reserved = hosts_own_schedule(&service, HOST_RESERVED).await;
        let id = json!({ "schedule_id": reserved.schedule_id });
        let renamed = handle_schedule_tools_call(
            &service,
            "meerkat_schedule_update",
            &json!({"schedule_id": reserved.schedule_id, "name": "renamed"}),
        )
        .await
        .expect("an update that writes no target");
        assert_eq!(renamed["name"], json!("renamed"));
        let paused = handle_schedule_tools_call(&service, "meerkat_schedule_pause", &id)
            .await
            .expect("pause");
        assert_eq!(paused["phase"], json!("paused"));
        let resumed = handle_schedule_tools_call(&service, "meerkat_schedule_resume", &id)
            .await
            .expect("resume");
        assert_eq!(resumed["phase"], json!("active"));
        let deleted = handle_schedule_tools_call(&service, "meerkat_schedule_delete", &id)
            .await
            .expect("delete");
        assert_eq!(deleted["phase"], json!("deleted"));
    }
}
