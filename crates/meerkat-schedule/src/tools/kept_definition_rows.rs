//! The definitions the session-scoped schedule tools list.
//!
//! Each is built once from the wrapped tools' own definition and listed
//! from then on, a listing shows exactly what is built from the wrapped
//! definition of that moment, and nothing is kept of a wrapped definition
//! that is no longer listed.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use crate::MemoryScheduleStore;
use std::collections::BTreeMap;
use std::sync::{Mutex, Weak};

/// How often each row asks for each of the two listings.
const LISTINGS: usize = 8;

const CREATE: &str = "meerkat_schedule_create";
const UPDATE: &str = "meerkat_schedule_update";

/// A condition host that registered nothing. While one is attached, the
/// schedule tools offer the form of their list with the condition member.
struct NoCondition;

#[async_trait]
impl crate::ScheduleConditionHost for NoCondition {
    fn is_registered(&self, _name: &crate::ScheduleConditionName) -> bool {
        false
    }

    async fn check(
        &self,
        _name: &crate::ScheduleConditionName,
        _occurrence: &crate::Occurrence,
    ) -> crate::ScheduleConditionVerdict {
        crate::ScheduleConditionVerdict::Met
    }
}

struct ScheduleTools {
    service: ScheduleService,
    wrapped: Arc<dyn AgentToolDispatcher>,
    scoped: CurrentSessionScheduleToolDispatcher,
}

/// The schedule tools over a memory store, and the same tools as one
/// session is offered them.
fn schedule_tools() -> ScheduleTools {
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    let wrapped: Arc<dyn AgentToolDispatcher> =
        Arc::new(ScheduleToolDispatcher::new(service.clone()));
    let scoped = CurrentSessionScheduleToolDispatcher::new(Arc::clone(&wrapped), SessionId::new());
    ScheduleTools {
        service,
        wrapped,
        scoped,
    }
}

fn as_json(tool: &ToolDef) -> String {
    serde_json::to_string(tool).expect("a tool definition as JSON")
}

fn named<'a>(tools: &'a [Arc<ToolDef>], name: &str) -> &'a Arc<ToolDef> {
    tools
        .iter()
        .find(|tool| tool.name == name)
        .unwrap_or_else(|| panic!("{name} is listed"))
}

/// Every entry `scoped` lists now is the wrapped tools' entry of now with
/// the definition built from the wrapped one, field for field, and the tool
/// list holds the same definitions.
fn assert_listed_as_built(
    wrapped: &dyn AgentToolDispatcher,
    scoped: &CurrentSessionScheduleToolDispatcher,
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
        let built = current_session_tool_def(&wrapped_entry.tool);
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
        let mut expected = wrapped_entry.clone();
        expected.tool = Arc::new(built);
        assert_eq!(
            format!("{shown:?}"),
            format!("{expected:?}"),
            "{when}: the whole catalogue entry"
        );
    }
}

/// The cost row: however often the tools are listed, each definition the
/// session is shown is built once.
#[test]
fn the_session_scoped_definitions_are_built_once_for_many_listings() {
    let tools = schedule_tools();

    let catalogs: Vec<_> = (0..LISTINGS).map(|_| tools.scoped.tool_catalog()).collect();
    let lists: Vec<_> = (0..LISTINGS).map(|_| tools.scoped.tools()).collect();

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
    assert_eq!(
        definitions.keys().cloned().collect::<Vec<_>>(),
        tools
            .wrapped
            .tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>(),
        "every schedule tool is listed"
    );
    assert!(definitions.contains_key(CREATE) && definitions.contains_key(UPDATE));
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
/// later one, each definition is the one built from the wrapped tools' own.
#[test]
fn a_listing_shows_each_definition_as_built_from_the_wrapped_one() {
    let tools = schedule_tools();

    for listing in 1..=3 {
        assert_listed_as_built(
            tools.wrapped.as_ref(),
            &tools.scoped,
            &format!("listing {listing}"),
        );
    }
    let shown = tools.scoped.tools();
    for name in [CREATE, UPDATE] {
        assert!(
            as_json(named(&shown, name)).contains("current_session"),
            "{name} offers the session its own shortcut"
        );
    }
}

/// The wrapped tools offer another form of their list while a host answers
/// for conditions. A host that is attached after the tools were listed, and
/// one that is gone again, shows in the next listing.
#[test]
fn a_condition_host_that_comes_and_goes_shows_in_the_next_listing() {
    let tools = schedule_tools();
    let create =
        |scoped: &CurrentSessionScheduleToolDispatcher| as_json(named(&scoped.tools(), CREATE));

    for _ in 0..LISTINGS {
        assert_listed_as_built(tools.wrapped.as_ref(), &tools.scoped, "no host attached");
    }
    let without_host = create(&tools.scoped);

    let host: Arc<dyn crate::ScheduleConditionHost> = Arc::new(NoCondition);
    tools.service.attach_condition_host(&host);
    for _ in 0..LISTINGS {
        assert_listed_as_built(tools.wrapped.as_ref(), &tools.scoped, "a host attached");
    }
    let with_host = create(&tools.scoped);
    assert_ne!(
        without_host, with_host,
        "the create tool has another definition while a host answers for conditions"
    );

    drop(host);
    for _ in 0..LISTINGS {
        assert_listed_as_built(tools.wrapped.as_ref(), &tools.scoped, "the host is gone");
    }
    assert_eq!(create(&tools.scoped), without_host);
}

/// Wrapped tools that build their definitions at every listing, each
/// stating which listing it was built at, and remember each one they
/// handed out.
#[derive(Default)]
struct RebuildingTools {
    handed_out: Mutex<Vec<Weak<ToolDef>>>,
}

impl RebuildingTools {
    const IN_ONE_LISTING: usize = 2;

    /// The definition of `name` as listing number `listing` builds it.
    fn definition(name: &str, listing: usize) -> ToolDef {
        ToolDef::new(
            name,
            format!("Built at listing {listing}."),
            json!({"type": "object", "properties": {}, "required": []}),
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
        let tools: Vec<Arc<ToolDef>> = [CREATE, "meerkat_schedule_list"]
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
/// adapter holds on to the definitions of one listing at most.
#[test]
fn nothing_is_kept_of_a_wrapped_definition_that_is_listed_no_more() {
    let wrapped = Arc::new(RebuildingTools::default());
    let scoped = CurrentSessionScheduleToolDispatcher::new(
        Arc::clone(&wrapped) as Arc<dyn AgentToolDispatcher>,
        SessionId::new(),
    );
    let assert_built_from_the_latest = |shown: &[Arc<ToolDef>], when: &str| {
        let listing = wrapped.listings();
        assert_eq!(shown.len(), RebuildingTools::IN_ONE_LISTING, "{when}");
        for tool in shown {
            let built =
                current_session_tool_def(&RebuildingTools::definition(tool.name.as_str(), listing));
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
        still_held <= RebuildingTools::IN_ONE_LISTING,
        "of the {} definitions the wrapped tools handed out, {still_held} are still held; one \
         listing has {}",
        handed_out.len(),
        RebuildingTools::IN_ONE_LISTING
    );
}

/// Wrapped tools whose list a row changes: a definition they list stays the
/// object it is until the row replaces it.
#[derive(Default)]
struct ListedTools {
    listed: Mutex<Vec<Arc<ToolDef>>>,
}

impl ListedTools {
    /// A definition of `name` that says `text`.
    fn definition(name: &str, text: &str) -> Arc<ToolDef> {
        Arc::new(ToolDef::new(
            name,
            text,
            json!({"type": "object", "properties": {}, "required": []}),
        ))
    }

    /// Change the list these tools hand out from now on.
    fn change(&self, change: impl FnOnce(&mut Vec<Arc<ToolDef>>)) {
        change(&mut self.listed.lock().unwrap());
    }
}

#[async_trait]
impl AgentToolDispatcher for ListedTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.listed.lock().unwrap().clone().into()
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Err(ToolError::not_found(call.name))
    }
}

/// A wrapped list that changes in part is shown as the list of now. A tool
/// added at the end, while the definitions before it stay the objects they
/// were, is listed with them; so is a list that loses its last tool, a list
/// one of whose definitions is replaced, and a list in another order. A
/// definition the wrapped tools go on listing keeps the definition built for
/// it; a replaced one is built again.
#[test]
fn a_wrapped_list_that_changes_in_part_is_shown_as_the_list_of_now() {
    let wrapped = Arc::new(ListedTools::default());
    wrapped.change(|listed| {
        listed.extend([
            ListedTools::definition(CREATE, "create, as first listed"),
            ListedTools::definition(UPDATE, "update, as first listed"),
            ListedTools::definition("meerkat_schedule_list", "list, as first listed"),
        ]);
    });
    let scoped = CurrentSessionScheduleToolDispatcher::new(
        Arc::clone(&wrapped) as Arc<dyn AgentToolDispatcher>,
        SessionId::new(),
    );
    let shown = |when: &str| {
        for listing in 1..=3 {
            assert_listed_as_built(
                wrapped.as_ref(),
                &scoped,
                &format!("{when}, listing {listing}"),
            );
        }
        scoped.tools()
    };
    let same_object = |earlier: &[Arc<ToolDef>], later: &[Arc<ToolDef>], place: usize| {
        earlier
            .get(place)
            .zip(later.get(place))
            .is_some_and(|(earlier, later)| Arc::ptr_eq(earlier, later))
    };
    let first = shown("as first listed");
    assert_eq!(first.len(), 3);

    wrapped.change(|listed| {
        listed.push(ListedTools::definition(
            "meerkat_schedule_get",
            "get, added at the end",
        ));
    });
    let grown = shown("a tool added at the end");
    assert_eq!(grown.len(), 4, "the added tool is listed");
    for place in 0..first.len() {
        assert!(
            same_object(&first, &grown, place),
            "place {place} is the wrapped definition it was and keeps the definition built for it"
        );
    }

    wrapped.change(|listed| {
        listed.pop();
    });
    let shrunk = shown("the last tool listed no more");
    assert_eq!(shrunk.len(), 3, "the dropped tool is listed no more");

    wrapped.change(|listed| {
        if let Some(create) = listed.first_mut() {
            *create = ListedTools::definition(CREATE, "create, replaced");
        }
    });
    let replaced = shown("one definition replaced");
    assert!(
        !same_object(&first, &replaced, 0),
        "the replaced definition is built again"
    );
    for place in 1..first.len() {
        assert!(
            same_object(&first, &replaced, place),
            "place {place} was not replaced and keeps the definition built for it"
        );
    }

    wrapped.change(|listed| listed.reverse());
    shown("listed in another order");
}
