//! Rows for the mutation class the WorkGraph tool surface declares for each
//! of its calls.
//!
//! A read-only tool access policy admits a call only for a positive
//! read-only declaration of the dispatcher that owns the tool
//! (`meerkat_core::ToolMutationClass`), so what this surface declares decides
//! which WorkGraph calls a read-only session may make. The first row holds
//! the declaration name by name. The second holds what the declaration
//! stands on: each call declared read-only is answered and leaves every
//! store as it was.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use meerkat_core::types::ToolCallView;
use meerkat_core::{AgentToolDispatcher, ToolMutationClass};
use serde_json::{Value, json};
use strum::IntoEnumIterator;

use super::{
    WorkGraphHostedToolContract, WorkGraphToolContract, WorkOrderToolContract,
    WorkRegisterToolContract,
};
use crate::order::{
    WorkActor, WorkExchangeId, WorkMemberSeat, WorkOfferApplyFact, WorkSeatEndFact,
};
use crate::order_service::{WorkOrderHostAnswer, WorkOrderHostFacts};
use crate::order_store::{WorkOrderEventQuery, WorkOrderQuery};
use crate::order_store_tests::namespace;
use crate::register_rows::{REALM, Rig, StoreKind, member};
use crate::store::WorkGraphEventFilter;
use crate::types::{WorkItem, WorkOwnerKey};
use crate::{WorkGraphService, WorkGraphToolSurface};

/// The calls that only read, in catalog order: the one hand-written list of
/// them. Every other call of the four catalogs writes.
const READS: [&str; 11] = [
    "workgraph_get",
    "workgraph_list",
    "workgraph_ready",
    "workgraph_snapshot",
    "workgraph_events",
    "workgraph_wait_status",
    "workgraph_order_get",
    "workgraph_order_list",
    "workgraph_order_pending",
    "workgraph_register_succession",
    "workgraph_register_read",
];

/// The session whose wait the status read is asked about.
const WAITER: &str = "019e63c2-0000-7000-8000-0000000000c7";

/// The names of the four catalogs, in catalog order: the released item
/// tools, the hosted tools, the work order tools, the register tools.
fn catalog_names() -> Vec<&'static str> {
    WorkGraphToolContract::iter()
        .map(|contract| contract.name())
        .chain(WorkGraphHostedToolContract::iter().map(|contract| contract.name()))
        .chain(WorkOrderToolContract::iter().map(|contract| contract.name()))
        .chain(WorkRegisterToolContract::iter().map(|contract| contract.name()))
        .collect()
}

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
            vec![crate::WorkWaitWakeTargetKind::Session],
        ))
    }

    fn wakes_may_be_owed(&self) {}
}

/// A host that seats no member. The two parties of the orders of these rows
/// are principals the host bound, and a work order asks no seat of those.
struct NoMembers;

#[async_trait]
impl WorkOrderHostFacts for NoMembers {
    async fn member_seat(&self, _key: &WorkOwnerKey) -> crate::WorkMemberSeatFact {
        None::<WorkMemberSeat>.into()
    }

    async fn offer_apply(&self, _key: &WorkOwnerKey) -> WorkOfferApplyFact {
        WorkOfferApplyFact::NotApplied
    }

    async fn exchange_generation(
        &self,
        _exchange: &WorkExchangeId,
        _usage: crate::WorkExchangeUse<'_>,
    ) -> crate::WorkExchangeAnswer {
        crate::WorkExchangeAnswer::NotDeclared
    }

    async fn seat_end(&self, _key: &WorkOwnerKey, _seat: WorkMemberSeat) -> WorkSeatEndFact {
        WorkSeatEndFact::CannotTell
    }

    fn commit_while_current(
        &self,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> crate::WorkOrderHoldAnswer {
        // What this host answered: no seat for anybody, and no apply.
        let current = answers.iter().all(|answer| match answer {
            WorkOrderHostAnswer::Seat { seat, .. } => seat.is_none(),
            WorkOrderHostAnswer::Member { seat, apply, .. } => {
                seat.is_none() && *apply == WorkOfferApplyFact::NotApplied
            }
            WorkOrderHostAnswer::SeatEnded { .. } | WorkOrderHostAnswer::Exchange { .. } => false,
        });
        if current {
            commit();
        }
        current.into()
    }
}

fn principal(name: &str) -> WorkOwnerKey {
    WorkOwnerKey::principal(name).expect("principal key")
}

/// The graph's service as a host binds it for the principal `name`, the
/// acting party of every order tool on a surface over it.
fn graph_of(rig: &Rig, name: &str) -> WorkGraphService {
    let host: Arc<dyn WorkOrderHostFacts> = Arc::new(NoMembers);
    rig.graph()
        .bound_to(WorkActor::host_principal(principal(name)).expect("principal actor"))
        .with_order_host_facts(host)
}

/// A surface with every family a host can ask of it: the item tools, the
/// work order tools with `orders_of` as their acting party, and the register
/// tools with the liaison as theirs.
fn every_family(rig: &Rig, orders_of: &str) -> WorkGraphToolSurface {
    WorkGraphToolSurface::new(graph_of(rig, orders_of))
        .with_order_tools()
        .with_register_tools(rig.as_actor("liaison", 3))
}

fn class_of(tools: &WorkGraphToolSurface, name: &str) -> ToolMutationClass {
    tools.tool_mutation_class(name)
}

/// Call `name` on `tools` as a model does, and answer the tool result's
/// JSON. A refused call and an error result both fail the row.
async fn answered(tools: &WorkGraphToolSurface, name: &str, args: Value) -> Value {
    let raw = serde_json::value::RawValue::from_string(args.to_string()).expect("raw arguments");
    let outcome = tools
        .dispatch(ToolCallView {
            id: "call",
            name,
            args: &raw,
        })
        .await
        .unwrap_or_else(|error| panic!("{name} was refused: {error:?}"));
    assert!(
        !outcome.result.is_error,
        "{name} is answered without a tool error: {}",
        outcome.result.text_content()
    );
    serde_json::from_str(&outcome.result.text_content()).expect("a JSON answer")
}

/// What the stores of `rig` hold, as text: the items and the edges of the
/// namespace, the item ledger, the orders and the order ledger, the waits
/// that are waiting, and the register's ledger.
async fn held(rig: &Rig) -> String {
    let namespace = namespace();
    let (_, items, edges) = rig
        .graph
        .read_namespace_graph(REALM, &namespace)
        .await
        .expect("the items and edges");
    let events = rig
        .graph
        .list_events(WorkGraphEventFilter {
            realm_id: Some(REALM.to_string()),
            namespace: Some(namespace.clone()),
            ..WorkGraphEventFilter::default()
        })
        .await
        .expect("the item ledger");
    let orders = rig
        .graph
        .list_orders(WorkOrderQuery::new(REALM, namespace.clone()))
        .await
        .expect("the orders");
    let order_events = rig
        .graph
        .list_order_events(WorkOrderEventQuery::new(REALM, namespace.clone()))
        .await
        .expect("the order ledger");
    let waits = rig
        .graph
        .list_waiting_waits(REALM, &namespace, 1_000)
        .await
        .expect("the waits");
    let register = rig
        .register
        .register_events(REALM, &namespace)
        .await
        .expect("the register's ledger");
    format!(
        "items {items:?}\nedges {edges:?}\nevents {events:?}\norders {orders:?}\n\
         order events {order_events:?}\nwaits {waits:?}\nregister {register:?}"
    )
}

/// The arguments of a transfer offer of `item` to the principal `acceptor`.
fn transfer_to(acceptor: &str, item: &WorkItem, key: &str) -> Value {
    json!({
        "kind": "transfer",
        "acceptor": { "kind": "local", "key": principal(acceptor) },
        "subject": { "item": { "item_id": item.id, "item_revision": item.revision } },
        "input_key": key,
    })
}

/// A wait of the session [`WAITER`] on `item` whose deadline is `ahead` from
/// now, opened as an embedder opens one: recorded, no timer asked.
async fn open_wait(rig: &Rig, item: &WorkItem, ahead: chrono::Duration) {
    let request: crate::OpenWorkWaitRequest = serde_json::from_value(json!({
        "id": item.id,
        "until": "closed",
        "deadline_at": chrono::Utc::now() + ahead,
        "waiter": { "kind": "session", "session_id": WAITER },
    }))
    .expect("wait request");
    rig.graph().open_wait(request).await.expect("open the wait");
}

/// Of the 40 calls of the four catalogs the surface declares exactly the
/// eleven that only read as read-only, and the other 29 as mutating. It
/// declares nothing for a name it does not serve: a surface without the
/// work order or the register tools answers "unknown" for theirs, as it does
/// for a name of no catalog. A tool it has and does not offer at the moment
/// (the wait, over a store no host serves) keeps its declaration. The table
/// of names the surface asks declares nothing for a name of no catalog.
#[test]
fn the_surface_declares_exactly_the_calls_that_only_read_as_read_only() {
    let rig = Rig::on(StoreKind::Memory);
    let tools = every_family(&rig, "alice");
    tools
        .service()
        .wait_timer_slot()
        .expect("the memory store keeps a timer slot")
        .install(Arc::new(ArmingTimer));

    let catalog = catalog_names();
    assert_eq!(
        (
            WorkGraphToolContract::iter().count(),
            WorkGraphHostedToolContract::iter().count(),
            WorkOrderToolContract::iter().count(),
            WorkRegisterToolContract::iter().count(),
        ),
        (15, 3, 9, 13),
        "the four catalogs"
    );
    assert_eq!(catalog.len(), 40);
    let offered: BTreeSet<String> = tools
        .tools()
        .iter()
        .map(|tool| tool.name.to_string())
        .collect();
    assert_eq!(
        offered,
        catalog.iter().map(|name| (*name).to_string()).collect(),
        "a surface with every family, over a store a host serves, offers every call"
    );

    let read_only: Vec<&str> = catalog
        .iter()
        .copied()
        .filter(|name| class_of(&tools, name) == ToolMutationClass::ReadOnly)
        .collect();
    assert_eq!(
        read_only,
        READS.to_vec(),
        "the calls declared read-only are the eleven that only read"
    );
    let not_mutating: Vec<&str> = catalog
        .iter()
        .copied()
        .filter(|name| !READS.contains(name))
        .filter(|name| class_of(&tools, name) != ToolMutationClass::Mutating)
        .collect();
    assert_eq!(
        not_mutating,
        Vec::<&str>::new(),
        "each of the other 29 calls is declared mutating"
    );

    let items_only = WorkGraphToolSurface::new(rig.graph());
    assert_eq!(
        class_of(&items_only, "workgraph_list"),
        ToolMutationClass::ReadOnly,
        "a surface with the item tools alone declares its own reads"
    );
    for name in [
        "workgraph_order_get",
        "workgraph_order_list",
        "workgraph_order_pending",
        "workgraph_register_succession",
        "workgraph_register_read",
        "workgraph_no_such_call",
    ] {
        assert_eq!(
            class_of(&items_only, name),
            ToolMutationClass::Unknown,
            "{name}: a surface declares nothing for a name it does not serve"
        );
    }

    // The declaration goes by the definitions the surface was built with,
    // the test its dispatch routes a name by, and not by the list it offers
    // at the moment. Over a store no host serves yet the wait is not offered
    // and the status read is. The wait keeps the declaration of its catalog
    // there: a read-only policy refuses a call of it whether it is declared
    // mutating or nothing, and the surface itself answers one "unavailable"
    // while no timer is installed.
    let no_host = Rig::on(StoreKind::Memory);
    let unserved = WorkGraphToolSurface::new(no_host.graph());
    let offered_unserved: Vec<String> = unserved
        .tools()
        .iter()
        .map(|tool| tool.name.to_string())
        .collect();
    assert!(
        !offered_unserved.iter().any(|name| name == "workgraph_wait")
            && offered_unserved
                .iter()
                .any(|name| name == "workgraph_wait_status"),
        "an unserved store offers the status read and no wait: {offered_unserved:?}"
    );
    assert_eq!(
        class_of(&unserved, "workgraph_wait"),
        ToolMutationClass::Mutating,
        "a tool the surface has and does not offer now keeps its declaration"
    );
    assert_eq!(
        class_of(&unserved, "workgraph_wait_status"),
        ToolMutationClass::ReadOnly,
        "the status read is offered over an unserved store, and read-only"
    );

    // The table of names declares nothing for a name of no catalog. A
    // surface asks it only for a name it has a definition of, so this is
    // held of the function itself.
    for name in ["workgraph_no_such_call", "list", ""] {
        assert_eq!(
            super::workgraph_tool_mutation_class(name),
            ToolMutationClass::Unknown,
            "{name:?}: no catalog declares this name"
        );
    }
}

/// What the declaration stands on. Each of the eleven calls, made as a
/// model makes it and with something of its own to read (an item, a wait, an
/// order, a responsibility), is answered without a tool error and leaves the
/// stores as they were: the items and edges, the item ledger, the orders and
/// their ledger, the waits and the register's ledger read the same before
/// and after. The status read of a wait whose deadline has passed leaves
/// them as they were too: reading a wait settles nothing. The same
/// comparison sees a write of each of those parts.
async fn each_call_declared_read_only_is_answered_and_leaves_the_stores_as_they_were(
    kind: StoreKind,
) {
    let rig = Rig::on(kind);
    let tools = every_family(&rig, "alice");
    let plan = rig.held_item(&member("liaison"), "release plan").await;
    let annex = rig.held_item(&member("liaison"), "annex").await;
    let brief = rig.held_item(&principal("alice"), "brief").await;
    let second_brief = rig.held_item(&principal("alice"), "second brief").await;
    let opened = answered(
        &tools,
        "workgraph_register_open",
        json!({ "work_id": plan.id, "input_key": "open-1" }),
    )
    .await;
    assert_eq!(opened["outcome"], "committed", "{opened}");
    let offered = answered(
        &tools,
        "workgraph_order_offer",
        transfer_to("bob", &brief, "offer-1"),
    )
    .await;
    assert_eq!(offered["outcome"], "committed", "{offered}");
    let order = offered["receipt"]["order_id"].clone();
    open_wait(&rig, &plan, chrono::Duration::hours(1)).await;

    let reads = [
        ("workgraph_get", json!({ "id": plan.id })),
        ("workgraph_list", json!({})),
        ("workgraph_ready", json!({})),
        ("workgraph_snapshot", json!({})),
        ("workgraph_events", json!({})),
        (
            "workgraph_wait_status",
            json!({ "waiter": { "kind": "session", "session_id": WAITER } }),
        ),
        ("workgraph_order_get", json!({ "order_id": order })),
        ("workgraph_order_list", json!({})),
        ("workgraph_order_pending", json!({})),
        (
            "workgraph_register_succession",
            json!({ "work_id": plan.id }),
        ),
        ("workgraph_register_read", json!({ "work_id": plan.id })),
    ];
    assert_eq!(
        reads.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        READS.to_vec(),
        "the row makes each of the eleven calls"
    );
    let before = held(&rig).await;
    for (name, args) in reads {
        let answer = answered(&tools, name, args).await;
        assert!(answer.is_object(), "{name} answers an object: {answer}");
        assert_eq!(
            held(&rig).await,
            before,
            "{name} leaves the stores as they were"
        );
    }
    let waits = answered(
        &tools,
        "workgraph_wait_status",
        json!({ "waiter": { "kind": "session", "session_id": WAITER } }),
    )
    .await;
    assert_eq!(
        waits["waits"].as_array().map(Vec::len),
        Some(1),
        "the status read had the wait to read: {waits}"
    );
    let read = answered(&tools, "workgraph_order_get", json!({ "order_id": order })).await;
    assert!(
        order
            .as_str()
            .is_some_and(|id| read.to_string().contains(id)),
        "the order read had the order to read: {read}"
    );
    assert_eq!(held(&rig).await, before, "nothing was written by any read");

    // The status read settles nothing. A second wait is opened with a
    // deadline that passes at once, and no host observes the store: read
    // after its deadline, the wait is answered and stays as it is stored.
    // The same comparison sees the wait that was opened.
    open_wait(&rig, &annex, chrono::Duration::milliseconds(300)).await;
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
    let past_a_deadline = held(&rig).await;
    assert_ne!(past_a_deadline, before, "an opened wait is seen");
    let waits = answered(
        &tools,
        "workgraph_wait_status",
        json!({ "waiter": { "kind": "session", "session_id": WAITER } }),
    )
    .await;
    assert!(
        waits["waits"].is_array(),
        "the status read answers: {waits}"
    );
    assert_eq!(
        held(&rig).await,
        past_a_deadline,
        "the status read of a wait past its deadline leaves the stores as they were"
    );

    // The same comparison sees a write of each other part of what is held.
    answered(
        &tools,
        "workgraph_create",
        json!({ "title": "a written item" }),
    )
    .await;
    let after_an_item = held(&rig).await;
    assert_ne!(after_an_item, past_a_deadline, "an item write is seen");

    answered(
        &tools,
        "workgraph_order_offer",
        transfer_to("bob", &second_brief, "offer-2"),
    )
    .await;
    let after_an_order = held(&rig).await;
    assert_ne!(after_an_order, after_an_item, "an order step is seen");

    answered(
        &tools,
        "workgraph_register_open",
        json!({ "work_id": annex.id, "input_key": "open-2" }),
    )
    .await;
    assert_ne!(held(&rig).await, after_an_order, "a register step is seen");
}

/// Run every listed row on the Memory stores and on the SQLite store.
macro_rules! mutation_class_rows {
    ($($row:ident),* $(,)?) => {
        mod on_memory {
            $(
                #[tokio::test]
                async fn $row() {
                    super::$row(super::StoreKind::Memory).await;
                }
            )*
        }

        #[cfg(not(target_arch = "wasm32"))]
        mod on_sqlite {
            $(
                #[tokio::test]
                async fn $row() {
                    super::$row(super::StoreKind::Sqlite).await;
                }
            )*
        }
    };
}

mutation_class_rows!(each_call_declared_read_only_is_answered_and_leaves_the_stores_as_they_were,);
