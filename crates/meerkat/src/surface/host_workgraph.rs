//! A host's WorkGraph service, and the WorkGraph tools of its sessions
//! outside a mob.
//!
//! # The host's service
//!
//! [`host_workgraph_service`] is the one place a stock host builds its
//! WorkGraph service over its realm's store. It scopes the store to the
//! host's realm and puts on the service what the host's configuration
//! documents state about the attention weighing ledger
//! (`meerkat_core::WorkGraphAttentionHostKeys`, which the host reads from
//! its realm's documents:
//! `EffectiveConfigReader::workgraph_attention_host_keys`), as it is
//! written and unjudged: the opt-in
//! (`[tools] workgraph_attention_ledger_enabled`, through
//! `AttentionLedgerOptIn::from_host_keys`, the only reader of that
//! statement) and the place of the ledger's continuity witness
//! (`[tools] workgraph_attention_continuity_witness_dir`, through
//! `AttentionWitnessPlace::from_host_keys`, the only reader of that one).
//! The two keys are not members of the typed configuration: a host's
//! `Config` does not carry them.
//! Nothing here decides anything from either value. The host hands them
//! to the store once, where it starts ([`run_host_workgraph_start`], which
//! is `WorkGraphService::run_attention_ledger_host_start`), before it
//! serves anything, and fails its start when the step fails; what an
//! opted-in start does to the store is the store's to do, and whether a
//! turn may start is the lifecycle machine's to say. The host's mob set
//! runs the same step once more before it creates or loads its first mob,
//! for a host that composes a set without this call; after the host's own
//! start that run only reads.
//!
//! A host that did not opt in changes nothing: its service carries
//! "opted out", its start step reads and writes nothing, and a witness
//! directory it named is left untouched.
//!
//! # The tools of a session outside a mob
//!
//! A host hands its sessions their WorkGraph tools over the host's
//! WorkGraph service. A write through a service says who made it only when
//! the service value was told (`WorkGraphService::with_commit_origin`), and
//! the attention ledger reads that: a pursuing goal made by another than
//! its target owes the target a first turn, and a goal its own target makes
//! owes nothing until its item moves. A mob gives each member a service
//! value of its own, with the member's key. A session outside a mob had one
//! shared, unattributed value, so a binding such a session makes for itself
//! read as another's and as owed.
//!
//! [`session_workgraph_tools`] is the tool surface a host installs for
//! those sessions. Each call is dispatched over the host's service with the
//! origin set to the calling session's own key
//! (`WorkOwnerKey::session(session_id)`, the key of the target
//! `Session { session_id }`). The session is the runtime's own fact of the
//! turn being dispatched (`ToolDispatchContext::origin_session_id`): it is
//! never read from a tool argument or from model text. A call that carries
//! no session (a standalone caller) writes unattributed, as before. A
//! host's own write, made through the host's service, stays unattributed:
//! a goal a host makes for a session is another's.

use std::path::Path;
use std::sync::Arc;

use meerkat_core::types::ToolCallView;
use meerkat_core::{
    AgentToolDispatcher, ToolCatalogCapabilities, ToolCatalogEntry, ToolDef, ToolDispatchContext,
    ToolError,
};

use crate::{
    AttentionLedgerHost, AttentionLedgerOptIn, AttentionWitnessPlace, WorkGraphCommitOrigin,
    WorkGraphService, WorkGraphStore, WorkGraphToolSurface, WorkNamespace, WorkOwnerKey,
};

/// The WorkGraph service of a host over `store`, its realm's WorkGraph
/// store, scoped to the realm `realm_id`. The host document carries the
/// attention ledger settings and any default claim lease and staleness
/// threshold. The claim settings apply independently of the ledger.
///
/// `state_root` is the realm's root directory: what a backup puts back.
/// The continuity witness must lie outside it, which the store's entry
/// checks. The witness's label is the realm id, the same on every start of
/// that realm, so two realms of one host under one configured directory
/// hold two witness files. A host that knows no state root (an embedding
/// over stores it was handed) passes `None`: it has no witness place, so an
/// opted-in start of it holds no witness and its ledger starts nothing.
pub fn host_workgraph_service(
    store: Arc<dyn WorkGraphStore>,
    realm_id: &str,
    attention: &meerkat_core::WorkGraphAttentionHostKeys,
    state_root: Option<&Path>,
) -> WorkGraphService {
    let witness_place = state_root.and_then(|state_root| {
        AttentionWitnessPlace::from_host_keys(attention, state_root, realm_id)
    });
    let host = AttentionLedgerHost::new(AttentionLedgerOptIn::from_host_keys(attention))
        .with_continuity_witness_place(witness_place);
    WorkGraphService::with_scope(store, realm_id, WorkNamespace::default())
        .with_operational_host_keys(attention)
        .with_attention_ledger_host(host)
}

/// The attention ledger's step of a host's start, over `service`, the
/// host's WorkGraph service ([`host_workgraph_service`]): what the host
/// states about the ledger is handed to the service's store
/// (`WorkGraphService::run_attention_ledger_host_start`). `rkat-rpc`,
/// `rkat-rest` and `rkat-mcp` call it once where they start, before they
/// compose their mob set or serve a session, so the witness is held and
/// the ledger of an opted-in host is there before a session or a mob
/// member is loaded or revived and before anything of that host writes a
/// binding: a revived run that asks a ledger whose witness is not held yet
/// is refused, and a binding made while the store has no ledger gets no
/// first record of its own.
///
/// The step belongs on the store handle that starts turns: one handle at a
/// time holds the continuity witness, and nothing starts through a handle
/// that holds none. Those three hosts have one handle. The CLI opens its
/// mob host's store on a handle of its own, so its step stays with its mob
/// set, which runs it before the set's first pass.
///
/// A host that did not opt in: nothing is read and nothing is written, and
/// the answer is `Ok`. A store that keeps no ledger answers that it took
/// nothing, which the service logs for a host that opted in.
///
/// An `Err` is the step's own failure, and the host fails its start on it,
/// before anything is revived: it serves nothing over a store whose step
/// did not finish. What the step answers as an error is the store's to
/// say; a witness directory that is not there is not one (the ledger then
/// starts nothing, and the read shows it).
pub async fn run_host_workgraph_start(
    service: &WorkGraphService,
) -> Result<crate::AttentionLedgerHostStartOutcome, crate::WorkGraphError> {
    service.run_attention_ledger_host_start().await
}

/// The WorkGraph tools of a host's sessions outside a mob, over `service`:
/// each session writes under its own key.
pub fn session_workgraph_tools(service: WorkGraphService) -> Arc<dyn AgentToolDispatcher> {
    Arc::new(SessionOwnedWorkGraphTools::new(service))
}

/// WorkGraph tools that dispatch each call over the host's service with the
/// calling session as the origin of its writes.
pub struct SessionOwnedWorkGraphTools {
    /// The host's service, as the host scoped it. Its own origin is kept
    /// for a call that carries no session.
    service: WorkGraphService,
    /// The tools over the host's service as it is: the catalog every
    /// session sees, and the surface of a call with no session.
    unattributed: WorkGraphToolSurface,
}

impl SessionOwnedWorkGraphTools {
    pub fn new(service: WorkGraphService) -> Self {
        Self {
            unattributed: WorkGraphToolSurface::new(service.clone()),
            service,
        }
    }

    /// The host's service these tools were built over.
    pub fn service(&self) -> &WorkGraphService {
        &self.service
    }

    /// The tools of the session `session_id`: the host's service with that
    /// session's key as the origin of its writes. `None` when the id forms
    /// no owner key; the call then writes unattributed.
    fn of_session(&self, session_id: &meerkat_core::SessionId) -> Option<WorkGraphToolSurface> {
        let key = WorkOwnerKey::session(session_id.to_string()).ok()?;
        Some(WorkGraphToolSurface::new(
            self.service
                .clone()
                .with_commit_origin(WorkGraphCommitOrigin::Member(key)),
        ))
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl AgentToolDispatcher for SessionOwnedWorkGraphTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.unattributed.tools()
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        self.unattributed.tool_catalog_capabilities()
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        self.unattributed.tool_catalog()
    }

    /// What the wrapped tools declare of a call to a tool access policy,
    /// handed on as it is: each session's surface is the same tools over
    /// the same service, whatever origin its writes carry. Left to the
    /// trait's default the answer is "unknown" for every call, and a
    /// read-only session is refused each of them, the reads included.
    fn tool_mutation_class(&self, tool_name: &str) -> meerkat_core::ToolMutationClass {
        self.unattributed.tool_mutation_class(tool_name)
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, ToolError> {
        self.dispatch_with_context(call, &ToolDispatchContext::default())
            .await
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, ToolError> {
        match context
            .origin_session_id()
            .and_then(|session_id| self.of_session(session_id))
        {
            Some(sessions_own) => sessions_own.dispatch_with_context(call, context).await,
            None => self.unattributed.dispatch_with_context(call, context).await,
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use std::sync::Mutex;

    use serde_json::json;
    use serde_json::value::RawValue;

    use super::*;
    use crate::{
        MemoryWorkGraphStore, WorkGraphCommitNotice, WorkGraphCommitObserver, WorkNamespace,
    };

    /// Keeps the origin of every write it is told of, in order.
    #[derive(Default)]
    struct Origins(Mutex<Vec<WorkGraphCommitOrigin>>);

    impl WorkGraphCommitObserver for Origins {
        fn committed(&self, notice: WorkGraphCommitNotice) {
            self.0
                .lock()
                .expect("origins")
                .push(notice.origin().clone());
        }
    }

    fn create_item_args() -> Box<RawValue> {
        RawValue::from_string(json!({ "title": "an item" }).to_string()).expect("arguments")
    }

    #[test]
    fn host_workgraph_intervals_reach_session_tools_without_enabling_the_ledger() {
        let config = meerkat_core::WorkGraphAttentionHostKeys::from_toml_str(
            "[tools]\nworkgraph_default_claim_lease_seconds = 300\nworkgraph_stale_after_seconds = 90\n",
        )
        .expect("host config");
        let service = host_workgraph_service(
            Arc::new(MemoryWorkGraphStore::new()),
            "session-tools-realm",
            &config,
            None,
        );
        let tools = SessionOwnedWorkGraphTools::new(service);
        let session = tools
            .of_session(&meerkat_core::SessionId::new())
            .expect("session tools");
        let scoped = session.service();
        assert_eq!(scoped.default_claim_lease_seconds(), Some(300));
        assert_eq!(scoped.work_staleness_seconds(), Some(90));
        assert_eq!(
            scoped.attention_ledger_opt_in(),
            AttentionLedgerOptIn::OptedOut
        );
    }

    /// A call that carries its session writes under that session's key; a
    /// second session writes under its own; a call that carries no session
    /// writes unattributed. The host's service keeps its own origin.
    #[tokio::test]
    async fn each_session_writes_under_its_own_key() {
        let origins = Arc::new(Origins::default());
        let observer: Arc<dyn WorkGraphCommitObserver> = origins.clone();
        let service = WorkGraphService::with_scope(
            Arc::new(MemoryWorkGraphStore::new()),
            "session-tools-realm",
            WorkNamespace::default(),
        )
        .with_commit_observer(observer);
        let tools = session_workgraph_tools(service);
        let first = meerkat_core::SessionId::new();
        let second = meerkat_core::SessionId::new();
        let args = create_item_args();

        for session in [&first, &second] {
            tools
                .dispatch_with_context(
                    ToolCallView {
                        id: "create",
                        name: "workgraph_create",
                        args: &args,
                    },
                    &ToolDispatchContext::default().with_runtime_identity(session.clone(), None),
                )
                .await
                .expect("a session's create");
        }
        tools
            .dispatch(ToolCallView {
                id: "create",
                name: "workgraph_create",
                args: &args,
            })
            .await
            .expect("a create with no session");

        let key = |session: &meerkat_core::SessionId| {
            WorkGraphCommitOrigin::Member(
                WorkOwnerKey::session(session.to_string()).expect("session key"),
            )
        };
        assert_eq!(
            *origins.0.lock().expect("origins"),
            vec![
                key(&first),
                key(&second),
                WorkGraphCommitOrigin::Unattributed
            ]
        );
    }

    /// A member binding on a build is not what makes a WorkGraph call the
    /// member's. The factory restores a stored binding at any resume, so a
    /// session that was a mob member's can be built outside its mob, over
    /// these tools. They state no caller: a mob states one only where its
    /// provisioner builds the tool surface of a member it seats. So the
    /// session's write is the session's, in its commit origin and in the
    /// actor of its event, as any session's on this host, and the feed
    /// without the caller's own events leaves it out for that session. That
    /// the factory binds such a session's waits to the member is a separate
    /// fact, untouched here.
    #[tokio::test]
    async fn a_stored_member_binding_on_these_tools_leaves_the_write_to_the_session() {
        let origins = Arc::new(Origins::default());
        let observer: Arc<dyn WorkGraphCommitObserver> = origins.clone();
        let service = WorkGraphService::with_scope(
            Arc::new(MemoryWorkGraphStore::new()),
            "resumed-member-realm",
            WorkNamespace::default(),
        )
        .with_commit_observer(observer);
        let session = meerkat_core::SessionId::new();
        let binding = meerkat_core::MobMemberBinding {
            mob_id: "crew".to_string(),
            role: "worker".to_string(),
            member: "scout".to_string(),
        };
        // As the factory builds them for a session whose build carries the
        // binding.
        let tools = crate::factory::workgraph_tools_of_the_built_session(
            session_workgraph_tools(service),
            &session,
            Some(&binding),
        )
        .expect("the tools of a member's stored session");
        let context = ToolDispatchContext::default().with_runtime_identity(session.clone(), None);
        let answer = |outcome: meerkat_core::ops::ToolDispatchOutcome| -> serde_json::Value {
            serde_json::from_str(&outcome.result.text_content()).expect("tool result json")
        };

        let args = create_item_args();
        tools
            .dispatch_with_context(
                ToolCallView {
                    id: "create",
                    name: "workgraph_create",
                    args: &args,
                },
                &context,
            )
            .await
            .expect("the session's create");

        let sessions_key = WorkOwnerKey::session(session.to_string()).expect("session key");
        assert_eq!(
            *origins.0.lock().expect("origins"),
            vec![WorkGraphCommitOrigin::Member(sessions_key.clone())],
            "the write's origin is the session, not the member the binding names"
        );

        let whole = RawValue::from_string(json!({}).to_string()).expect("arguments");
        let feed = answer(
            tools
                .dispatch_with_context(
                    ToolCallView {
                        id: "events",
                        name: "workgraph_events",
                        args: &whole,
                    },
                    &context,
                )
                .await
                .expect("the feed"),
        );
        let actors: Vec<serde_json::Value> = feed["events"]
            .as_array()
            .expect("events")
            .iter()
            .map(|event| event["actor"].clone())
            .collect();
        assert_eq!(
            actors,
            vec![serde_json::to_value(&sessions_key).expect("owner key json")],
            "the event names the session as its actor, not the member: {feed}"
        );

        let without_own =
            RawValue::from_string(json!({ "exclude_own": true }).to_string()).expect("arguments");
        let left = answer(
            tools
                .dispatch_with_context(
                    ToolCallView {
                        id: "events",
                        name: "workgraph_events",
                        args: &without_own,
                    },
                    &context,
                )
                .await
                .expect("the feed without the caller's own events"),
        );
        assert_eq!(
            left["events"].as_array().map(Vec::len),
            Some(0),
            "the session's own write is left out of its feed: {left}"
        );
    }

    /// What the ledger records for a new pursuing binding, through the
    /// service values of an opted-in host: the goal a session makes onto
    /// its own session, through the value its tools are built over, is its
    /// target's own and begins baselined (nothing is owed until its item
    /// moves); the goal the host makes for a session is another's and
    /// begins never weighed (its first turn is owed).
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_sessions_own_goal_is_baselined_and_a_hosts_goal_for_it_is_owed() {
        use crate::{AttentionWeighingRecordValue, AttentionWeighingView, GoalStatusRequest};

        let dir = tempfile::tempdir().expect("state root");
        let store: Arc<dyn WorkGraphStore> = Arc::new(
            crate::SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
                .expect("open the WorkGraph file"),
        );
        // An opted-in host names the directory of its continuity witness:
        // without one its start fails and no ledger is made.
        let witness = tempfile::tempdir().expect("witness directory");
        let config = meerkat_core::WorkGraphAttentionHostKeys::from_toml_str(&format!(
            "[tools]\nworkgraph_attention_ledger_enabled = true\n\
             workgraph_attention_continuity_witness_dir = {:?}\n",
            witness.path().display().to_string()
        ))
        .expect("the host configuration");
        let host = host_workgraph_service(store, "session-tools-realm", &config, Some(dir.path()));
        assert!(host.attention_ledger_opt_in().is_opted_in());
        // The host's start: the store makes its ledger.
        host.run_attention_ledger_host_start()
            .await
            .expect("the host start step");

        let tools = SessionOwnedWorkGraphTools::new(host.clone());
        let own = meerkat_core::SessionId::new();
        let other = meerkat_core::SessionId::new();
        let pursuing_goal_for = |session: &meerkat_core::SessionId| {
            serde_json::from_value::<crate::GoalCreateRequest>(json!({
                "title": "a goal the session pursues",
                "target": { "kind": "session", "session_id": session },
            }))
            .expect("a goal create request")
        };
        let sessions_own = tools.of_session(&own).expect("the session's own tools");
        let own_goal = sessions_own
            .service()
            .create_goal(pursuing_goal_for(&own))
            .await
            .expect("the session's own goal");
        let hosts_goal = host
            .create_goal(pursuing_goal_for(&other))
            .await
            .expect("the host's goal for another session");

        let record_of = |binding_id: crate::WorkAttentionBindingId| {
            let host = host.clone();
            async move {
                let status = host
                    .goal_attention_status(GoalStatusRequest {
                        binding_id,
                        realm_id: None,
                        namespace: None,
                    })
                    .await
                    .expect("the goal status read");
                match status.attention_weighing {
                    Some(AttentionWeighingView::Row { record, .. }) => record,
                    other => panic!("the binding has a ledger row: {other:?}"),
                }
            }
        };
        assert_eq!(
            record_of(own_goal.attention.binding_id.clone()).await,
            AttentionWeighingRecordValue::Baselined,
            "the session's own goal owes nothing"
        );
        assert_eq!(
            record_of(hosts_goal.attention.binding_id.clone()).await,
            AttentionWeighingRecordValue::NeverWeighed,
            "the host's goal for a session owes its first turn"
        );
    }

    /// The one tool by which a session makes a binding is the reassignment,
    /// and it is offered on a binding in the `coordinate` mode only: the
    /// `pursue` mode grants no reassignment. Through the tools a host
    /// installs for its sessions, a session reassigns the coordinate binding
    /// the host made for it onto itself: the write is told under the
    /// session's own key, and the replacement, made by its own target,
    /// begins baselined. A session bound in the `pursue` mode is refused the
    /// reassignment, so no session makes a pursuing binding through its
    /// tools.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_sessions_reassignment_onto_itself_is_told_as_its_own_and_begins_baselined() {
        use crate::{
            AttentionProjectionRequest, AttentionWeighingRecordValue, AttentionWeighingView,
            GoalStatusRequest, WorkAttentionBindingId,
        };

        let dir = tempfile::tempdir().expect("state root");
        let store: Arc<dyn WorkGraphStore> = Arc::new(
            crate::SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
                .expect("open the WorkGraph file"),
        );
        // An opted-in host names the directory of its continuity witness:
        // without one its start fails and no ledger is made.
        let witness = tempfile::tempdir().expect("witness directory");
        let config = meerkat_core::WorkGraphAttentionHostKeys::from_toml_str(&format!(
            "[tools]\nworkgraph_attention_ledger_enabled = true\n\
             workgraph_attention_continuity_witness_dir = {:?}\n",
            witness.path().display().to_string()
        ))
        .expect("the host configuration");
        let origins = Arc::new(Origins::default());
        let observer: Arc<dyn WorkGraphCommitObserver> = origins.clone();
        let host = host_workgraph_service(store, "session-tools-realm", &config, Some(dir.path()))
            .with_commit_observer(observer);
        run_host_workgraph_start(&host)
            .await
            .expect("the host start step");
        let tools = session_workgraph_tools(host.clone());

        let goal_for = |session: &meerkat_core::SessionId, mode: &str| {
            serde_json::from_value::<crate::GoalCreateRequest>(json!({
                "title": "a goal the host makes for a session",
                "mode": mode,
                "target": { "kind": "session", "session_id": session },
            }))
            .expect("a goal create request")
        };
        // The session's turn, bound to `goal`: the binding's own overlay and
        // the runtime's fact of which session dispatches.
        let bound_turn = |host: WorkGraphService,
                          goal: crate::GoalCreateResult,
                          session: meerkat_core::SessionId| async move {
            let projection = host
                .attention_projection(AttentionProjectionRequest {
                    binding_id: goal.attention.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .expect("the binding's projection")
                .projection;
            let overlay = WorkGraphToolSurface::turn_overlay_for_attention_projection(&projection)
                .expect("the binding's turn overlay");
            ToolDispatchContext::default()
                .with_turn_metadata(overlay.dispatch_context)
                .with_runtime_identity(session, None)
        };
        let reassign_onto = |goal: &crate::GoalCreateResult, session: &meerkat_core::SessionId| {
            RawValue::from_string(
                json!({
                    "binding_id": goal.attention.binding_id,
                    "expected_revision": goal.attention.machine_state.revision,
                    "target": { "kind": "session", "session_id": session },
                })
                .to_string(),
            )
            .expect("arguments")
        };

        // A coordinating session reassigns its binding onto itself.
        let coordinator = meerkat_core::SessionId::new();
        let coordinated = host
            .create_goal(goal_for(&coordinator, "coordinate"))
            .await
            .expect("the host's coordinate goal");
        let told_before = origins.0.lock().expect("origins").len();
        let args = reassign_onto(&coordinated, &coordinator);
        let outcome = tools
            .dispatch_with_context(
                ToolCallView {
                    id: "reassign",
                    name: "workgraph_attention_reassign",
                    args: &args,
                },
                &bound_turn(host.clone(), coordinated.clone(), coordinator.clone()).await,
            )
            .await
            .expect("the session's reassignment onto itself");
        let answer: serde_json::Value =
            serde_json::from_str(&outcome.result.text_content()).expect("the tool's answer");
        let replacement: WorkAttentionBindingId =
            serde_json::from_value(answer["attention"]["binding_id"].clone())
                .expect("the replacement's id");
        assert_ne!(replacement, coordinated.attention.binding_id);

        let own_key = WorkGraphCommitOrigin::Member(
            WorkOwnerKey::session(coordinator.to_string()).expect("session key"),
        );
        let told = origins.0.lock().expect("origins")[told_before..].to_vec();
        assert!(!told.is_empty(), "the reassignment was told");
        assert!(
            told.iter().all(|origin| origin == &own_key),
            "every write of the reassignment is the session's own: {told:?}"
        );
        let status = host
            .goal_attention_status(GoalStatusRequest {
                binding_id: replacement,
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("the goal status read");
        assert!(
            matches!(
                status.attention_weighing,
                Some(AttentionWeighingView::Row {
                    record: AttentionWeighingRecordValue::Baselined,
                    starts: 0,
                    ..
                })
            ),
            "the replacement its own target made owes nothing: {:?}",
            status.attention_weighing
        );

        // A pursuing session is offered no reassignment.
        let pursuer = meerkat_core::SessionId::new();
        let pursued = host
            .create_goal(goal_for(&pursuer, "pursue"))
            .await
            .expect("the host's pursue goal");
        let args = reassign_onto(&pursued, &pursuer);
        let refused = tools
            .dispatch_with_context(
                ToolCallView {
                    id: "reassign",
                    name: "workgraph_attention_reassign",
                    args: &args,
                },
                &bound_turn(host.clone(), pursued.clone(), pursuer.clone()).await,
            )
            .await;
        assert!(
            refused.is_err(),
            "the pursue mode grants no reassignment: {:?}",
            refused.map(|outcome| outcome.result.text_content())
        );
    }

    /// The host's service carries what the configuration states, as it is
    /// written: nothing stated is opted out with no witness place; both
    /// keys give the opt-in and the place, under the realm's label; a host
    /// that knows no state root has no place.
    #[test]
    fn the_host_service_carries_what_the_configuration_states() {
        let store = || -> Arc<dyn WorkGraphStore> { Arc::new(MemoryWorkGraphStore::new()) };
        let root = Path::new("/var/lib/host/realms/realm-a");

        let silent = host_workgraph_service(
            store(),
            "realm-a",
            &meerkat_core::WorkGraphAttentionHostKeys::default(),
            Some(root),
        );
        assert_eq!(silent.default_realm_id(), "realm-a");
        assert!(!silent.attention_ledger_opt_in().is_opted_in());
        assert!(
            silent
                .attention_ledger_host()
                .continuity_witness_place()
                .is_none()
        );

        let config = meerkat_core::WorkGraphAttentionHostKeys::from_toml_str(
            "[tools]\nworkgraph_attention_ledger_enabled = true\n\
             workgraph_attention_continuity_witness_dir = \"/var/lib/witness\"\n",
        )
        .expect("the host configuration");
        let stated = host_workgraph_service(store(), "realm-a", &config, Some(root));
        assert!(stated.attention_ledger_opt_in().is_opted_in());
        let place = stated
            .attention_ledger_host()
            .continuity_witness_place()
            .expect("the witness place")
            .clone();
        assert_eq!(
            place,
            AttentionWitnessPlace::in_directory("/var/lib/witness", root, "realm-a")
        );

        let rootless = host_workgraph_service(store(), "realm-a", &config, None);
        assert!(rootless.attention_ledger_opt_in().is_opted_in());
        assert!(
            rootless
                .attention_ledger_host()
                .continuity_witness_place()
                .is_none()
        );
    }

    /// Every session sees the same catalog as the plain tool surface.
    #[test]
    fn the_catalog_is_the_plain_surfaces() {
        let service = WorkGraphService::with_scope(
            Arc::new(MemoryWorkGraphStore::new()),
            "session-tools-realm",
            WorkNamespace::default(),
        );
        let plain = WorkGraphToolSurface::new(service.clone());
        let tools = session_workgraph_tools(service);
        let names = |tools: Arc<[Arc<ToolDef>]>| {
            tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(tools.tools()), names(plain.tools()));
        assert_eq!(tools.tool_catalog().len(), plain.tool_catalog().len());
    }
}
