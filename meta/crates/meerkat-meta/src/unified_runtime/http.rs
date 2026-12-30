//! HTTP server and route assembly for the unified runtime.

use std::sync::Arc;
use std::time::Duration;

use axum::http::{HeaderMap, header};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use futures::StreamExt;
use meerkat_core::comms::EventStream;

use crate::console_aggregator::{
    ConsoleVisibilityPolicy, MetaConsoleAggregator, NestedMobListing,
    stock_console_visibility_policy,
};
use crate::http_console::{
    console_frontend_router, console_json_router_with_runtime_events_and_policy,
};
use crate::http_flow_editor::protected_flow_editor_router_with_runtime_catalog;
use crate::http_sse::{
    agent_events_sse_router_of_resolved_mobs, mob_events_sse_router_of_resolved_mobs,
    mob_structural_events_sse_router_of_resolved_mobs, workgraph_facts_sse_router_of_resolved_mobs,
};
use crate::runtime::RuntimeDecisionState;
use tokio::sync::Semaphore;
use tower::limit::GlobalConcurrencyLimitLayer;

use super::UnifiedRuntime;

/// The `/healthz` answer: `ok` as plain text, the liveness probe's answer,
/// and a JSON summary on request. The summary's `status` is `degraded` while
/// Core holds restored members broken (`broken_member_count` counts them and
/// names none: a probe's reader is no audience of any member), while the mob
/// holds agents whose stored record this build cannot read
/// (`unreadable_identity_count` counts them and names none, for the same
/// reason), while the identity runtime's lifecycle projection is off
/// or keeps failing (`lifecycle_projection` says which, and why), as it is
/// when the host's detached job projection says so, and `unreadable` when
/// that projection says so. `lifecycle_projection` also names the journal
/// events whose side effects a stopped predecessor still owes, while they
/// drain. Only the JSON summary reads the broken members and the count of
/// the agents whose record cannot be read; a count that could not be read
/// (`None`) changes nothing in the summary.
///
/// `missing_trust_count` is the number of entries the gateway's start
/// reported of the trust it is missing (`None` before a start has reported,
/// and on a runtime no gateway start reports for). The summary carries it as
/// a count that names nothing, when it is above zero, and its `status` is
/// not changed for it: missing trust is a report, and what the start found
/// stays what it found until the next start. A read of the recorded links
/// that the store refused is no entry and is not counted: the start's own
/// report says that it does not know.
async fn healthz_response(
    headers: HeaderMap,
    job_health_projection: Arc<std::sync::RwLock<Option<serde_json::Value>>>,
    broken_members: impl std::future::Future<Output = Vec<(meerkat_mob::AgentIdentity, String)>>,
    unreadable_identities: impl std::future::Future<Output = Option<usize>>,
    lifecycle_projection: Option<crate::identity_first::LifecycleProjectionStatus>,
    missing_trust_count: Option<usize>,
) -> axum::response::Response {
    if !wants_health_summary(&headers) {
        return "ok".into_response();
    }
    let broken_members = broken_members.await;
    let unreadable_identities = unreadable_identities.await;
    let projection = job_health_projection
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let mut public_projection = projection.map_or_else(
        || {
            serde_json::json!({
                "status": "ok",
                "detached_jobs": null
            })
        },
        |projection| {
            serde_json::json!({
                "status": projection
                    .get("status")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!("ok")),
                "detached_jobs": projection
                    .get("detached_jobs")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null)
            })
        },
    );
    if !broken_members.is_empty() {
        // The worse of the two: a job health that is already unreadable
        // stays unreadable. The summary counts the broken members and names
        // none: a health probe's reader is no audience of any member.
        if public_projection["status"] != "unreadable" {
            public_projection["status"] = serde_json::json!("degraded");
        }
        public_projection["broken_member_count"] = serde_json::json!(broken_members.len());
    }
    if let Some(count) = unreadable_identities.filter(|count| *count > 0) {
        // An agent whose record cannot be read is out of service, as a
        // broken member is: the summary counts them and names none.
        if public_projection["status"] != "unreadable" {
            public_projection["status"] = serde_json::json!("degraded");
        }
        public_projection["unreadable_identity_count"] = serde_json::json!(count);
    }
    if let Some(lifecycle_projection) =
        lifecycle_projection.filter(|status| status.degraded() || status.owed_events > 0)
    {
        if lifecycle_projection.degraded() && public_projection["status"] != "unreadable" {
            public_projection["status"] = serde_json::json!("degraded");
        }
        public_projection["lifecycle_projection"] =
            serde_json::to_value(&lifecycle_projection).unwrap_or(serde_json::Value::Null);
    }
    if let Some(count) = missing_trust_count.filter(|count| *count > 0) {
        // A count and no name: a probe's reader is no audience of a path,
        // a paired host's key or a link's members. The status is left as
        // it is: the report says what the start found, not that the
        // gateway is out of service.
        public_projection["missing_trust_count"] = serde_json::json!(count);
    }
    Json(public_projection).into_response()
}

/// Whether a `/healthz` request asks for the JSON summary rather than the
/// plain liveness answer.
fn wants_health_summary(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(',')
                .any(|item| item.trim().starts_with("application/json"))
        })
}

/// The open Console's Host check on `/healthz`: the plain liveness answer
/// serves any host, since a container probe names its pod or service rather
/// than the console, while the JSON summary describes the runtime's health,
/// so it answers only the hosts the listener serves.
async fn refuse_foreign_host_for_health_summary(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if wants_health_summary(request.headers()) {
        crate::http_console::refuse_foreign_host(request, next).await
    } else {
        next.run(request).await
    }
}

/// Core's broken members on the wire, in the gateway's init result and in
/// `meta/status`: each member's public alias and Core's reason, and
/// MobMachine's stable refusal code when it recorded one. The code is
/// advisory and absent for most causes.
pub(crate) fn broken_members_json(
    broken_members: &[crate::mob_handle_runtime::BrokenMember],
) -> serde_json::Value {
    serde_json::Value::Array(
        broken_members
            .iter()
            .map(|broken| {
                let mut entry = serde_json::json!({
                    "member_id": crate::member_comms_id::runtime_alias_str(broken.member.as_str()),
                    "error": broken.reason,
                });
                if let Some(code) = &broken.code {
                    entry["code"] = serde_json::json!(code);
                }
                entry
            })
            .collect(),
    )
}

/// The members whose wake is being retried on the wire, in the gateway's
/// init result and in `meta/status`: each member's public alias and
/// MobMachine's kind of the retryable failure its last wake ended with
/// (`resume_gate_unavailable`, `hosting_claim_held`, `wake_timed_out` or
/// `build_preparation_refused`). A kind, never the failure's text.
pub(crate) fn retrying_members_json(
    retrying_members: &[crate::mob_handle_runtime::RetryingMember],
) -> serde_json::Value {
    serde_json::Value::Array(
        retrying_members
            .iter()
            .map(|retrying| {
                serde_json::json!({
                    "member_id": crate::member_comms_id::runtime_alias_str(retrying.member.as_str()),
                    "kind": retrying.kind,
                })
            })
            .collect(),
    )
}

/// Write the members whose last wake ended retryable into `result`, a
/// `meta/status` result or the gateway's init result: `retrying_members`
/// when the mob holds one and nothing when it holds none, so a result that
/// names none is the result it always was. A list Core refused is said to
/// be unknown (`retrying_members_error`), never written as empty.
pub(crate) fn write_retrying_members(
    result: &mut serde_json::Value,
    retrying_members: &Result<
        Vec<crate::mob_handle_runtime::RetryingMember>,
        meerkat_mob::MobError,
    >,
) {
    match retrying_members {
        Ok(retrying) if retrying.is_empty() => {}
        Ok(retrying) => {
            result["retrying_members"] = retrying_members_json(retrying);
        }
        Err(error) => {
            result["retrying_members_error"] = serde_json::Value::String(error.to_string());
        }
    }
}

/// The most broken members the gateway's ready-time warning names, and the
/// most it then writes a line of its own for, with the member's reason; it
/// counts the rest.
pub(crate) const READY_WARNING_NAMED_MEMBERS: usize = 8;

/// The names of the broken members for the gateway's ready-time warning:
/// the public alias of the first [`READY_WARNING_NAMED_MEMBERS`], then how
/// many more there are. Names only here: the reason of each member it names
/// is written after the warning in a line of that member's own, and no
/// member content is written in either.
pub(crate) fn broken_member_names_for_log(
    broken_members: &[crate::mob_handle_runtime::BrokenMember],
) -> String {
    ready_warning_names(broken_members.iter().map(|broken| broken.member.as_str()))
}

/// The names of the members whose wake is being retried for the gateway's
/// ready-time warning, bounded as the broken members' names are.
pub(crate) fn retrying_member_names_for_log(
    retrying_members: &[crate::mob_handle_runtime::RetryingMember],
) -> String {
    ready_warning_names(
        retrying_members
            .iter()
            .map(|retrying| retrying.member.as_str()),
    )
}

/// The public alias of the first [`READY_WARNING_NAMED_MEMBERS`] of
/// `member_ids`, then how many more there are.
fn ready_warning_names<'a>(member_ids: impl ExactSizeIterator<Item = &'a str>) -> String {
    let count = member_ids.len();
    let named = member_ids
        .take(READY_WARNING_NAMED_MEMBERS)
        .map(crate::member_comms_id::runtime_alias_str)
        .collect::<Vec<_>>()
        .join(", ");
    match count.checked_sub(READY_WARNING_NAMED_MEMBERS) {
        Some(more) if more > 0 => format!("{named} and {more} more"),
        _ => named,
    }
}

/// The agents whose stored record this build cannot read on the wire, in
/// the gateway's init result and in `meta/status`: each agent's public
/// alias, and as `detail` what its row in the mob's identity store says of
/// why it does not read, when the row said so.
pub(crate) fn unreadable_identities_json(
    unreadable: &[crate::mob_handle_runtime::UnreadableIdentity],
) -> serde_json::Value {
    serde_json::Value::Array(
        unreadable
            .iter()
            .map(|identity| {
                let mut entry = serde_json::json!({
                    "identity": crate::member_comms_id::runtime_alias_str(identity.member.as_str()),
                });
                if let Some(detail) = &identity.detail {
                    entry["detail"] = serde_json::json!(detail);
                }
                entry
            })
            .collect(),
    )
}

/// The names of the agents whose stored record this build cannot read, for
/// the gateway's ready-time warning: the public alias of the first
/// [`READY_WARNING_NAMED_MEMBERS`], then how many more there are. Names
/// only: nothing of what a row says.
pub(crate) fn unreadable_identity_names_for_log(
    unreadable: &[crate::mob_handle_runtime::UnreadableIdentity],
) -> String {
    ready_warning_names(unreadable.iter().map(|identity| identity.member.as_str()))
}

/// Default cap on the requests the stock reference app router serves at once.
///
/// The cap counts handlers in flight. A request holds its permit until its
/// response is produced, so an SSE stream runs without one once its headers
/// are sent, and a WebSocket upgrade holds one only until its 101 response. A
/// request over the cap waits for a permit, and nothing bounds how many
/// requests wait. The cap limits neither connections nor open SSE or
/// WebSocket streams, so a flood of connections still needs an outer limit or
/// timeout.
///
/// One set of permits covers every route and connection of a router the
/// public builders return, including the live WebSocket door that
/// `build_reference_app_router_with_live` mounts. The stock `rpc_gateway` puts
/// the host's routes and its live door under the same permits. Each built
/// router has its own permits, and routes an embedding host merges into a
/// returned router are outside them. Hosts that wrap Meta in their own axum
/// service may still choose a different outer limit, but the reference router
/// itself defaults to a ceiling high enough for real console usage.
pub const DEFAULT_REFERENCE_APP_MAX_CONCURRENT_REQUESTS: usize = 1024;

/// The reference app's bound on requests in flight: one set of permits for
/// every group of routes the app serves.
///
/// axum applies a `Router::layer` to every route on its own, and again for
/// every connection a handler route is served on. tower's
/// `ConcurrencyLimitLayer` makes new permits each time, so its bound held per
/// route and per connection; this bound shares its permits with every
/// application. Apply it to each group of routes before merging the group
/// into the app.
#[derive(Clone, Debug)]
pub(crate) struct ReferenceAppRequestBound {
    permits: Arc<Semaphore>,
}

impl ReferenceAppRequestBound {
    pub(crate) fn new(max_concurrent_requests: usize) -> Self {
        Self {
            permits: Arc::new(Semaphore::new(max_concurrent_requests)),
        }
    }

    /// Put `routes` under this bound.
    pub(crate) fn apply(&self, routes: Router) -> Router {
        routes.layer(GlobalConcurrencyLimitLayer::with_semaphore(Arc::clone(
            &self.permits,
        )))
    }
}

impl Default for ReferenceAppRequestBound {
    fn default() -> Self {
        Self::new(DEFAULT_REFERENCE_APP_MAX_CONCURRENT_REQUESTS)
    }
}

/// A runtime alias that is stale, or names no identity, has no member
/// stream to open: it answers as a missing member, not an internal error.
fn agent_event_target_error(
    agent_id: &str,
    error: crate::identity_first::IdentityRuntimeError,
) -> crate::MobRuntimeError {
    use crate::identity_first::IdentityRuntimeError;
    let missing = matches!(
        error,
        IdentityRuntimeError::StaleRuntimeAlias { .. } | IdentityRuntimeError::UnknownIdentity(_)
    ) || (crate::member_comms_id::is_reserved_generated_alias(agent_id)
        && matches!(error, IdentityRuntimeError::Internal(_)));
    if missing {
        crate::MobRuntimeError::Mob(meerkat_mob::MobError::MemberNotFound(
            meerkat_mob::AgentIdentity::from(agent_id),
        ))
    } else {
        crate::MobRuntimeError::InvalidConfig(error.to_string())
    }
}

async fn resolve_agent_event_member_id(
    handle: &meerkat_mob::MobHandle,
    agent_id: &str,
) -> meerkat_mob::ids::AgentIdentity {
    let direct = crate::member_comms_id::mob_member_id(agent_id);
    if handle.get_member(&direct).await.ok().flatten().is_some() {
        return direct;
    }
    handle
        .list_members_including_retiring()
        .await
        .into_iter()
        .find(|entry| {
            crate::member_comms_id::resolve_member_identity(
                handle,
                &entry.agent_identity,
                &entry.labels,
            )
            .is_some_and(|identity| identity == agent_id)
        })
        .map(|entry| entry.agent_identity)
        .unwrap_or(direct)
}

/// Whether a per-agent event subscription still belongs to the identity life
/// it was opened on: Meta still lists the identity, and Core's last binding of
/// it still names the session the subscription was opened on.
///
/// A retire keeps the binding (the next wake resumes the same session), so it
/// ends nothing. A reset, a delete or a respawn that mints a session moves the
/// binding to another session; a roster removal unregisters the identity; a
/// mob reset or destroy leaves no binding. Each of those ends the
/// subscription, and so does a read Core cannot answer.
async fn identity_event_session_is_current(
    identity_runtime: &crate::identity_first::IdentityRuntime,
    identity: &crate::identity_first::AgentIdentity,
    session: &meerkat_core::SessionId,
) -> bool {
    identity_runtime
        .status(identity)
        .await
        .is_ok_and(|status| status.session_id.as_ref() == Some(session))
}

/// Keep a per-agent event subscription bound to the identity life that was
/// current when the HTTP request was admitted: the session Core bound the
/// identity to ([`identity_event_session_is_current`]). Output from another
/// session, which the lower-plane stream can still deliver after a reset,
/// never reaches the subscriber under the identity's name.
fn session_authoritative_agent_event_stream(
    mut event_stream: EventStream,
    attached_epoch: Option<
        Arc<std::sync::OnceLock<Option<meerkat_core::comms::SessionEventEpoch>>>,
    >,
    mut identity_events: tokio::sync::broadcast::Receiver<
        crate::identity_first::runtime::IdentityEvent,
    >,
    // The stream is handed to the HTTP client: it holds the owning view.
    identity_runtime: crate::identity_first::PublicIdentityRuntime,
    identity: crate::identity_first::AgentIdentity,
    session: meerkat_core::SessionId,
) -> EventStream {
    Box::pin(async_stream::stream! {
        // Every check reads and folds Core's whole member journal, so it runs
        // on the identity's lifecycle events and on this backstop tick, not
        // per payload: the tick also catches a change no verb of this
        // runtime announces (Core's reconciler, a mob reset), and it closes
        // an otherwise idle connection. Once a second is enough for that:
        // the per-payload session check below already stops another
        // session's output before it is forwarded.
        let mut authority_check = tokio::time::interval(Duration::from_secs(1));
        authority_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            // A stream still waiting for its member to wake skips the
            // backstop, so a waiting connection folds no journal each second:
            // nothing reaches its subscriber before the attach, and the
            // waiting stream itself ends when Core refuses the member. The
            // lifecycle events still check it, and the backstop starts with
            // the attach (its first tick is due at once).
            let attached = attached_epoch
                .as_ref()
                .is_none_or(|attached| attached.get().is_some());
            tokio::select! {
                // Prefer lifecycle invalidation and the due backstop over a
                // lower-plane event ready in the same scheduler turn.
                biased;
                lifecycle = identity_events.recv() => {
                    match lifecycle {
                        Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            if !identity_event_session_is_current(
                                &identity_runtime,
                                &identity,
                                &session,
                            )
                            .await
                            {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                _ = authority_check.tick(), if attached => {
                    if !identity_event_session_is_current(
                        &identity_runtime,
                        &identity,
                        &session,
                    )
                    .await
                    {
                        break;
                    }
                }
                event = event_stream.next() => {
                    let Some(event) = event else {
                        break;
                    };
                    // A payload another session emitted belongs to another
                    // life of the identity: the subscription ends before it.
                    if let meerkat_core::event::EventSourceIdentity::Session { session_id } =
                        &event.source
                        && *session_id != session
                    {
                        break;
                    }
                    yield event;
                }
            }
        }
    })
}

impl UnifiedRuntime {
    /// Establish the host-wide console payload policy before building views.
    /// Redaction applies before persistence and broadcast. Identity and member
    /// visibility remain per-view, so a restricted view cannot erase another
    /// authorized view's history. A later call cannot replace this owner policy.
    pub fn initialize_console_projection_with_policy(
        &self,
        policy: Arc<dyn ConsoleVisibilityPolicy>,
    ) -> Result<(), &'static str> {
        let mut initialized = false;
        self.console_projection.get_or_init(|| {
            initialized = true;
            self.create_console_projection(policy)
        });
        if initialized {
            Ok(())
        } else {
            Err("console projection policy is already initialized")
        }
    }

    fn create_console_projection(
        &self,
        policy: Arc<dyn ConsoleVisibilityPolicy>,
    ) -> MetaConsoleAggregator {
        struct HostPayloadPolicy(Arc<dyn ConsoleVisibilityPolicy>);
        impl ConsoleVisibilityPolicy for HostPayloadPolicy {
            fn redact_payload(
                &self,
                frame: &crate::console_aggregator::NewConsoleFrame,
            ) -> Option<serde_json::Value> {
                self.0.redact_payload(frame)
            }
        }
        // The runtime's own projection is a back-edge: it holds the observer
        // mob runtime and the non-owning identity runtime.
        let store = self.console_log_store();
        // The store is told the host's default mob before it is given a
        // frame: the launch's mob, which the runtime holds without loading
        // any mob. A store that was told reads that mob's id as no mob, the
        // second line behind the rule that the default mob's frames are
        // named with no mob. A store that cannot be told, or was told
        // another mob, keeps a frame under the mob the frame names: said
        // once, loudly, with both mobs in the store's own words.
        let default_mob = crate::member_key::DefaultMob::new(self.default_mob().mob_id().clone());
        if let Err(error) = store.bind_default_mob(&default_mob) {
            tracing::warn!(
                default_mob = %default_mob.mob_id(),
                %error,
                "the console log store was not told the host's default mob: it reads that \
                 mob's id as another mob's, and the default mob's frames keep one key only \
                 because they are named with no mob"
            );
        }
        let payload_policy: Arc<dyn ConsoleVisibilityPolicy> = Arc::new(HostPayloadPolicy(policy));
        let aggregator = MetaConsoleAggregator::new(store);
        // The console is told the host's default mob too: a send that names
        // that mob by its id is the default mob's send.
        aggregator.tell_default_mob(default_mob);
        aggregator.register_runtime_handles_with_policy(
            "default",
            "",
            self.default_mob().mob_runtime.clone(),
            self.default_mob()
                .identity_first_context
                .get()
                .map(|context| Arc::clone(&context.runtime)),
            self.console_events(),
            Arc::clone(&payload_policy),
        );
        // The console events of the mobs the host serves beside its default
        // mob are frames of the same log, each under its mob: the entries
        // the table holds register now, each later one when it is made.
        self.other_mobs()
            .console_projection_built(aggregator.clone(), payload_policy);
        // The host's retention of the console log: declared on the
        // projection that owns the log, and run from here on. A candidate
        // launch counts and removes nothing.
        if let Some(retention) = self.console_log_retention {
            match aggregator.declare_log_retention(retention, self.console_log_retention_mode()) {
                Ok(()) => aggregator.spawn_log_retention_runs(),
                Err(error) => tracing::error!(
                    %error,
                    retention_ms = retention.retention_ms(),
                    "the console log retention this runtime declares is not applied: nothing \
                     is removed from the console log"
                ),
            }
        }
        aggregator
    }

    /// Settle, from native admission evidence, the console sends a previous
    /// process accepted but did not see settle. Bounded and evidence only: a
    /// send whose input the runtime admitted is settled delivered; nothing
    /// is dispatched or failed. Gateways run it once at startup, after
    /// building the console router and before serving it. A runtime whose
    /// console projection was never built has nothing to settle. A candidate
    /// launch settles none: it logs how many it leaves to the authoritative
    /// launch.
    pub async fn reconcile_interrupted_console_sends(&self) {
        let Some(projection) = self.console_projection.get() else {
            return;
        };
        // A settlement writes the Console store the authoritative launch
        // reads, and that launch settles the sends at its own startup.
        if !self.speaks_for_composition() {
            let unsettled = projection.unsettled_send_count().await;
            tracing::warn!(
                unsettled,
                first_page_only = true,
                "candidate launch census: leaves unsettled console sends to the authoritative launch"
            );
            return;
        }
        let outcome = projection.reconcile_interrupted_sends().await;
        if outcome.examined > 0 {
            tracing::info!(
                examined = outcome.examined,
                delivered = outcome.delivered,
                lost = outcome.lost,
                completed = outcome.completed,
                "reconciled the first page of interrupted console sends"
            );
        }
    }

    pub fn build_console_json_router(&self, decisions: RuntimeDecisionState) -> Router {
        self.build_console_json_router_with_policy(
            decisions,
            stock_console_visibility_policy(NestedMobListing::default()),
        )
    }

    pub fn build_console_json_router_with_policy(
        &self,
        decisions: RuntimeDecisionState,
        visibility_policy: Arc<dyn ConsoleVisibilityPolicy>,
    ) -> Router {
        // Existing single-policy hosts keep ingestion redaction. Hosts serving
        // different views can initialize an explicit host policy first.
        let projection = self
            .console_projection
            .get_or_init(|| self.create_console_projection(visibility_policy.clone()));
        let view = projection.policy_view(visibility_policy.clone());
        // A console schedule fires as a send through this Console's own send
        // path (`crate::console_schedules`); the router built last installs
        // it, and the runtime clears it when this projection is replaced and
        // at shutdown. Every part is the runtime's own non-owning back-edge:
        // the mob's observer, never its public owner.
        self.console_schedule_doors().install(Arc::new(
            crate::http_console::schedules::ConsoleSendDoor {
                decisions: decisions.clone(),
                runtime: self.default_mob().mob_runtime.clone(),
                aggregator: view.clone(),
                access: self.access_controller().cloned(),
                identity_runtime: self.identity_runtime_ref().cloned(),
                console_events: self.console_events(),
                governed_ingress: self.console_governed_ingress.clone(),
                session_fences: self.console_session_fences().clone(),
            },
        ));
        // The router is returned to the host: it holds the public owners.
        console_json_router_with_runtime_events_and_policy(
            decisions,
            self.mob_runtime().clone(),
            Some(self.module_runtime_handle()),
            self.contact_directory.clone(),
            self.event_log_store(),
            self.gateway_peer_keys().map(|keys| (*keys).clone()),
            Some(self.console_events()),
            Some(self.console_log_store()),
            Some(self.mob_events_store()),
            Some(Arc::clone(self.metadata_table())),
            self.identity_runtime(),
            visibility_policy,
            self.access_controller().cloned(),
            self.memory_panel_store(),
            self.console_identity_roster(),
            self.workgraph_service(),
            Some(self.topology_runtime_handle()),
            Some(Arc::clone(&self.job_health_projection)),
            Some(view),
            self.console_governed_ingress.clone(),
            self.console_session_fences().clone(),
            self.mob_announcements_slot(),
            self.durable_decisions().clone(),
            self.console_audit_log(),
            self.console_attention(),
            self.console_allowed_origins().clone(),
            self.console_listed_gateways().clone(),
            self.console_mcp_door,
        )
        // The console's request doors resolve the mob a request addresses
        // with this resolver: they hold no runtime.
        .layer(axum::Extension(self.mob_resolver()))
    }

    /// Resolves Console viewers for host routes served beside the console,
    /// with the same decisions and access controller as the console router
    /// built from `decisions`.
    pub fn console_viewer_resolver(
        &self,
        decisions: &RuntimeDecisionState,
    ) -> crate::http_console::ConsoleViewerResolver {
        crate::http_console::ConsoleViewerResolver::new(
            decisions.clone(),
            self.access_controller().cloned(),
        )
        .with_session_fences(self.console_session_fences().clone())
    }

    /// The Console's stock send gate for a host route that prepares a
    /// Console send (see [`crate::http_console::ConsoleSendPrecheck`]): the
    /// same decisions, live roster and access controller as the console
    /// router built from `decisions`.
    pub fn console_send_precheck(
        &self,
        decisions: &RuntimeDecisionState,
    ) -> crate::http_console::ConsoleSendPrecheck {
        crate::http_console::ConsoleSendPrecheck::new(
            decisions.clone(),
            Some(self.mob_runtime().clone()),
            self.access_controller().cloned(),
        )
        .with_identity_runtime(self.identity_runtime_ref().cloned())
    }

    pub fn build_console_frontend_router(&self) -> Router {
        console_frontend_router()
    }

    pub fn build_reference_app_router(&self, decisions: RuntimeDecisionState) -> Router {
        self.reference_app_router_under(
            decisions,
            &ReferenceAppRequestBound::default(),
            NestedMobListing::default(),
        )
    }

    /// [`Self::build_reference_app_router`] under `bound`, for a caller that
    /// merges more routes into the same app (see [`ReferenceAppRequestBound`]),
    /// with the stock console listing nested mobs or not as `nested_mobs`
    /// says.
    pub(crate) fn reference_app_router_under(
        &self,
        decisions: RuntimeDecisionState,
        bound: &ReferenceAppRequestBound,
        nested_mobs: NestedMobListing,
    ) -> Router {
        bound.apply(
            self.reference_app_routes(decisions, stock_console_visibility_policy(nested_mobs)),
        )
    }

    /// The reference router plus the live doors the builder registered.
    ///
    /// Composes the live doors once ([`UnifiedRuntime::compose_live`]), then
    /// mounts them beside the console: the console voice controller as the
    /// request extension the console RPC reads, and the live WebSocket
    /// router (`/live/ws`) when the external channel is registered. An
    /// embedder that serves this router on its own listener gets the same
    /// surface the gateway binaries expose.
    ///
    /// Fails closed when console voice is composed but
    /// `decisions.console.require_app_auth` is false: the controller serves
    /// only authenticated principals, and an open console would report voice
    /// as unavailable with no diagnostic. Without a registered live door the
    /// result equals [`Self::build_reference_app_router`]. The live door
    /// shares the console's request bound.
    pub async fn build_reference_app_router_with_live(
        self: &Arc<Self>,
        decisions: RuntimeDecisionState,
    ) -> Result<Router, super::live_compose::LiveComposeError> {
        let composition = self.compose_live().await?;
        #[cfg(feature = "openai-live")]
        if composition
            .as_ref()
            .is_some_and(|composition| composition.console_voice().is_some())
            && !decisions.console.require_app_auth
        {
            return Err(super::live_compose::LiveComposeError::ConsoleVoiceRequiresAppAuth);
        }
        let bound = ReferenceAppRequestBound::default();
        let router =
            self.reference_app_router_under(decisions, &bound, NestedMobListing::default());
        let Some(composition) = composition else {
            return Ok(router);
        };
        let router = if composition.external_handler().is_some() {
            router.merge(bound.apply(meerkat_live::live_ws_router(Arc::clone(
                &composition.context().ws_state,
            ))))
        } else {
            router
        };
        #[cfg(feature = "openai-live")]
        let router = match composition.console_voice() {
            Some(controller) => router.layer(axum::Extension(controller.clone())),
            None => router,
        };
        Ok(router)
    }

    pub fn build_reference_app_router_with_console_visibility_policy(
        &self,
        decisions: RuntimeDecisionState,
        visibility_policy: Arc<dyn ConsoleVisibilityPolicy>,
    ) -> Router {
        ReferenceAppRequestBound::default()
            .apply(self.reference_app_routes(decisions, visibility_policy))
    }

    /// The reference app's routes, before its request bound.
    fn reference_app_routes(
        &self,
        decisions: RuntimeDecisionState,
        visibility_policy: Arc<dyn ConsoleVisibilityPolicy>,
    ) -> Router {
        // The router is returned to the host: the resolver layered over
        // the stream routes holds the launch mob's public owner.
        // Every SSE route shares the same `RuntimeDecisionState` the
        // console RPC route uses: when `require_app_auth` is on, requests
        // must carry a valid bearer / auth_token. Pre-fix, only the
        // structural-events route gated; tier-2 (`/agents/{id}/events`)
        // and tier-3 (`/mob/events`) shipped unauthenticated.
        let flow_editor_decisions = decisions.clone();
        // An open Console answers only requests addressed to a host its
        // listener serves (the console's JSON routes check that themselves);
        // the plain health probe answers whatever host it names, the health
        // summary only the served ones.
        let open_console = crate::gateway_composition::ConsoleAuthPosture::of(&decisions)
            == crate::gateway_composition::ConsoleAuthPosture::Open;
        let flow_editor_runtime_catalog = self.mobpack_runtime_catalog_state_snapshot();
        let flow_editor_host_deploy = self.flow_editor_host_deploy;
        let sse_decisions_a = decisions.clone();
        let sse_decisions_b = decisions.clone();
        let sse_decisions_c = decisions.clone();
        let sse_decisions_d = decisions.clone();
        let access = self.access_controller().cloned();
        let agent_sse_visibility_policy = visibility_policy.clone();
        let mob_sse_visibility_policy = visibility_policy.clone();
        let structural_sse_visibility_policy = visibility_policy.clone();
        let job_health_projection = Arc::clone(&self.job_health_projection);
        let health_runtime = self.mob_runtime().clone();
        // Late-bound: a gateway installs its identity runtime after the
        // router is built.
        let health_identity_runtime = Arc::clone(self.default_mob().identity_plane.slot());
        // Late-bound too: the gateway's start reports the trust it is
        // missing after the router is built.
        let health_missing_trust = Arc::clone(&self.start_missing_trust);
        let health: Router = Router::new().route(
            "/healthz",
            get(move |headers: HeaderMap| {
                let job_health_projection = Arc::clone(&job_health_projection);
                let health_runtime = health_runtime.clone();
                let lifecycle_projection = health_identity_runtime
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_ref()
                    .map(|identities| identities.lifecycle_projection_status());
                let missing_trust_count = health_missing_trust
                    .get()
                    .map(|report| report.entries.len());
                async move {
                    let census_runtime = health_runtime.clone();
                    let broken_members = async move {
                        crate::mob_handle_runtime::broken_members_of(&health_runtime.handle()).await
                    };
                    // Core's census of the machine state the mob's actor
                    // last published: no store read, and no member is built
                    // or woken. A census Core refuses is no count.
                    let unreadable_identities = async move {
                        census_runtime
                            .handle()
                            .identity_census()
                            .ok()
                            .map(|census| census.unreadable)
                    };
                    healthz_response(
                        headers,
                        job_health_projection,
                        broken_members,
                        unreadable_identities,
                        lifecycle_projection,
                        missing_trust_count,
                    )
                    .await
                }
            }),
        );
        let health = if open_console {
            health.route_layer(axum::middleware::from_fn(
                refuse_foreign_host_for_health_summary,
            ))
        } else {
            health
        };
        let console = Router::new()
            .merge(self.build_console_frontend_router())
            .merge(protected_flow_editor_router_with_runtime_catalog(
                flow_editor_decisions,
                flow_editor_runtime_catalog,
                access.clone(),
                flow_editor_host_deploy,
                self.console_session_fences().clone(),
                (!self.speaks_for_composition()).then(|| {
                    crate::http_flow_editor::FlowEditorCandidate {
                        state_dir: self
                            .resolved_storage()
                            .and_then(|storage| storage.state_dir),
                    }
                }),
                self.has_explicit_provider_credentials(),
                self.console_audit_log(),
            ))
            // The four event streams read the mob a request names: each
            // route resolves it with the resolver layered below and reads
            // that mob's handles, so nothing here is captured for the
            // launch mob.
            .merge(agent_events_sse_router_of_resolved_mobs(
                Arc::new(move |resolved, agent_id, cursor| {
                    let runtime = resolved.mob_runtime().clone();
                    let identity_runtime = resolved.identity_runtime();
                    Box::pin(async move {
                        let agent_id =
                            crate::member_comms_id::runtime_alias_str(&agent_id).into_owned();
                        let handle = runtime.handle();
                        let target = if let Some(identity_runtime) = identity_runtime.as_ref() {
                            identity_runtime
                                .runtime()
                                .member_alias_lifecycle_target(&agent_id)
                                .await
                                .map_err(|error| agent_event_target_error(&agent_id, error))?
                        } else {
                            None
                        };
                        if let Some(target) = target {
                            let Some(authority_runtime) = identity_runtime.clone() else {
                                return Err(crate::MobRuntimeError::InvalidConfig(
                                    "identity event target resolved without identity runtime"
                                        .to_string(),
                                ));
                            };
                            let authority_identity = authority_runtime
                                .identity_for_member_mutation(&agent_id)
                                .await
                                .map_err(|error| {
                                    crate::MobRuntimeError::InvalidConfig(format!(
                                        "identity event target refused before subscription: {agent_id}: {error}"
                                    ))
                                })?
                                .ok_or_else(|| {
                                    crate::MobRuntimeError::InvalidConfig(format!(
                                        "identity event target lost authority before subscription: {agent_id}"
                                    ))
                                })?;
                            return crate::identity_first::IdentityRuntime::run_member_alias_targets_operation_tracked(
                                vec![target],
                                move || async move {
                                    // The lifecycle guard pins the authorized identity while
                                    // the subscription opens: it belongs to the session Core
                                    // binds the live identity to now.
                                    let status = authority_runtime
                                        .status(&authority_identity)
                                        .await
                                        .map_err(|error| error.to_string())?;
                                    if status.agent_runtime_id.is_none() {
                                        return Err(
                                            "identity event target has no current runtime alias"
                                                .to_string(),
                                        );
                                    }
                                    let session = status.session_id.ok_or_else(|| {
                                        "identity event target has no current session".to_string()
                                    })?;
                                    let identity_events = authority_runtime
                                        .subscribe(&authority_identity)
                                        .await
                                        .map_err(|error| error.to_string())?;
                                    let member_id = resolve_agent_event_member_id(
                                        &handle,
                                        authority_identity.as_str(),
                                    )
                                    .await;
                                    let subscription = subscribe_agent_events_once_materialized(
                                        &handle, &member_id, cursor,
                                    )
                                    .await
                                    .map_err(|error| error.to_string())?;
                                    Ok(crate::http_sse::AgentEventReplay {
                                        epoch: subscription.epoch,
                                        attached_epoch: subscription.attached_epoch.clone(),
                                        stream: session_authoritative_agent_event_stream(
                                            subscription.stream,
                                            subscription.attached_epoch,
                                            identity_events,
                                            authority_runtime,
                                            authority_identity,
                                            session,
                                        ),
                                    })
                                },
                            )
                            .await
                            .map_err(|error| {
                                crate::MobRuntimeError::InvalidConfig(error.to_string())
                            });
                        }
                        let member_id = resolve_agent_event_member_id(&handle, &agent_id).await;
                        subscribe_agent_events_once_materialized(&handle, &member_id, cursor)
                            .await
                            .map_err(Into::into)
                    })
                }),
                Some(sse_decisions_a),
                access.clone(),
                agent_sse_visibility_policy,
                self.console_session_fences().clone(),
            ))
            .merge(mob_events_sse_router_of_resolved_mobs(
                Some(sse_decisions_b),
                access.clone(),
                mob_sse_visibility_policy,
                self.console_session_fences().clone(),
            ))
            .merge(mob_structural_events_sse_router_of_resolved_mobs(
                Some(sse_decisions_c),
                access.clone(),
                structural_sse_visibility_policy,
                self.console_session_fences().clone(),
            ))
            // The WorkGraph fact stream is mounted for a host whose launch
            // mob has a WorkGraph, as before; it then reads the fact hub of
            // the mob a request names.
            .merge(self.workgraph_fact_hub().map_or_else(Router::new, |_hub| {
                workgraph_facts_sse_router_of_resolved_mobs(
                    Some(sse_decisions_d),
                    access,
                    self.console_session_fences().clone(),
                )
            }))
            // The stream routes resolve the mob a request addresses with
            // this resolver: they hold no runtime.
            .layer(axum::Extension(self.mob_resolver()));
        health
            .merge(self.build_console_json_router_with_policy(decisions, visibility_policy))
            .merge(crate::http_console::served_hosts_only(
                console,
                open_console,
            ))
    }
}

/// How long a waiting agent event stream waits after a refused attach before
/// it asks Core again, at the least: each attempt is a command to the mob
/// actor, and the machine state changes far more often than a member wakes.
/// (While Core holds the member unmaterialized the stream asks nothing at
/// all; the floor bounds the refusals of a member it holds live.) Nothing is
/// lost meanwhile: the attach replays from the woken actor's earliest
/// retained event.
const AGENT_EVENT_ATTACH_RETRY_FLOOR: Duration = Duration::from_millis(500);

/// [`subscribe_agent_events_resuming`] for an SSE connection, which also
/// opens for a member Core seats with no live session actor in this process
/// (dormant after a restart, or seated with a session its first wake has not
/// created yet). Core opens that subscription with a stream that attaches
/// at the member's wake, from the woken actor's first retained event, and
/// sets its `attached_epoch` at the attach, before the first event, so the
/// connection's frame ids are resumable once it attached. The read never
/// wakes the member; its next delivery does. A member Core holds live whose
/// session actor is gone is refused `MemberSessionNotLive`, and the
/// connection opens anyway with a stream of its own that attaches once Core
/// serves the member: while Core holds it unmaterialized
/// (`MobHandle::member_unmaterialized`, read from the published machine
/// state) it asks Core nothing, and after a refused attempt it asks again
/// on the next change of the mob's machine state, no sooner than
/// [`AGENT_EVENT_ATTACH_RETRY_FLOOR`] after it, from the same cursor, until
/// it attaches. That stream then delivers from the attached actor's first
/// retained event (or after the connection's `Last-Event-ID` in that actor's
/// sequence space) and names that space once attached, before its first
/// event. Any other refusal ends the stream (the member left the mob, say),
/// and so does the end of the mob. The retries hold a non-owning observer
/// handle, so a waiting connection never keeps the mob open.
async fn subscribe_agent_events_once_materialized(
    handle: &meerkat_mob::MobHandle,
    member_id: &meerkat_mob::AgentIdentity,
    cursor: meerkat_core::comms::SessionEventCursor,
) -> Result<crate::http_sse::AgentEventReplay, meerkat_mob::MobError> {
    // Watch the machine before the first attempt: a materialization that
    // lands between the refused attempt and the wait is still seen.
    let mut changes = handle.machine_state_changes();
    match subscribe_agent_events_resuming(handle, member_id, cursor).await {
        Ok(subscription) => Ok(crate::http_sse::AgentEventReplay {
            epoch: subscription.epoch,
            attached_epoch: subscription.attached_epoch,
            stream: subscription.stream,
        }),
        Err(meerkat_mob::MobError::MemberSessionNotLive { .. }) => {
            let attached_epoch = Arc::new(std::sync::OnceLock::new());
            let named = Arc::clone(&attached_epoch);
            let handle = handle.observer();
            let member_id = member_id.clone();
            let stream = async_stream::stream! {
                let mut next_attempt =
                    tokio::time::Instant::now() + AGENT_EVENT_ATTACH_RETRY_FLOOR;
                while changes.changed().await.is_ok() {
                    // While Core holds the member unmaterialized it is not
                    // served yet (a dormant member has no actor, and a waking
                    // one may be refused until its wake ends): wait for the
                    // change that ends its wake, asking the mob actor nothing
                    // meanwhile.
                    if handle.member_unmaterialized(&member_id) {
                        continue;
                    }
                    // However often the machine changes, at most one attempt
                    // per floor; the attempt reads every change made before it.
                    tokio::time::sleep_until(next_attempt).await;
                    match subscribe_agent_events_resuming(&handle, &member_id, cursor).await {
                        Ok(subscription) => {
                            let _ = named.set(subscription.epoch);
                            let mut attached = subscription.stream;
                            while let Some(envelope) = attached.next().await {
                                yield envelope;
                            }
                            break;
                        }
                        Err(meerkat_mob::MobError::MemberSessionNotLive { .. }) => {
                            next_attempt =
                                tokio::time::Instant::now() + AGENT_EVENT_ATTACH_RETRY_FLOOR;
                        }
                        Err(_) => break,
                    }
                }
            };
            Ok(crate::http_sse::AgentEventReplay {
                epoch: None,
                attached_epoch: Some(attached_epoch),
                stream: Box::pin(stream),
            })
        }
        Err(error) => Err(error),
    }
}

/// Subscribe to a member's agent events for an SSE connection: from the
/// cursor its `Last-Event-ID` names, or from the actor's earliest retained
/// event (meerkat #1236), so a client that connects after a run started
/// still receives it from `run_started` and a reconnect resumes after the
/// last event it received. A cursor from another sequence space (a restart
/// since) or ahead of it replays the current space from its earliest event.
async fn subscribe_agent_events_resuming(
    handle: &meerkat_mob::MobHandle,
    member_id: &meerkat_mob::AgentIdentity,
    cursor: meerkat_core::comms::SessionEventCursor,
) -> Result<meerkat_mob::AgentEventSubscription, meerkat_mob::MobError> {
    match handle.subscribe_agent_events_from(member_id, cursor).await {
        Err(meerkat_mob::MobError::AgentEventCursorRejected { .. })
            if cursor != meerkat_core::comms::SessionEventCursor::Earliest =>
        {
            handle
                .subscribe_agent_events_from(
                    member_id,
                    meerkat_core::comms::SessionEventCursor::Earliest,
                )
                .await
        }
        result => result,
    }
}

/// Test support for the reference app's request bound: routes whose handlers
/// stay in flight until released, and requests that each open their own
/// connection to an app served the way the gateways serve it.
#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
pub(crate) mod request_bound_test_support {
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use axum::Router;
    use axum::extract::State;
    use axum::routing::get;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::watch;

    /// Counts the hold routes' handlers in flight and the most seen at once;
    /// every handler waits until [`Self::release`].
    #[derive(Clone)]
    pub(crate) struct HeldRequests {
        in_flight: Arc<AtomicUsize>,
        peak: Arc<AtomicUsize>,
        release: Arc<watch::Sender<bool>>,
    }

    struct InFlight(Arc<AtomicUsize>);

    impl Drop for InFlight {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl HeldRequests {
        pub(crate) fn new() -> Self {
            Self {
                in_flight: Arc::new(AtomicUsize::new(0)),
                peak: Arc::new(AtomicUsize::new(0)),
                release: Arc::new(watch::channel(false).0),
            }
        }

        pub(crate) fn peak(&self) -> usize {
            self.peak.load(Ordering::SeqCst)
        }

        pub(crate) fn release(&self) {
            self.release.send_replace(true);
        }

        async fn hold(self) -> &'static str {
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            let _in_flight = InFlight(Arc::clone(&self.in_flight));
            self.peak.fetch_max(now, Ordering::SeqCst);
            let mut released = self.release.subscribe();
            let _ = released.wait_for(|released| *released).await;
            "held"
        }

        /// `GET plain` is a handler route of a router without state, which
        /// axum layers again for every connection; `GET with_state` belongs
        /// to a router that already has its state, layered once per route.
        pub(crate) fn routes(&self, plain: &str, with_state: &str) -> Router {
            let held = self.clone();
            Router::new()
                .route(plain, get(move || held.clone().hold()))
                .merge(
                    Router::new()
                        .route(with_state, get(|State(held): State<Self>| held.hold()))
                        .with_state(self.clone()),
                )
        }

        /// Wait until at least `count` handlers are in flight.
        pub(crate) async fn wait_in_flight(&self, count: usize) {
            tokio::time::timeout(Duration::from_secs(30), async {
                while self.in_flight.load(Ordering::SeqCst) < count {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the hold routes never had this many handlers in flight");
        }
    }

    /// Serve `app` on a loopback listener with `axum::serve`, as the
    /// gateways do.
    pub(crate) async fn serve(app: Router) -> (SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("loopback listener");
        let address = listener.local_addr().expect("listener address");
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });
        (address, server)
    }

    /// `GET path` on a connection of its own; returns the response status.
    pub(crate) async fn get_on_own_connection(address: SocketAddr, path: String) -> u16 {
        let mut stream = tokio::net::TcpStream::connect(address)
            .await
            .expect("connect");
        stream
            .write_all(
                format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .expect("write request");
        let mut response = Vec::new();
        stream
            .read_to_end(&mut response)
            .await
            .expect("read response");
        String::from_utf8_lossy(&response)
            .split(' ')
            .nth(1)
            .and_then(|status| status.parse().ok())
            .unwrap_or_else(|| panic!("no status line in the response to {path}"))
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[allow(clippy::expect_used)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::time::Duration;

    use axum::http::{HeaderMap, header};
    use futures::StreamExt;
    use meerkat_client::TestClient;
    use meerkat_core::comms::EventStream;
    use meerkat_mob::{MobDefinition, MobRuntimeMode, ProfileName};

    use super::{
        DEFAULT_REFERENCE_APP_MAX_CONCURRENT_REQUESTS, READY_WARNING_NAMED_MEMBERS,
        broken_member_names_for_log, broken_members_json, healthz_response,
        retrying_member_names_for_log, retrying_members_json,
        session_authoritative_agent_event_stream, unreadable_identities_json,
        unreadable_identity_names_for_log, write_retrying_members,
    };
    use crate::identity_first::{
        AgentAddressability, AgentIdentity, DurableAgentSpec, LocalContinuityStore,
        LocalLeaseProvider, MutableRosterProvider,
    };
    use crate::mob_handle_runtime::{BrokenMember, RetryingMember, UnreadableIdentity};
    use crate::unified_runtime::UnifiedRuntimeBuilder;

    fn broken_member(member: &str, code: Option<&str>) -> BrokenMember {
        BrokenMember {
            member: meerkat_mob::AgentIdentity::from(member),
            reason: format!("the reason of {member}"),
            code: code.map(str::to_string),
        }
    }

    fn unreadable_identity(identity: &str, detail: Option<&str>) -> UnreadableIdentity {
        UnreadableIdentity {
            member: crate::member_comms_id::roster_member_id_for_identity(identity),
            detail: detail.map(str::to_string),
        }
    }

    /// An agent whose record cannot be read is named by its public alias,
    /// with what its row says of why when the row said so, and with no
    /// `detail` key when it did not. Nothing else is in the entry.
    #[test]
    fn an_unreadable_identity_entry_names_the_agent_and_omits_an_absent_detail() {
        let entries = unreadable_identities_json(&[
            unreadable_identity("personal:alice", Some("the row's own reason")),
            unreadable_identity("plain", None),
        ]);
        assert_eq!(
            entries,
            serde_json::json!([
                { "identity": "personal:alice", "detail": "the row's own reason" },
                { "identity": "plain" },
            ])
        );
        assert_eq!(unreadable_identities_json(&[]), serde_json::json!([]));
    }

    /// The ready-time warning names every agent whose record cannot be read
    /// up to its bound, by public alias, and beyond it names the first of
    /// them and counts the rest. It carries nothing of what a row says.
    #[test]
    fn the_ready_warning_names_the_unreadable_identities_up_to_its_bound() {
        let identities = |count: usize| -> Vec<UnreadableIdentity> {
            (1..=count)
                .map(|index| {
                    unreadable_identity(&format!("team:a{index:02}"), Some("the row's own reason"))
                })
                .collect()
        };
        assert_eq!(unreadable_identity_names_for_log(&identities(0)), "");
        assert_eq!(
            unreadable_identity_names_for_log(&identities(2)),
            "team:a01, team:a02"
        );
        let beyond =
            unreadable_identity_names_for_log(&identities(READY_WARNING_NAMED_MEMBERS + 2));
        assert!(beyond.ends_with("team:a08 and 2 more"), "{beyond}");
        assert!(!beyond.contains("reason"), "{beyond}");
    }

    /// A broken member's entry carries the refusal code MobMachine recorded
    /// for it, and no `code` key when it recorded none.
    #[test]
    fn a_broken_member_entry_carries_the_recorded_code_and_omits_an_absent_one() {
        let entries = broken_members_json(&[
            broken_member(
                "coded",
                Some("host_refused_registration.select_destination"),
            ),
            broken_member("plain", None),
        ]);
        assert_eq!(
            entries,
            serde_json::json!([
                {
                    "member_id": "coded",
                    "error": "the reason of coded",
                    "code": "host_refused_registration.select_destination",
                },
                { "member_id": "plain", "error": "the reason of plain" },
            ])
        );
    }

    /// A member whose wake is being retried is named by its public alias
    /// with the kind of the failure its last wake ended with, each kind
    /// under its own token and nothing else in the entry. The ready-time
    /// warning names such members up to its bound and counts the rest.
    #[test]
    fn a_retrying_member_entry_names_the_member_and_the_kind_of_its_last_failure() {
        use meerkat_mob::MemberWakeRetryableKind as Kind;
        let retrying = |member: &str, kind| RetryingMember {
            member: meerkat_mob::AgentIdentity::from(member),
            kind,
        };
        let entries = retrying_members_json(&[
            retrying("gate", Kind::ResumeGateUnavailable),
            retrying("claim", Kind::HostingClaimHeld),
            retrying("bound", Kind::WakeTimedOut),
            retrying("preparation", Kind::BuildPreparationRefused),
        ]);
        assert_eq!(
            entries,
            serde_json::json!([
                { "member_id": "gate", "kind": "resume_gate_unavailable" },
                { "member_id": "claim", "kind": "hosting_claim_held" },
                { "member_id": "bound", "kind": "wake_timed_out" },
                { "member_id": "preparation", "kind": "build_preparation_refused" },
            ])
        );
        assert_eq!(retrying_members_json(&[]), serde_json::json!([]));

        let members = |count: usize| -> Vec<RetryingMember> {
            (1..=count)
                .map(|index| retrying(&format!("m{index:02}"), Kind::WakeTimedOut))
                .collect()
        };
        assert_eq!(retrying_member_names_for_log(&members(0)), "");
        assert_eq!(retrying_member_names_for_log(&members(2)), "m01, m02");
        let beyond = retrying_member_names_for_log(&members(READY_WARNING_NAMED_MEMBERS + 2));
        assert!(beyond.ends_with("m08 and 2 more"), "{beyond}");
    }

    /// The writer the status read and the init result share: a mob that
    /// holds no such member leaves the result as it was, one that holds
    /// some gets `retrying_members` and nothing else, and a list Core
    /// refused is said to be unknown under a key of its own, with no list.
    #[test]
    fn the_retrying_members_writer_leaves_a_result_without_one_as_it_was() {
        use meerkat_mob::MemberWakeRetryableKind as Kind;
        let before = serde_json::json!({ "contract_version": "the version" });

        let mut none = before.clone();
        write_retrying_members(&mut none, &Ok(Vec::new()));
        assert_eq!(none, before);

        let mut some = before.clone();
        write_retrying_members(
            &mut some,
            &Ok(vec![RetryingMember {
                member: meerkat_mob::AgentIdentity::from("gate"),
                kind: Kind::ResumeGateUnavailable,
            }]),
        );
        assert_eq!(
            some,
            serde_json::json!({
                "contract_version": "the version",
                "retrying_members": [
                    { "member_id": "gate", "kind": "resume_gate_unavailable" },
                ],
            })
        );

        let mut unknown = before;
        let refused = meerkat_mob::MobError::Internal("the entries were not listed".to_string());
        let said = refused.to_string();
        write_retrying_members(&mut unknown, &Err(refused));
        assert_eq!(
            unknown,
            serde_json::json!({
                "contract_version": "the version",
                "retrying_members_error": said,
            })
        );
    }

    /// The ready-time warning names every broken member up to its bound,
    /// and beyond it names the first of them and counts the rest.
    #[test]
    fn the_ready_warning_names_at_most_its_bound_and_counts_the_rest() {
        let members = |count: usize| -> Vec<BrokenMember> {
            (1..=count)
                .map(|index| broken_member(&format!("m{index:02}"), None))
                .collect()
        };
        assert_eq!(broken_member_names_for_log(&members(0)), "");
        assert_eq!(broken_member_names_for_log(&members(2)), "m01, m02");
        let at_the_bound = broken_member_names_for_log(&members(READY_WARNING_NAMED_MEMBERS));
        assert_eq!(at_the_bound, "m01, m02, m03, m04, m05, m06, m07, m08");
        assert_eq!(
            broken_member_names_for_log(&members(READY_WARNING_NAMED_MEMBERS + 1)),
            format!("{at_the_bound} and 1 more")
        );
        assert_eq!(
            broken_member_names_for_log(&members(READY_WARNING_NAMED_MEMBERS + 3)),
            format!("{at_the_bound} and 3 more")
        );
    }

    #[tokio::test]
    async fn host_console_payload_policy_is_explicit_and_cannot_be_replaced_by_later_views() {
        struct RedactHost;
        impl crate::console_aggregator::ConsoleVisibilityPolicy for RedactHost {
            fn redact_payload(
                &self,
                _: &crate::console_aggregator::NewConsoleFrame,
            ) -> Option<serde_json::Value> {
                Some(serde_json::json!({"host":"redacted"}))
            }
        }
        let definition = MobDefinition::from_toml(
            "[mob]\nid = \"host-policy-owner\"\n[profiles.worker]\nmodel = \"gpt-5.5\"\n",
        )
        .expect("definition");
        let runtime = UnifiedRuntimeBuilder::default()
            .definition(definition)
            .default_llm_client(Arc::new(TestClient::default()))
            .build()
            .await
            .expect("runtime");
        runtime
            .initialize_console_projection_with_policy(Arc::new(RedactHost))
            .expect("initial policy");
        assert!(
            runtime
                .initialize_console_projection_with_policy(Arc::new(
                    crate::console_aggregator::AllowAllConsoleVisibilityPolicy,
                ))
                .is_err(),
            "a later view must not replace the ingestion policy"
        );
        let first = runtime
            .console_projection
            .get()
            .expect("projection")
            .store();
        let decisions = crate::RuntimeDecisionState::local_console(
            crate::ConsolePolicy {
                require_app_auth: false,
                ..Default::default()
            },
            None,
        );
        drop(runtime.build_console_json_router_with_policy(
            decisions,
            Arc::new(crate::console_aggregator::AllowAllConsoleVisibilityPolicy),
        ));
        assert!(Arc::ptr_eq(
            &first,
            &runtime
                .console_projection
                .get()
                .expect("same owner")
                .store()
        ));
        let mut stream = runtime.console_projection.get().expect("owner").subscribe();
        // A runtime-plane event: no member's event takes the system identity.
        let source = runtime
            .console_events()
            .append_runtime_plane_event(
                "text_delta",
                serde_json::json!({"delta":"host-private-token"}),
            )
            .await;
        let projected = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let crate::console_aggregator::ConsoleTimelineEvent::ConsoleFrame { frame } =
                    stream.recv().await.expect("owner stream")
                    && frame.source_event_id.as_deref() == Some(source.event_id.as_str())
                {
                    break frame;
                }
            }
        })
        .await
        .expect("source reaches canonical owner");
        assert_eq!(projected.payload, serde_json::json!({"host":"redacted"}));
        assert_eq!(projected.status, crate::ConsoleFrameStatus::Redacted);
        let stored = first
            .frame_by_dedupe_key(&projected.dedupe_key)
            .await
            .expect("raw store")
            .expect("persisted");
        assert_eq!(
            stored.payload, projected.payload,
            "host redaction precedes both persistence and raw broadcast"
        );
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn multiple_console_routers_reuse_one_runtime_projection() {
        let definition = MobDefinition::from_toml(
            r#"
[mob]
id = "shared-console-router-owner"
[profiles.worker]
model = "gpt-5.5"
"#,
        )
        .expect("definition");
        let runtime = UnifiedRuntimeBuilder::default()
            .definition(definition)
            .default_llm_client(Arc::new(TestClient::default()))
            .build()
            .await
            .expect("runtime");
        let decisions = crate::runtime::RuntimeDecisionState::local_console(
            crate::ConsolePolicy {
                require_app_auth: false,
                ..Default::default()
            },
            None,
        );
        let _first = runtime.build_console_json_router(decisions.clone());
        let first = runtime
            .console_projection
            .get()
            .expect("projection")
            .store();
        let _second = runtime.build_console_json_router(decisions);
        let second = runtime
            .console_projection
            .get()
            .expect("same projection")
            .store();
        assert!(Arc::ptr_eq(&first, &second));
        runtime.shutdown().await;
    }

    /// A Rust host lists, on the builder, the origins of other gateways'
    /// Console pages that its console answers and the other gateways its
    /// own Console page reads. The runtime keeps both, and the console
    /// router it builds answers a listed origin's preflight and serves the
    /// list as the experience document's `gateways`. A builder that lists
    /// neither builds a console that does neither.
    #[tokio::test]
    async fn the_builder_lists_what_its_console_answers_and_reads() {
        use crate::console_listed_gateways::{
            ConsoleAllowedOrigins, ConsoleListedGateways, ListedGateway,
        };
        use tower::ServiceExt;

        const LISTED: &str = "https://console.example.com";
        let builder = |mob: &str| {
            let definition = MobDefinition::from_toml(&format!(
                "[mob]\nid = \"{mob}\"\n[profiles.worker]\nmodel = \"gpt-5.5\"\n"
            ))
            .expect("definition");
            UnifiedRuntimeBuilder::default()
                .definition(definition)
                .default_llm_client(Arc::new(TestClient::default()))
        };
        let origins = ConsoleAllowedOrigins::parse([LISTED]).expect("a listed origin");
        let gateways = ConsoleListedGateways::new([ListedGateway::new(
            "west",
            "West region",
            "https://west.example.com",
        )
        .expect("a listed gateway")])
        .expect("a list of one gateway");
        let listing = builder("console-listing-builder")
            .console_allowed_origins(origins.clone())
            .console_listed_gateways(gateways.clone())
            .build()
            .await
            .expect("runtime");
        let plain = builder("console-plain-builder")
            .build()
            .await
            .expect("runtime");
        assert_eq!(
            (
                listing.console_allowed_origins(),
                listing.console_listed_gateways()
            ),
            (&origins, &gateways)
        );
        assert!(
            plain.console_allowed_origins().is_empty()
                && plain.console_listed_gateways().is_empty()
        );

        let decisions = crate::runtime::RuntimeDecisionState::local_console(
            crate::ConsolePolicy {
                require_app_auth: false,
                ..Default::default()
            },
            None,
        );
        for (runtime, lists) in [(&listing, true), (&plain, false)] {
            let router = runtime.build_console_json_router(decisions.clone());
            let preflight = router
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .method("OPTIONS")
                        .uri("/console/experience")
                        .header(header::ORIGIN, LISTED)
                        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
                        .body(axum::body::Body::empty())
                        .expect("preflight"),
                )
                .await
                .expect("preflight answer");
            let allowed = preflight
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|value| value.to_str().ok());
            if lists {
                assert_eq!(
                    (preflight.status(), allowed),
                    (axum::http::StatusCode::NO_CONTENT, Some(LISTED))
                );
            } else {
                assert_eq!(
                    (preflight.status(), allowed),
                    (axum::http::StatusCode::METHOD_NOT_ALLOWED, None)
                );
            }

            let response = router
                .oneshot(
                    axum::http::Request::builder()
                        .uri("/console/experience")
                        .body(axum::body::Body::empty())
                        .expect("experience request"),
                )
                .await
                .expect("experience answer");
            assert_eq!(response.status(), axum::http::StatusCode::OK);
            let body = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .expect("experience body");
            let experience: serde_json::Value =
                serde_json::from_slice(&body).expect("experience json");
            let listed = lists.then(|| {
                serde_json::json!([{
                    "id": "west",
                    "name": "West region",
                    "base_url": "https://west.example.com",
                }])
            });
            assert_eq!(experience.get("gateways"), listed.as_ref());
        }
        listing.shutdown().await;
        plain.shutdown().await;
    }

    #[tokio::test]
    async fn console_projection_tasks_release_replaced_and_shutdown_stores() {
        async fn assert_released(
            store: std::sync::Weak<crate::console_aggregator::InMemoryConsoleLogStore>,
        ) {
            tokio::time::timeout(Duration::from_secs(10), async {
                while store.upgrade().is_some() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("terminated console tasks must release their old store");
        }

        let definition = MobDefinition::from_toml(
            r#"
[mob]
id = "console-projector-lifecycle"
[profiles.worker]
model = "gpt-5.5"
"#,
        )
        .expect("definition");
        let mut runtime = UnifiedRuntimeBuilder::default()
            .definition(definition)
            .default_llm_client(Arc::new(TestClient::default()))
            .build()
            .await
            .expect("runtime");
        let decisions = crate::runtime::RuntimeDecisionState::local_console(
            crate::ConsolePolicy {
                require_app_auth: false,
                ..Default::default()
            },
            None,
        );
        let old_store = Arc::new(crate::console_aggregator::InMemoryConsoleLogStore::new());
        let old_weak = Arc::downgrade(&old_store);
        runtime.set_console_log_store(old_store.clone());
        drop(runtime.build_console_json_router(decisions.clone()));
        drop(old_store);

        let new_store = Arc::new(crate::console_aggregator::InMemoryConsoleLogStore::new());
        let new_weak = Arc::downgrade(&new_store);
        runtime.set_console_log_store(new_store.clone());
        assert!(runtime.console_projection.get().is_none());
        assert_released(old_weak).await;
        drop(runtime.build_console_json_router(decisions.clone()));
        drop(runtime.build_console_json_router(decisions));
        drop(new_store);
        runtime.shutdown().await;
        drop(runtime);
        assert_released(new_weak).await;
    }

    /// D67: what a console router build leaves in the runtime (the console
    /// schedules' send path) holds the mob's observer, never a public owner:
    /// a runtime dropped without `shutdown()` after building a console
    /// router still has its idle mob close admission for the released last
    /// owner, and settles.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_dropped_runtime_settles_after_building_a_console_router() {
        let definition = MobDefinition::from_toml(
            r#"
[mob]
id = "console-router-drop"
[profiles.worker]
model = "gpt-5.5"
"#,
        )
        .expect("definition");
        let runtime = UnifiedRuntimeBuilder::default()
            .definition(definition)
            .default_llm_client(Arc::new(TestClient::default()))
            .build()
            .await
            .expect("runtime");
        let decisions = crate::runtime::RuntimeDecisionState::local_console(
            crate::ConsolePolicy {
                require_app_auth: false,
                ..Default::default()
            },
            None,
        );
        drop(runtime.build_console_json_router(decisions));
        let mut closed = runtime.mob_handle().observer().admission_closed();
        drop(runtime);
        let reason = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(reason) = *closed.borrow_and_update() {
                    return Some(reason);
                }
                if closed.changed().await.is_err() {
                    return None;
                }
            }
        })
        .await
        .expect("the dropped runtime's idle mob closes its admission");
        assert_eq!(
            reason,
            Some(meerkat_mob::MobAdmissionCloseReason::LastOwnerReleased)
        );
    }

    #[test]
    fn reference_router_default_concurrency_allows_sse_fanout() {
        assert_eq!(DEFAULT_REFERENCE_APP_MAX_CONCURRENT_REQUESTS, 1024);
    }

    /// The reference app's request bound is app-wide: no more handlers run at
    /// once than it allows, across routes and connections, and a route merged
    /// in later under the same bound (as the live door and the gateway's host
    /// routes are) shares it. axum applies a `Router::layer` to every route on
    /// its own, and again for every connection a handler route is served on.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn reference_app_request_bound_holds_across_routes_and_connections() {
        use super::ReferenceAppRequestBound;
        use super::request_bound_test_support::{HeldRequests, get_on_own_connection, serve};

        const LIMIT: usize = 2;
        let definition = MobDefinition::from_toml(
            "[mob]\nid = \"reference-app-request-bound\"\n[profiles.worker]\nmodel = \"gpt-5.5\"\n",
        )
        .expect("definition");
        let runtime = UnifiedRuntimeBuilder::default()
            .definition(definition)
            .default_llm_client(Arc::new(TestClient::default()))
            .build()
            .await
            .expect("runtime");
        let decisions = crate::RuntimeDecisionState::local_console(
            crate::ConsolePolicy {
                require_app_auth: false,
                ..Default::default()
            },
            None,
        );
        let bound = ReferenceAppRequestBound::new(LIMIT);
        let held = HeldRequests::new();
        let app = runtime
            .reference_app_router_under(
                decisions,
                &bound,
                crate::console_aggregator::NestedMobListing::default(),
            )
            .merge(bound.apply(held.routes("/test/held/plain", "/test/held/with-state")));
        let (address, server) = serve(app).await;

        let requests = (0..6)
            .map(|index| {
                let path = if index % 2 == 0 {
                    "/test/held/plain"
                } else {
                    "/test/held/with-state"
                };
                tokio::spawn(get_on_own_connection(address, path.to_string()))
            })
            .collect::<Vec<_>>();
        held.wait_in_flight(LIMIT).await;
        // A route of the reference app itself, on yet another connection.
        let healthz = tokio::spawn(get_on_own_connection(address, "/healthz".to_string()));
        // Time for every outstanding request to start, if the bound let it.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            held.peak(),
            LIMIT,
            "more handlers ran at once than the bound allows"
        );
        assert!(
            !healthz.is_finished(),
            "/healthz was served while the bound was full"
        );

        held.release();
        for request in requests {
            assert_eq!(request.await.expect("held request"), 200);
        }
        assert_eq!(healthz.await.expect("healthz request"), 200);
        assert_eq!(held.peak(), LIMIT);
        server.abort();
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn healthz_preserves_text_probe_and_negotiates_structured_jobs() {
        let projection = Arc::new(std::sync::RwLock::new(Some(serde_json::json!({
            "status": "ok",
            "detached_jobs": {
                "queued": 1,
                "running": 2,
                "awaiting_members": 1,
                "stale_leases": 0,
                "needs_attention": 0,
                "pending_outbox_jobs": 0,
                "runtime_inbox_backlog": 0
            }
        }))));
        let text = healthz_response(
            HeaderMap::new(),
            Arc::clone(&projection),
            std::future::ready(Vec::new()),
            std::future::ready(Some(0)),
            None,
            None,
        )
        .await;
        assert_eq!(text.status(), axum::http::StatusCode::OK);
        assert_eq!(
            axum::body::to_bytes(text.into_body(), usize::MAX)
                .await
                .expect("text body"),
            "ok"
        );

        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT, "application/json".parse().expect("accept"));
        let json = healthz_response(
            headers,
            projection,
            std::future::ready(Vec::new()),
            std::future::ready(Some(0)),
            None,
            None,
        )
        .await;
        let body = axum::body::to_bytes(json.into_body(), usize::MAX)
            .await
            .expect("json body");
        let body: serde_json::Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(body["detached_jobs"]["running"], 2);
        assert_eq!(body["status"], "ok");
        assert!(body.get("broken_members").is_none(), "{body}");
        assert!(body.get("unreadable_identity_count").is_none(), "{body}");
    }

    /// While the mob holds agents whose stored record this build cannot
    /// read, the JSON summary reads degraded and counts them, naming none;
    /// the plain-text liveness answer stays `ok` and reads no count. A job
    /// health that is already unreadable stays unreadable. A count Core
    /// could not give changes nothing in the summary.
    #[tokio::test]
    async fn healthz_reads_degraded_and_counts_the_agents_whose_record_cannot_be_read() {
        let json_headers = || {
            let mut headers = HeaderMap::new();
            headers.insert(header::ACCEPT, "application/json".parse().expect("accept"));
            headers
        };
        let summary = |job_status: Option<&'static str>, count: Option<usize>| {
            let headers = json_headers();
            async move {
                let projection =
                    Arc::new(std::sync::RwLock::new(job_status.map(
                        |status| serde_json::json!({ "status": status, "detached_jobs": null }),
                    )));
                let json = healthz_response(
                    headers,
                    projection,
                    std::future::ready(Vec::new()),
                    std::future::ready(count),
                    None,
                    None,
                )
                .await;
                let body = axum::body::to_bytes(json.into_body(), usize::MAX)
                    .await
                    .expect("json body");
                serde_json::from_slice::<serde_json::Value>(&body).expect("json")
            }
        };

        let body = summary(None, Some(2)).await;
        assert_eq!(body["status"], "degraded", "{body}");
        assert_eq!(body["unreadable_identity_count"], 2, "{body}");
        assert!(body.get("unreadable_identities").is_none(), "{body}");
        assert!(body.get("broken_member_count").is_none(), "{body}");

        let body = summary(Some("unreadable"), Some(1)).await;
        assert_eq!(body["status"], "unreadable", "{body}");
        assert_eq!(body["unreadable_identity_count"], 1, "{body}");

        for count in [Some(0), None] {
            let body = summary(None, count).await;
            assert_eq!(body["status"], "ok", "{count:?}: {body}");
            assert!(
                body.get("unreadable_identity_count").is_none(),
                "{count:?}: {body}"
            );
        }

        // The plain-text answer never reads the count.
        let read = std::sync::atomic::AtomicBool::new(false);
        let text = healthz_response(
            HeaderMap::new(),
            Arc::new(std::sync::RwLock::new(None)),
            std::future::ready(Vec::new()),
            async {
                read.store(true, std::sync::atomic::Ordering::SeqCst);
                Some(2)
            },
            None,
            None,
        )
        .await;
        assert_eq!(text.status(), axum::http::StatusCode::OK);
        assert!(
            !read.load(std::sync::atomic::Ordering::SeqCst),
            "the plain-text answer reads no count"
        );
    }

    /// The JSON summary counts the entries the gateway's start reported of
    /// the trust it is missing and names none of them, and its status is
    /// not changed for it: missing trust is a report. No report and a
    /// report with no entry add nothing, and the plain-text liveness answer
    /// stays `ok`.
    #[tokio::test]
    async fn healthz_counts_the_missing_trust_a_start_reported_and_keeps_its_status() {
        let summary = |count: Option<usize>| async move {
            let mut headers = HeaderMap::new();
            headers.insert(header::ACCEPT, "application/json".parse().expect("accept"));
            let json = healthz_response(
                headers,
                Arc::new(std::sync::RwLock::new(None)),
                std::future::ready(Vec::new()),
                std::future::ready(Some(0)),
                None,
                count,
            )
            .await;
            let body = axum::body::to_bytes(json.into_body(), usize::MAX)
                .await
                .expect("json body");
            serde_json::from_slice::<serde_json::Value>(&body).expect("json")
        };

        let body = summary(Some(3)).await;
        assert_eq!(body["missing_trust_count"], 3, "{body}");
        assert_eq!(
            body["status"], "ok",
            "the status is not changed for it: {body}"
        );
        assert!(
            body.get("missing_trust").is_none(),
            "the summary names nothing: {body}"
        );

        for count in [Some(0), None] {
            let body = summary(count).await;
            assert!(
                body.get("missing_trust_count").is_none(),
                "{count:?}: {body}"
            );
            assert_eq!(body["status"], "ok", "{count:?}: {body}");
        }

        let text = healthz_response(
            HeaderMap::new(),
            Arc::new(std::sync::RwLock::new(None)),
            std::future::ready(Vec::new()),
            std::future::ready(Some(0)),
            None,
            Some(3),
        )
        .await;
        assert_eq!(text.status(), axum::http::StatusCode::OK);
        assert_eq!(
            axum::body::to_bytes(text.into_body(), usize::MAX)
                .await
                .expect("text body"),
            "ok"
        );
    }

    /// A job health that is already unreadable stays unreadable while Core
    /// holds members broken: the summary keeps the worse of the two.
    #[tokio::test]
    async fn healthz_keeps_an_unreadable_job_health_with_broken_members() {
        let projection = Arc::new(std::sync::RwLock::new(Some(serde_json::json!({
            "status": "unreadable",
            "detached_jobs": null
        }))));
        let broken = vec![(
            crate::member_comms_id::roster_member_id_for_identity("personal:alice"),
            "restored member cannot publish its comms endpoint".to_string(),
        )];
        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT, "application/json".parse().expect("accept"));
        let json = healthz_response(
            headers,
            projection,
            std::future::ready(broken),
            std::future::ready(Some(0)),
            None,
            None,
        )
        .await;
        let body = axum::body::to_bytes(json.into_body(), usize::MAX)
            .await
            .expect("json body");
        let body: serde_json::Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(body["status"], "unreadable", "{body}");
        assert_eq!(body["broken_member_count"], 1, "{body}");
        assert!(
            !body.to_string().contains("personal:alice"),
            "the summary names no member: {body}"
        );
    }

    /// While Core holds restored members broken, the JSON summary reads
    /// degraded and counts them, naming none (the probe needs no sign-in,
    /// and a member's name, a private member's too, is no one's to read
    /// there); the plain-text liveness answer stays `ok`.
    #[tokio::test]
    async fn healthz_reads_degraded_and_names_no_broken_member() {
        let projection = Arc::new(std::sync::RwLock::new(None));
        let broken = vec![(
            crate::member_comms_id::roster_member_id_for_identity("personal:alice"),
            "restored member cannot publish its comms endpoint".to_string(),
        )];
        // The plain-text answer never reads the broken members.
        let read = std::sync::atomic::AtomicBool::new(false);
        let text = healthz_response(
            HeaderMap::new(),
            Arc::clone(&projection),
            async {
                read.store(true, std::sync::atomic::Ordering::SeqCst);
                broken.clone()
            },
            std::future::ready(Some(0)),
            None,
            None,
        )
        .await;
        assert_eq!(text.status(), axum::http::StatusCode::OK);
        assert!(
            !read.load(std::sync::atomic::Ordering::SeqCst),
            "the plain-text answer reads no broken member"
        );

        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT, "application/json".parse().expect("accept"));
        let json = healthz_response(
            headers,
            projection,
            std::future::ready(broken),
            std::future::ready(Some(0)),
            None,
            None,
        )
        .await;
        let body = axum::body::to_bytes(json.into_body(), usize::MAX)
            .await
            .expect("json body");
        let body: serde_json::Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(body["status"], "degraded", "{body}");
        assert_eq!(body["broken_member_count"], 1, "{body}");
        assert!(body.get("broken_members").is_none(), "{body}");
        assert!(
            !body.to_string().contains("personal:alice"),
            "the summary names no member: {body}"
        );
    }

    /// The JSON summary reads degraded while the identity runtime's lifecycle
    /// projection is off, and says why; a predecessor's backlog still
    /// draining is named without degrading it; a running projection with
    /// nothing owed adds nothing.
    #[tokio::test]
    async fn healthz_reads_degraded_while_the_lifecycle_projection_is_off() {
        use crate::identity_first::{LifecycleProjectionState, LifecycleProjectionStatus};
        let json_headers = || {
            let mut headers = HeaderMap::new();
            headers.insert(header::ACCEPT, "application/json".parse().expect("accept"));
            headers
        };
        let summary = |status: Option<LifecycleProjectionStatus>| {
            let headers = json_headers();
            async move {
                let projection = Arc::new(std::sync::RwLock::new(None));
                let json = healthz_response(
                    headers,
                    projection,
                    std::future::ready(Vec::new()),
                    std::future::ready(Some(0)),
                    status,
                    None,
                )
                .await;
                let body = axum::body::to_bytes(json.into_body(), usize::MAX)
                    .await
                    .expect("json body");
                serde_json::from_slice::<serde_json::Value>(&body).expect("json")
            }
        };
        let mut off = LifecycleProjectionStatus::new(LifecycleProjectionState::Off);
        off.detail = Some("the session bridge cannot read the journal".to_string());
        let body = summary(Some(off)).await;
        assert_eq!(body["status"], "degraded", "{body}");
        assert_eq!(body["lifecycle_projection"]["state"], "off", "{body}");
        assert_eq!(
            body["lifecycle_projection"]["detail"],
            "the session bridge cannot read the journal"
        );

        let mut draining = LifecycleProjectionStatus::new(LifecycleProjectionState::Running);
        draining.owed_events = 40;
        let body = summary(Some(draining)).await;
        assert_eq!(body["status"], "ok", "{body}");
        assert_eq!(body["lifecycle_projection"]["owed_events"], 40, "{body}");

        let body = summary(Some(LifecycleProjectionStatus::new(
            LifecycleProjectionState::Running,
        )))
        .await;
        assert_eq!(body["status"], "ok", "{body}");
        assert!(body.get("lifecycle_projection").is_none(), "{body}");
    }

    /// An identity-first runtime over the in-memory test client with one
    /// roster identity, `lead`, and the roster it reads.
    async fn identity_event_fixture(
        mob_id: &str,
    ) -> (
        crate::unified_runtime::UnifiedRuntime,
        Arc<MutableRosterProvider>,
        AgentIdentity,
        tempfile::TempDir,
    ) {
        let definition = MobDefinition::from_toml(&format!(
            r#"
[mob]
id = "{mob_id}"

[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
"#
        ))
        .expect("definition parses");
        let identity = AgentIdentity::parse("lead").expect("identity parses");
        let roster = Arc::new(MutableRosterProvider::new(vec![DurableAgentSpec {
            identity: identity.clone(),
            profile: ProfileName::from("worker"),
            addressability: AgentAddressability::Addressable,
            display_name: None,
            labels: BTreeMap::new(),
            context: None,
            additional_instructions: Vec::new(),
            initial_message: None,
            runtime_mode_override: Some(MobRuntimeMode::TurnDriven),
            backend: None,
            binding: None,
            placement: None,
        }]));
        let scratch = tempfile::tempdir().expect("scratch dir");
        let runtime = UnifiedRuntimeBuilder::default()
            .definition(definition)
            .continuity_store(Arc::new(
                LocalContinuityStore::in_memory().expect("continuity store"),
            ))
            .lease_provider(Arc::new(LocalLeaseProvider::new()))
            .roster_provider(Arc::<MutableRosterProvider>::clone(&roster))
            .scratch_dir(scratch.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id(mob_id)
            .default_llm_client(Arc::new(TestClient::default()))
            .build()
            .await
            .expect("identity-first runtime builds");
        (runtime, roster, identity, scratch)
    }

    /// The gated per-agent stream over a lower plane that never ends, opened
    /// on the session Core binds `identity` to now: only the gate can end it.
    async fn session_gated_stream(
        runtime: &crate::unified_runtime::UnifiedRuntime,
        identity: &AgentIdentity,
    ) -> EventStream {
        let identity_runtime = runtime
            .identity_runtime()
            .expect("identity runtime installed");
        let session = identity_runtime
            .status(identity)
            .await
            .expect("identity status")
            .session_id
            .expect("the live identity has a session");
        let identity_events = identity_runtime
            .subscribe(identity)
            .await
            .expect("identity event subscription");
        // A pending lower-plane stream proves termination comes from the
        // session gate, not from old-member channel teardown.
        let lower_plane: EventStream = Box::pin(futures::stream::pending());
        session_authoritative_agent_event_stream(
            lower_plane,
            None,
            identity_events,
            identity_runtime.clone(),
            identity.clone(),
            session,
        )
    }

    #[tokio::test]
    async fn durable_agent_event_stream_terminates_when_reset_replaces_the_session() {
        let (runtime, _roster, identity, _scratch) =
            identity_event_fixture("session-authoritative-agent-events").await;
        let mut guarded = session_gated_stream(&runtime, &identity).await;

        let replacement = runtime
            .identity_runtime()
            .expect("identity runtime installed")
            .reset(&identity)
            .await
            .expect("identity reset succeeds");
        assert_eq!(replacement.generation().get(), 1);
        let next = tokio::time::timeout(Duration::from_secs(5), guarded.next())
            .await
            .expect("session gate terminates promptly");
        assert!(
            next.is_none(),
            "stream opened on the prior session must terminate after reset"
        );

        let _ = runtime.mob_handle().stop().await;
    }

    /// A retire ends nothing: the identity keeps its session, which its next
    /// wake resumes. The gate keeps the stream open past two backstop checks
    /// and the retire's own lifecycle event; a reset then ends it.
    #[tokio::test]
    async fn durable_agent_event_stream_survives_a_retire_of_its_session() {
        let (runtime, _roster, identity, _scratch) =
            identity_event_fixture("session-gate-survives-retire").await;
        let mut guarded = session_gated_stream(&runtime, &identity).await;
        let identity_runtime = runtime
            .identity_runtime()
            .expect("identity runtime installed");

        identity_runtime
            .retire(&identity)
            .await
            .expect("identity retire succeeds");
        assert!(
            tokio::time::timeout(Duration::from_millis(2500), guarded.next())
                .await
                .is_err(),
            "a retire keeps the session, so the stream stays open"
        );

        identity_runtime
            .reset(&identity)
            .await
            .expect("identity reset succeeds");
        let next = tokio::time::timeout(Duration::from_secs(5), guarded.next())
            .await
            .expect("session gate terminates promptly");
        assert!(
            next.is_none(),
            "a reset moves the identity to a fresh session and ends the stream"
        );

        let _ = runtime.mob_handle().stop().await;
    }

    #[tokio::test]
    async fn durable_agent_event_stream_terminates_when_the_roster_drops_the_identity() {
        let (runtime, roster, identity, _scratch) =
            identity_event_fixture("session-gate-roster-removal").await;
        let mut guarded = session_gated_stream(&runtime, &identity).await;

        assert!(roster.remove(&identity), "the roster listed the identity");
        runtime
            .refresh_desired_topology()
            .await
            .expect("roster compile succeeds");
        let next = tokio::time::timeout(Duration::from_secs(5), guarded.next())
            .await
            .expect("session gate terminates promptly");
        assert!(
            next.is_none(),
            "an identity the roster dropped ends its subscriptions"
        );

        let _ = runtime.mob_handle().stop().await;
    }

    /// Identity-first materialization creates no member under a runtime-plane
    /// identity: the console treats `_system` frames as the runtime's own. The
    /// refusal is typed on every attempt, and a later materialization builds
    /// nothing.
    #[tokio::test]
    async fn identity_first_materialization_refuses_runtime_plane_identities() {
        let definition = MobDefinition::from_toml(
            r#"
[mob]
id = "runtime-plane-identity-first"

[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
"#,
        )
        .expect("definition parses");
        let identity = AgentIdentity::parse("_system").expect("identity parses");
        let roster = Arc::new(MutableRosterProvider::new(vec![DurableAgentSpec {
            identity: identity.clone(),
            profile: ProfileName::from("worker"),
            addressability: AgentAddressability::Addressable,
            display_name: None,
            labels: BTreeMap::new(),
            context: None,
            additional_instructions: Vec::new(),
            initial_message: None,
            runtime_mode_override: Some(MobRuntimeMode::TurnDriven),
            backend: None,
            binding: None,
            placement: None,
        }]));
        let scratch = tempfile::tempdir().expect("scratch dir");
        let built = UnifiedRuntimeBuilder::default()
            .definition(definition)
            .continuity_store(Arc::new(
                LocalContinuityStore::in_memory().expect("continuity store"),
            ))
            .lease_provider(Arc::new(LocalLeaseProvider::new()))
            .roster_provider(roster)
            .scratch_dir(scratch.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("runtime-plane-identity-first")
            .default_llm_client(Arc::new(TestClient::default()))
            .build()
            .await;
        let runtime = built.expect("the refusal parks one identity; the runtime comes up");
        assert!(
            runtime
                .mob_handle()
                .list_members()
                .await
                .iter()
                .all(|member| member.agent_identity.as_str() != "_system"),
            "no member took `_system`"
        );

        // The refusal surfaces typed: the identity's bootstrap entry is
        // Broken with a reason that names the reservation.
        let identities = runtime
            .identity_runtime_ref()
            .expect("identity-first runtime")
            .clone();
        let bootstrap = identities.identity_bootstrap_status();
        let entry = bootstrap
            .identities
            .get(&identity)
            .expect("the identity is tracked");
        assert_eq!(
            entry.state,
            crate::identity_first::IdentityBootstrapState::Broken,
            "{entry:?}"
        );
        assert!(
            entry
                .error
                .as_deref()
                .is_some_and(|error| error.contains("reserved")),
            "{entry:?}"
        );

        // No build is retried: another materialization is refused typed with
        // the reservation before anything is built, and creates no member.
        let again = identities.materialize(&identity).await;
        assert!(
            matches!(
                &again,
                Err(crate::identity_first::IdentityRuntimeError::HostRejectedBuild {
                    reason, ..
                }) if reason.contains("reserved")
            ),
            "the reserved identity is refused typed: {again:?}"
        );
        assert!(
            runtime
                .mob_handle()
                .list_members()
                .await
                .iter()
                .all(|member| member.agent_identity.as_str() != "_system"),
            "a retry creates no `_system` member"
        );
        let _ = runtime.mob_handle().stop().await;
    }

    /// The per-agent event stream answers member_not_found for a runtime alias
    /// that is not the identity's current incarnation, as for any member it
    /// cannot find, rather than an internal error.
    #[tokio::test]
    async fn a_stale_runtime_alias_has_no_member_event_stream() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;

        let definition = MobDefinition::from_toml(
            r#"
[mob]
id = "stale-alias-agent-events"

[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
"#,
        )
        .expect("definition parses");
        let identity = AgentIdentity::parse("lead").expect("identity parses");
        let roster = Arc::new(MutableRosterProvider::new(vec![DurableAgentSpec {
            identity: identity.clone(),
            profile: ProfileName::from("worker"),
            addressability: AgentAddressability::Addressable,
            display_name: None,
            labels: BTreeMap::new(),
            context: None,
            additional_instructions: Vec::new(),
            initial_message: None,
            runtime_mode_override: Some(MobRuntimeMode::TurnDriven),
            backend: None,
            binding: None,
            placement: None,
        }]));
        let scratch = tempfile::tempdir().expect("scratch dir");
        let runtime = UnifiedRuntimeBuilder::default()
            .definition(definition)
            .continuity_store(Arc::new(
                LocalContinuityStore::in_memory().expect("continuity store"),
            ))
            .lease_provider(Arc::new(LocalLeaseProvider::new()))
            .roster_provider(roster)
            .scratch_dir(scratch.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("stale-alias-agent-events")
            .default_llm_client(Arc::new(TestClient::default()))
            .build()
            .await
            .expect("identity-first runtime builds");
        let current = runtime
            .identity_runtime()
            .expect("identity runtime installed")
            .status(&identity)
            .await
            .expect("identity active")
            .agent_runtime_id
            .expect("active runtime alias")
            .as_str()
            .to_string();
        let decisions = crate::runtime::RuntimeDecisionState::local_console(
            crate::ConsolePolicy {
                require_app_auth: false,
                ..Default::default()
            },
            None,
        );
        let app = runtime.build_reference_app_router(decisions);
        let status = async |agent_id: &str| {
            app.clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/agents/{agent_id}/events"))
                        .body(Body::empty())
                        .expect("request"),
                )
                .await
                .expect("response")
                .status()
        };

        assert_eq!(
            (
                status(&current).await,
                status("rt:lead:7").await,
                status("rt:nobody:0").await,
            ),
            (StatusCode::OK, StatusCode::NOT_FOUND, StatusCode::NOT_FOUND),
            "(current alias {current}, stale alias, alias of no identity)"
        );
        let _ = runtime.mob_handle().stop().await;
    }

    /// A member with no live actor in this process (a fresh seat, whose
    /// session its first wake creates) still has an event stream, and
    /// opening it wakes nothing: the request answers 200 and the stream
    /// delivers no frame. A turn wakes the member and the stream attaches:
    /// though the turn ended before the attach, the stream replays the woken
    /// actor's events from its first retained one, the run from
    /// `run_started` on, each frame with a resumable `<epoch>:<seq>` id of
    /// one sequence space, and a reconnect that names one as its
    /// `Last-Event-ID` resumes after it. A waiting stream ends once Core
    /// retires its member.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_waiting_member_event_stream_attaches_on_wake_and_ends_on_retire() {
        use axum::body::{Body, BodyDataStream};
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;

        /// The next data frame of an SSE body, as its event name and id
        /// (keep-alive comments skipped); `None` once the body ends.
        async fn next_frame(
            body: &mut BodyDataStream,
            buffered: &mut String,
        ) -> Option<(String, Option<String>)> {
            loop {
                if let Some(end) = buffered.find("\n\n") {
                    let frame: String = buffered.drain(..end + 2).collect();
                    let field = |name: &str| {
                        frame
                            .lines()
                            .find_map(|line| line.strip_prefix(name))
                            .map(|value| value.trim().to_string())
                    };
                    if field("data:").is_some() {
                        return Some((field("event:").unwrap_or_default(), field("id:")));
                    }
                    continue;
                }
                let chunk = body.next().await?.expect("SSE bytes");
                buffered.push_str(std::str::from_utf8(&chunk).expect("SSE utf8"));
            }
        }

        /// A frame id's place in its member's sequence space.
        fn place(id: Option<&str>) -> (meerkat_core::comms::SessionEventEpoch, u64) {
            let (epoch, seq) = id
                .and_then(|id| id.rsplit_once(':'))
                .expect("an `<epoch>:<seq>` id");
            (
                epoch.parse().expect("the id names an epoch"),
                seq.parse().expect("the id names a sequence"),
            )
        }

        let definition = MobDefinition::from_toml(
            r#"
[mob]
id = "waiting-agent-events"

[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
"#,
        )
        .expect("definition parses");
        let worker = |identity: &AgentIdentity| DurableAgentSpec {
            identity: identity.clone(),
            profile: ProfileName::from("worker"),
            addressability: AgentAddressability::Addressable,
            display_name: None,
            labels: BTreeMap::new(),
            context: None,
            additional_instructions: Vec::new(),
            initial_message: None,
            runtime_mode_override: Some(MobRuntimeMode::TurnDriven),
            backend: None,
            binding: None,
            placement: None,
        };
        let lead = AgentIdentity::parse("lead").expect("identity parses");
        let idle = AgentIdentity::parse("idle").expect("identity parses");
        let roster = Arc::new(MutableRosterProvider::new(vec![
            worker(&lead),
            worker(&idle),
        ]));
        let scratch = tempfile::tempdir().expect("scratch dir");
        let runtime = UnifiedRuntimeBuilder::default()
            .definition(definition)
            .continuity_store(Arc::new(
                LocalContinuityStore::in_memory().expect("continuity store"),
            ))
            .lease_provider(Arc::new(LocalLeaseProvider::new()))
            .roster_provider(roster)
            .scratch_dir(scratch.path())
            .ephemeral_runtime_store(true)
            .identity_runtime_instance_id("waiting-agent-events")
            .default_llm_client(Arc::new(TestClient::default()))
            .build()
            .await
            .expect("identity-first runtime builds");
        let identities = runtime
            .identity_runtime()
            .expect("identity runtime installed");
        let current = async |identity: &AgentIdentity| {
            let status = identities.status(identity).await.expect("identity status");
            (
                status
                    .agent_runtime_id
                    .expect("current runtime alias")
                    .as_str()
                    .to_string(),
                status.session_id.expect("the seat names its session"),
            )
        };
        let (lead_alias, lead_session) = current(&lead).await;
        let (idle_alias, _) = current(&idle).await;
        let mob = runtime.mob_handle();
        assert!(
            mob.session_unborn(&lead_session),
            "a fresh seat's session is unborn until its first wake"
        );
        let decisions = crate::runtime::RuntimeDecisionState::local_console(
            crate::ConsolePolicy {
                require_app_auth: false,
                ..Default::default()
            },
            None,
        );
        let app = runtime.build_reference_app_router(decisions);
        let open = async |alias: &str, last_event_id: Option<&str>| {
            let mut request = Request::builder().uri(format!("/agents/{alias}/events"));
            if let Some(last_event_id) = last_event_id {
                request = request.header("last-event-id", last_event_id);
            }
            let response = app
                .clone()
                .oneshot(request.body(Body::empty()).expect("request"))
                .await
                .expect("response");
            assert_eq!(response.status(), StatusCode::OK, "{alias}");
            (response.into_body().into_data_stream(), String::new())
        };

        let (mut waiting, mut waiting_buffer) = open(&lead_alias, None).await;
        assert!(
            tokio::time::timeout(
                Duration::from_secs(1),
                next_frame(&mut waiting, &mut waiting_buffer)
            )
            .await
            .is_err(),
            "the stream delivers nothing before the member wakes"
        );
        assert!(
            mob.session_unborn(&lead_session),
            "opening the stream does not wake the member"
        );

        identities
            .send_awaiting_commit(
                &lead,
                &meerkat_core::ContentInput::Text("wake up".to_string()),
            )
            .await
            .expect("a turn wakes the member");
        // The turn has ended: only a replay from the woken actor's first
        // retained event still delivers its `run_started`.
        let first_id = tokio::time::timeout(Duration::from_secs(10), async {
            let mut previous: Option<(meerkat_core::comms::SessionEventEpoch, u64)> = None;
            loop {
                let (event, id) = next_frame(&mut waiting, &mut waiting_buffer)
                    .await
                    .expect("the attached stream stays open");
                let (epoch, seq) = place(id.as_deref());
                if let Some((previous_epoch, previous_seq)) = previous {
                    assert_eq!(epoch, previous_epoch, "one sequence space");
                    assert!(seq > previous_seq, "{previous_seq} then {seq}");
                }
                previous = Some((epoch, seq));
                if event == "run_started" {
                    return id;
                }
            }
        })
        .await
        .expect("the stream attaches once the member wakes and replays its run");
        let (epoch, first_seq) = place(first_id.as_deref());
        drop(waiting);

        let (mut resumed, mut resumed_buffer) = open(&lead_alias, first_id.as_deref()).await;
        let (_, resumed_id) = tokio::time::timeout(
            Duration::from_secs(10),
            next_frame(&mut resumed, &mut resumed_buffer),
        )
        .await
        .expect("the reconnect delivers")
        .expect("the resumed stream stays open");
        let (resumed_epoch, resumed_seq) = place(resumed_id.as_deref());
        assert_eq!(
            resumed_epoch, epoch,
            "the reconnect resumes in the same space"
        );
        assert!(
            resumed_seq > first_seq,
            "the reconnect resumes after {first_seq}, not at {resumed_seq}"
        );
        drop(resumed);

        let (mut retired, mut retired_buffer) = open(&idle_alias, None).await;
        assert!(
            tokio::time::timeout(
                Duration::from_millis(300),
                next_frame(&mut retired, &mut retired_buffer)
            )
            .await
            .is_err(),
            "the dormant member's stream waits"
        );
        mob.retire(crate::member_comms_id::roster_member_id_for_identity(
            idle.as_str(),
        ))
        .await
        .expect("Core retires the dormant member");
        assert!(
            tokio::time::timeout(
                Duration::from_secs(10),
                next_frame(&mut retired, &mut retired_buffer)
            )
            .await
            .expect("the waiting stream ends once Core retires its member")
            .is_none(),
            "a retired member's waiting stream delivers nothing"
        );
        let _ = mob.stop().await;
    }
}

/// Rows of the event streams on a host of more than one mob.
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[path = "mob_event_streams_tests.rs"]
pub(super) mod mob_event_streams_tests;
