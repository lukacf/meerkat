//! The definitions the session-scoped WorkGraph tools list.
//!
//! The wait and the status read are shown without their `waiter` argument.
//! Each of the two is built once from the wrapped tools' own definition and
//! listed from then on, a listing shows exactly what is built from the
//! wrapped definition of that moment, and nothing is kept of a wrapped
//! definition that is no longer listed.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use crate::{MemoryWorkGraphStore, WorkGraphService, WorkGraphToolSurface, WorkNamespace};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, Weak};

/// How often each row asks for each of the two listings.
const LISTINGS: usize = 8;

/// The timer of a host that arms every deadline. The wait is offered only
/// where a host has lent one.
struct ArmingTimer;

#[async_trait]
impl crate::WorkWaitTimer for ArmingTimer {
    async fn arm(
        &self,
        request: &crate::WorkWaitTimerRequest,
    ) -> Result<crate::WorkWaitTimerArmed, crate::WorkWaitTimerError> {
        Ok(crate::WorkWaitTimerArmed::new(
            format!("deadline-of-{}", request.wait_id),
            crate::WorkWaitWakeDelivery::Delivered,
            vec![
                crate::WorkWaitWakeTargetKind::Session,
                crate::WorkWaitWakeTargetKind::MobAgentOwner,
            ],
        ))
    }

    fn wakes_may_be_owed(&self) {}
}

/// A service over a memory store no host serves yet: it keeps waits and has
/// no timer installed.
fn service() -> WorkGraphService {
    WorkGraphService::with_scope(
        Arc::new(MemoryWorkGraphStore::new()),
        "definition-realm",
        WorkNamespace::default(),
    )
}

/// A host starts serving `service`: its timer is installed.
fn serve(service: &WorkGraphService) {
    service
        .wait_timer_slot()
        .expect("the memory store keeps a timer slot")
        .install(Arc::new(ArmingTimer));
}

fn session() -> SessionId {
    SessionId::parse("019e63c2-0000-7000-8000-0000000000d1").expect("session id")
}

fn as_json(tool: &ToolDef) -> String {
    serde_json::to_string(tool).expect("a tool definition as JSON")
}

fn names(tools: &[Arc<ToolDef>]) -> Vec<String> {
    tools.iter().map(|tool| tool.name.to_string()).collect()
}

/// Every entry `scoped` lists now is the wrapped tools' entry of now with
/// the definition this adapter builds from the wrapped one, field for
/// field; a tool whose waiter it does not bind is the wrapped tools' own
/// definition; and the tool list holds the same definitions.
fn assert_listed_as_built(
    wrapped: &dyn AgentToolDispatcher,
    scoped: &CurrentSessionWorkGraphToolDispatcher,
    when: &str,
) {
    let wrapped_catalog = wrapped.tool_catalog();
    let catalog = scoped.tool_catalog();
    let tools = scoped.tools();
    assert_eq!(catalog.len(), wrapped_catalog.len(), "{when}");
    assert_eq!(tools.len(), wrapped_catalog.len(), "{when}");
    for ((shown, in_tools), wrapped_entry) in
        catalog.iter().zip(tools.iter()).zip(wrapped_catalog.iter())
    {
        let built = scoped.shown_tool_def(&wrapped_entry.tool);
        let name = &built.name;
        assert_eq!(shown.tool.name, built.name, "{when}");
        assert_eq!(
            shown.tool.description, built.description,
            "{when}: the description of {name}"
        );
        assert_eq!(
            shown.tool.input_schema, built.input_schema,
            "{when}: the schema of {name}"
        );
        assert_eq!(
            shown.tool.provenance, built.provenance,
            "{when}: the provenance of {name}"
        );
        assert_eq!(
            shown.tool.audience, built.audience,
            "{when}: the audience of {name}"
        );
        assert_eq!(
            as_json(&shown.tool),
            as_json(&built),
            "{when}: {name} as JSON"
        );
        assert_eq!(
            as_json(in_tools),
            as_json(&built),
            "{when}: {name} in the tool list"
        );
        if !binds_waiter(name.as_str()) {
            assert!(
                Arc::ptr_eq(&shown.tool, &wrapped_entry.tool)
                    && Arc::ptr_eq(in_tools, &wrapped_entry.tool),
                "{when}: {name} is the wrapped tools' own definition"
            );
        }
        let mut expected = wrapped_entry.clone();
        expected.tool = built;
        assert_eq!(
            format!("{shown:?}"),
            format!("{expected:?}"),
            "{when}: the whole catalogue entry"
        );
    }
}

/// The cost row: however often the tools are listed, the wait and the
/// status read the session is shown are built once each.
#[test]
fn the_bound_definitions_are_built_once_for_many_listings() {
    let service = service();
    serve(&service);
    let wrapped: Arc<dyn AgentToolDispatcher> = Arc::new(WorkGraphToolSurface::new(service));
    let scoped = CurrentSessionWorkGraphToolDispatcher::new(Arc::clone(&wrapped), session());

    let catalogs: Vec<_> = (0..LISTINGS).map(|_| scoped.tool_catalog()).collect();
    let lists: Vec<_> = (0..LISTINGS).map(|_| scoped.tools()).collect();

    let mut definitions: BTreeMap<String, BTreeSet<*const ToolDef>> = BTreeMap::new();
    for tool in catalogs
        .iter()
        .flat_map(|catalog| catalog.iter().map(|entry| &entry.tool))
        .chain(lists.iter().flat_map(|list| list.iter()))
    {
        definitions
            .entry(tool.name.to_string())
            .or_default()
            .insert(Arc::as_ptr(tool));
    }
    assert!(
        definitions.contains_key(WAIT_TOOL) && definitions.contains_key(WAIT_STATUS_TOOL),
        "a served store offers the wait and the status read: {:?}",
        definitions.keys().collect::<Vec<_>>()
    );
    let built_again: Vec<String> = definitions
        .iter()
        .filter(|(_, built)| built.len() != 1)
        .map(|(name, built)| format!("{name}: {}", built.len()))
        .collect();
    assert!(
        built_again.is_empty(),
        "{LISTINGS} catalogue listings and {LISTINGS} tool listings, all held, hand out one \
         definition of each tool; definitions handed out: {built_again:?}"
    );
}

/// What a listing shows does not change: at the first listing and at every
/// later one, each definition is the one the adapter builds from the
/// wrapped tools' own. An adapter bound to a session and one bound to an
/// owner, over the same wrapped tools, each list their own.
#[test]
fn a_listing_shows_each_definition_as_built_from_the_wrapped_one() {
    let service = service();
    serve(&service);
    let wrapped: Arc<dyn AgentToolDispatcher> = Arc::new(WorkGraphToolSurface::new(service));
    let for_session = CurrentSessionWorkGraphToolDispatcher::new(Arc::clone(&wrapped), session());
    let for_owner = CurrentSessionWorkGraphToolDispatcher::for_owner(
        Arc::clone(&wrapped),
        WorkOwnerKey::mob_agent("crew", "scout").expect("owner key"),
    );

    for listing in 1..=3 {
        assert_listed_as_built(
            wrapped.as_ref(),
            &for_session,
            &format!("listing {listing} of the session's tools"),
        );
        assert_listed_as_built(
            wrapped.as_ref(),
            &for_owner,
            &format!("listing {listing} of the owner's tools"),
        );
    }
    let wait = |scoped: &CurrentSessionWorkGraphToolDispatcher| {
        scoped
            .tools()
            .iter()
            .find(|tool| tool.name == WAIT_TOOL)
            .map(|tool| tool.description.clone())
            .expect("the wait is listed")
    };
    assert!(
        wait(&for_session)
            .ends_with("The waiter is the session that calls this tool; it is not an argument.")
    );
    assert!(
        wait(&for_owner)
            .ends_with("The waiter is the agent that calls this tool; it is not an argument.")
    );
}

/// The wrapped tools offer the wait only while a host serves the store. A
/// host that starts serving after the tools were listed shows in the next
/// listing: the wait is there, bound as every listing binds it.
#[test]
fn a_host_that_starts_serving_shows_in_the_next_listing() {
    let service = service();
    let wrapped: Arc<dyn AgentToolDispatcher> =
        Arc::new(WorkGraphToolSurface::new(service.clone()));
    let scoped = CurrentSessionWorkGraphToolDispatcher::new(Arc::clone(&wrapped), session());

    for _ in 0..LISTINGS {
        assert_listed_as_built(wrapped.as_ref(), &scoped, "no host serves the store");
    }
    let unserved = names(&scoped.tools());
    assert!(
        !unserved.iter().any(|name| name == WAIT_TOOL)
            && unserved.iter().any(|name| name == WAIT_STATUS_TOOL),
        "an unserved store offers the status read and no wait: {unserved:?}"
    );

    serve(&service);
    for _ in 0..LISTINGS {
        assert_listed_as_built(wrapped.as_ref(), &scoped, "a host serves the store");
    }
    let tools = scoped.tools();
    let wait = tools
        .iter()
        .find(|tool| tool.name == WAIT_TOOL)
        .expect("a served store offers the wait");
    assert!(
        wait.input_schema["properties"]
            .get(WAITER_ARGUMENT)
            .is_none(),
        "the wait is shown without its waiter: {}",
        wait.input_schema
    );
}

/// Wrapped tools that build their definitions at every listing, each
/// stating which listing it was built at, and remember each one they
/// handed out.
#[derive(Default)]
struct RebuildingTools {
    handed_out: Mutex<Vec<Weak<ToolDef>>>,
}

impl RebuildingTools {
    const IN_ONE_LISTING: usize = 3;
    /// Of those, the tools whose waiter the adapter binds.
    const BOUND_IN_ONE_LISTING: usize = 2;

    /// The definition of `name` as listing number `listing` builds it.
    fn definition(name: &str, listing: usize) -> ToolDef {
        ToolDef::new(
            name,
            format!("Built at listing {listing}."),
            json!({
                "type": "object",
                "properties": { "id": { "type": "string" }, "waiter": { "type": "object" } },
                "required": ["id", "waiter"]
            }),
        )
    }

    /// How many listings these tools have made.
    fn listings(&self) -> usize {
        self.handed_out.lock().unwrap().len() / Self::IN_ONE_LISTING
    }
}

#[async_trait]
impl AgentToolDispatcher for RebuildingTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        let mut handed_out = self.handed_out.lock().unwrap();
        let listing = handed_out.len() / Self::IN_ONE_LISTING + 1;
        let tools: Vec<Arc<ToolDef>> = [WAIT_TOOL, WAIT_STATUS_TOOL, "workgraph_get"]
            .into_iter()
            .map(|name| Arc::new(Self::definition(name, listing)))
            .collect();
        handed_out.extend(tools.iter().map(Arc::downgrade));
        tools.into()
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Err(ToolError::not_found(call.name))
    }
}

/// Nothing is kept of a wrapped definition that is listed no more: over
/// wrapped tools that build theirs at every listing, each listing shows
/// what is built from that listing's own definitions, and afterwards the
/// adapter holds on to the bound definitions of one listing at most.
#[test]
fn nothing_is_kept_of_a_wrapped_definition_that_is_listed_no_more() {
    let wrapped = Arc::new(RebuildingTools::default());
    let scoped = CurrentSessionWorkGraphToolDispatcher::new(
        Arc::clone(&wrapped) as Arc<dyn AgentToolDispatcher>,
        session(),
    );
    let assert_built_from_the_latest = |shown: &[Arc<ToolDef>], when: &str| {
        let listing = wrapped.listings();
        assert_eq!(shown.len(), RebuildingTools::IN_ONE_LISTING, "{when}");
        for tool in shown {
            let built = scoped.shown_tool_def(&Arc::new(RebuildingTools::definition(
                tool.name.as_str(),
                listing,
            )));
            assert_eq!(as_json(tool), as_json(&built), "{when}");
        }
    };

    for listing in 1..=LISTINGS {
        let catalog = scoped.tool_catalog();
        let in_catalog: Vec<Arc<ToolDef>> = catalog
            .iter()
            .map(|entry| Arc::clone(&entry.tool))
            .collect();
        assert_built_from_the_latest(&in_catalog, &format!("catalogue listing {listing}"));
        let tools = scoped.tools();
        assert_built_from_the_latest(&tools, &format!("tool listing {listing}"));
    }

    let handed_out = wrapped.handed_out.lock().unwrap();
    let still_held = handed_out
        .iter()
        .filter(|definition| definition.strong_count() > 0)
        .count();
    assert!(
        still_held <= RebuildingTools::BOUND_IN_ONE_LISTING,
        "of the {} definitions the wrapped tools handed out, {still_held} are still held; one \
         listing has {} whose waiter the adapter binds",
        handed_out.len(),
        RebuildingTools::BOUND_IN_ONE_LISTING
    );
}
