//! Rows for the agent-facing work order tools, each through the tool
//! surface on the Memory store: what an agent can do with the nine tools,
//! and what it cannot. The order service's own rows
//! (`order_service_tests.rs`, `order_service_rows.rs`) hold what the
//! service decides; these hold what the tools add to it, which is nothing
//! but the way in: the acting party is the bound actor and no argument, a
//! refusal is the service's value unchanged, a read is the reader's, and a
//! surface the host did not ask the tools of has none.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use meerkat_core::error::ToolError;
use meerkat_core::types::ToolCallView;
use meerkat_core::{AgentToolDispatcher, ToolDispatchContext};
use serde_json::{Value, json};

use super::{
    WorkGraphToolErrorCode, WorkOrderAcceptArgs, WorkOrderCloseArgs, WorkOrderDeclineArgs,
    WorkOrderGetArgs, WorkOrderListAnswer, WorkOrderOfferArgs, WorkOrderPendingArgs,
    WorkOrderSeverArgs, WorkOrderToolContract, WorkOrderToolError, WorkOrderWithdrawArgs,
    WorkOrderWriteAnswer, handle_work_order_tools_call, unscoped_workgraph_tools_list,
    work_order_tool_names, work_order_tools_list, workgraph_platform_capability_manifest,
    workgraph_tool_names, workgraph_tools_list,
};
use crate::order::{
    ProposedWorkItem, WorkActor, WorkCounterpartOrderRef, WorkExchangeId, WorkMemberSeat,
    WorkOfferApplyFact, WorkOrderCloseOutcome, WorkOrderDesignation, WorkOrderFilter, WorkOrderId,
    WorkOrderKind, WorkOrderParent, WorkOrderReason, WorkOrderReasonCode, WorkOrderRefusal,
    WorkOrderRole, WorkOrderState, WorkOrderSubject, WorkOrderTerms, WorkSeatEndFact,
};
use crate::order_service::{WorkOrderHostAnswer, WorkOrderHostFacts};
use crate::order_store::WorkOrderQuery;
use crate::store::{MemoryWorkGraphStore, WorkGraphStore};
use crate::types::{
    ClaimWorkItemRequest, CreateWorkItemRequest, WorkAdmissionKey, WorkItem, WorkItemId,
    WorkNamespace, WorkOwner, WorkOwnerKey,
};
use crate::{
    AttentionDelegatedAuthority, AttentionProjectionPolicy, GoalAttentionTarget, GoalCreateRequest,
    WorkAttentionMode, WorkCompletionPolicy, WorkGraphService, WorkGraphToolSurface,
};

const REALM: &str = "realm.alpha";
const INCARNATION: &str = "0190a7c8-1111-4222-8333-444455556666";

/// The nine tools, in catalog order: the one hand-written list of them.
const ORDER_TOOL_NAMES: &[&str] = &[
    "workgraph_order_offer",
    "workgraph_order_accept",
    "workgraph_order_decline",
    "workgraph_order_withdraw",
    "workgraph_order_close",
    "workgraph_order_sever",
    "workgraph_order_get",
    "workgraph_order_list",
    "workgraph_order_pending",
];

/// What the host of a row answers about mob members, and its hold: a commit
/// runs only while every answer it is asked to hold is the one it would
/// give now. A member the row said nothing of has no seat and no apply. A
/// seat the row ended is known to have ended; of a seat that is merely not
/// there the host cannot tell.
#[derive(Default)]
struct HostAnswers {
    seats: Mutex<BTreeMap<String, WorkMemberSeat>>,
    applies: Mutex<BTreeMap<String, WorkOfferApplyFact>>,
    ended: Mutex<BTreeSet<(String, WorkMemberSeat)>>,
}

impl HostAnswers {
    fn seated(self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> Self {
        self.seats
            .lock()
            .expect("seats")
            .insert(key.canonical(), seat);
        self
    }

    fn apply(self, key: &WorkOwnerKey, apply: WorkOfferApplyFact) -> Self {
        self.applies
            .lock()
            .expect("applies")
            .insert(key.canonical(), apply);
        self
    }

    fn seat_now(&self, key: &WorkOwnerKey) -> Option<WorkMemberSeat> {
        self.seats
            .lock()
            .expect("seats")
            .get(&key.canonical())
            .copied()
    }

    /// The member is seated nowhere any more, and the host has no record
    /// of its seat having ended: it cannot tell.
    fn lose_sight_of(&self, key: &WorkOwnerKey) -> Option<WorkMemberSeat> {
        self.seats.lock().expect("seats").remove(&key.canonical())
    }

    /// The seat `seat` of `key` ended, and the host knows it.
    fn end_seat(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) {
        self.seats.lock().expect("seats").remove(&key.canonical());
        self.ended
            .lock()
            .expect("ended")
            .insert((key.canonical(), seat));
    }

    fn seat_end_now(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> WorkSeatEndFact {
        if self
            .ended
            .lock()
            .expect("ended")
            .contains(&(key.canonical(), seat))
        {
            WorkSeatEndFact::Ended
        } else if self.seat_now(key) == Some(seat) {
            WorkSeatEndFact::Stands
        } else {
            WorkSeatEndFact::CannotTell
        }
    }

    fn apply_now(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        self.applies
            .lock()
            .expect("applies")
            .get(&key.canonical())
            .copied()
            .unwrap_or(WorkOfferApplyFact::NotApplied)
    }
}

#[async_trait]
impl WorkOrderHostFacts for HostAnswers {
    async fn member_seat(&self, key: &WorkOwnerKey) -> crate::WorkMemberSeatFact {
        self.seat_now(key).into()
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        self.apply_now(key)
    }

    async fn exchange_generation(
        &self,
        _exchange: &WorkExchangeId,
        _usage: crate::WorkExchangeUse<'_>,
    ) -> crate::WorkExchangeAnswer {
        crate::WorkExchangeAnswer::NotDeclared
    }

    async fn seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> WorkSeatEndFact {
        self.seat_end_now(key, seat)
    }

    fn commit_while_current(
        &self,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> crate::WorkOrderHoldAnswer {
        let current = answers.iter().all(|answer| match answer {
            WorkOrderHostAnswer::Seat { key, seat } => self.seat_now(key) == *seat,
            WorkOrderHostAnswer::Member { key, seat, apply } => {
                self.seat_now(key) == *seat && self.apply_now(key) == *apply
            }
            WorkOrderHostAnswer::SeatEnded { key, seat } => {
                self.seat_end_now(key, *seat) == WorkSeatEndFact::Ended
            }
            // This host declares no exchange: it holds no such answer.
            WorkOrderHostAnswer::Exchange { .. } => false,
        });
        if current {
            commit();
        }
        current.into()
    }
}

/// One store, the host's answers, and a tool surface for each agent of a
/// row: what a host builds for the members of one graph.
struct Rig {
    store: Arc<MemoryWorkGraphStore>,
    answers: Arc<HostAnswers>,
}

impl Rig {
    fn new() -> Self {
        Self::with_answers(HostAnswers::default())
    }

    fn with_answers(answers: HostAnswers) -> Self {
        Self {
            store: Arc::new(MemoryWorkGraphStore::new()),
            answers: Arc::new(answers),
        }
    }

    /// The graph's service, bound to nobody.
    fn unbound(&self) -> WorkGraphService {
        let store: Arc<dyn WorkGraphStore> = self.store.clone();
        WorkGraphService::with_scope(store, REALM, WorkNamespace::default())
    }

    /// The service the host binds for `actor`.
    fn service_of(&self, actor: WorkActor) -> WorkGraphService {
        let answers: Arc<dyn WorkOrderHostFacts> = self.answers.clone();
        self.unbound()
            .bound_to(actor)
            .with_order_host_facts(answers)
    }

    /// The tools of the agent the host bound as `actor`.
    fn tools_of(&self, actor: WorkActor) -> WorkGraphToolSurface {
        WorkGraphToolSurface::new(self.service_of(actor)).with_order_tools()
    }

    fn principal(&self, name: &str) -> WorkGraphToolSurface {
        self.tools_of(principal_actor(name))
    }

    /// An item `owner` holds the claim of.
    async fn item_held_by(&self, owner: &WorkOwnerKey, title: &str) -> WorkItem {
        let service = self.unbound();
        let item = service
            .create(CreateWorkItemRequest {
                title: title.to_string(),
                ..CreateWorkItemRequest::default()
            })
            .await
            .expect("create item");
        service
            .claim(ClaimWorkItemRequest {
                id: item.id,
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                owner: WorkOwner::new(owner.clone()),
                lease_seconds: None,
                lease_expires_at: None,
            })
            .await
            .expect("claim item")
    }

    async fn item(&self, id: &str) -> WorkItem {
        self.unbound()
            .get(None, None, WorkItemId::new(id).expect("item id"))
            .await
            .expect("the item")
    }

    /// How many orders the store holds, whoever they belong to.
    async fn stored_orders(&self) -> usize {
        self.store
            .list_orders(WorkOrderQuery::new(REALM, WorkNamespace::default()))
            .await
            .expect("orders")
            .len()
    }
}

fn principal_key(name: &str) -> WorkOwnerKey {
    WorkOwnerKey::principal(name).expect("principal key")
}

fn principal_actor(name: &str) -> WorkActor {
    WorkActor::host_principal(principal_key(name)).expect("principal actor")
}

fn member_key(name: &str) -> WorkOwnerKey {
    WorkOwnerKey::mob_agent("mob-1", name).expect("member key")
}

fn seat(generation: u64) -> WorkMemberSeat {
    WorkMemberSeat::new(INCARNATION.parse().expect("incarnation"), generation)
}

fn member_actor(name: &str, generation: u64) -> WorkActor {
    WorkActor::mob_member(member_key(name), seat(generation)).expect("member actor")
}

/// The designation of a local owner, as an agent writes it.
fn local(key: &WorkOwnerKey) -> Value {
    json!({ "kind": "local", "key": key })
}

/// The arguments of a transfer offer of `item` to `acceptor` under `key`.
fn transfer_args(acceptor: &WorkOwnerKey, item: &WorkItem, key: &str) -> Value {
    json!({
        "kind": "transfer",
        "acceptor": local(acceptor),
        "subject": { "item": { "item_id": item.id, "item_revision": item.revision } },
        "input_key": key,
    })
}

/// Call `name` on `tools` as a model does: raw JSON arguments in, the tool
/// result's text out.
async fn call(tools: &WorkGraphToolSurface, name: &str, args: Value) -> Result<Value, ToolError> {
    let raw = serde_json::value::RawValue::from_string(args.to_string()).expect("raw arguments");
    let outcome = tools
        .dispatch(ToolCallView {
            id: "call",
            name,
            args: &raw,
        })
        .await?;
    assert!(!outcome.result.is_error, "an answer is no error result");
    Ok(serde_json::from_str(&outcome.result.text_content()).expect("a JSON answer"))
}

async fn answer(tools: &WorkGraphToolSurface, name: &str, args: Value) -> Value {
    call(tools, name, args)
        .await
        .unwrap_or_else(|error| panic!("{name} was refused: {error:?}"))
}

async fn error(tools: &WorkGraphToolSurface, name: &str, args: Value) -> ToolError {
    match call(tools, name, args).await {
        Err(error) => error,
        Ok(answer) => panic!("{name} was answered: {answer}"),
    }
}

/// The refusal code of a refused call: the typed refusal beside the text.
fn refusal_code(error: &ToolError) -> String {
    let ToolError::ExecutionFailedWithData { data, .. } = error else {
        panic!("expected a typed refusal, got {error:?}");
    };
    data["refusal"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("a refusal carries its code: {data}"))
        .to_string()
}

/// The text of a failure that is no refusal of the order service.
fn failure_text(error: &ToolError) -> &str {
    let ToolError::ExecutionFailed { message } = error else {
        panic!("expected an untyped tool failure, got {error:?}");
    };
    message
}

/// The order a committed offer created, and its version.
fn committed(outcome: &Value) -> (String, u64) {
    assert_eq!(outcome["outcome"], "committed", "{outcome}");
    (
        outcome["receipt"]["order_id"]
            .as_str()
            .expect("order id")
            .to_string(),
        outcome["receipt"]["order_version"]
            .as_u64()
            .expect("order version"),
    )
}

fn order_ids(page: &Value) -> Vec<String> {
    page["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| row["id"].as_str().expect("order id").to_string())
        .collect()
}

/// `args` of a write or a list, asking for the whole answer.
fn full(mut args: Value) -> Value {
    args["answer"] = json!("full");
    args
}

fn listed<'a>(tools: &'a [Value], name: &str) -> &'a Value {
    tools
        .iter()
        .find(|tool| tool["name"] == name)
        .unwrap_or_else(|| panic!("{name} is listed"))
}

fn property_names(tool: &Value) -> BTreeSet<String> {
    tool["inputSchema"]["properties"]
        .as_object()
        .expect("properties")
        .keys()
        .cloned()
        .collect()
}

fn field_names<T: serde::Serialize>(value: &T) -> BTreeSet<String> {
    serde_json::to_value(value)
        .expect("wire form")
        .as_object()
        .expect("an object")
        .keys()
        .cloned()
        .collect()
}

fn surface_names(tools: &WorkGraphToolSurface) -> Vec<String> {
    tools
        .tools()
        .iter()
        .map(|tool| tool.name.to_string())
        .collect()
}

// ---------------------------------------------------------------------------
// The catalog and where it is offered
// ---------------------------------------------------------------------------

#[test]
fn the_order_tool_catalog_is_the_nine_tools_and_part_of_the_family_vocabulary() {
    assert_eq!(work_order_tool_names(), ORDER_TOOL_NAMES);
    let defined: Vec<&str> = work_order_tools_list()
        .iter()
        .map(|tool| tool["name"].as_str().expect("name"))
        .map(|name| {
            *ORDER_TOOL_NAMES
                .iter()
                .find(|known| **known == name)
                .unwrap_or_else(|| panic!("{name} is outside the catalog"))
        })
        .collect();
    assert_eq!(defined, ORDER_TOOL_NAMES, "one definition per name");
    for name in ORDER_TOOL_NAMES {
        let contract = WorkOrderToolContract::from_name(name).expect("a catalog name");
        assert_eq!(contract.name(), *name);
    }
    assert_eq!(WorkOrderToolContract::from_name("workgraph_claim"), None);

    // The family's vocabulary names them, so a tool restriction can name
    // each by its own name whether or not a build offers it.
    let vocabulary = workgraph_tool_names();
    for name in ORDER_TOOL_NAMES {
        assert!(vocabulary.contains(name), "{name} is in the vocabulary");
    }

    // No list a host gets without asking for the order tools holds one:
    // the item tools' list, the unscoped MCP list, the platform manifest.
    let elsewhere: Vec<String> = workgraph_tools_list()
        .iter()
        .chain(unscoped_workgraph_tools_list().iter())
        .map(|tool| tool["name"].as_str().expect("name").to_string())
        .chain(
            workgraph_platform_capability_manifest(true)
                .into_iter()
                .map(|row| row.name),
        )
        .collect();
    for name in ORDER_TOOL_NAMES {
        assert!(!elsewhere.iter().any(|listed| listed == name), "{name}");
    }
}

#[tokio::test]
async fn a_surface_the_host_did_not_ask_the_order_tools_of_has_none() {
    let rig = Rig::new();
    // The service is bound and has the host's answers: it could serve
    // every order call. The surface still offers none unasked.
    let without = WorkGraphToolSurface::new(rig.service_of(principal_actor("alice")));
    assert!(!without.offers_order_tools());
    let names = surface_names(&without);
    let catalog: Vec<String> = without
        .tool_catalog()
        .iter()
        .map(|entry| entry.tool.name.to_string())
        .collect();
    for name in ORDER_TOOL_NAMES {
        assert!(!names.iter().any(|listed| listed == name), "{name} listed");
        assert!(!catalog.iter().any(|listed| listed == name), "{name}");
        let refused = error(&without, name, json!({})).await;
        assert!(
            matches!(&refused, ToolError::NotFound { name: missing } if missing == name),
            "{name}: {refused:?}"
        );
    }
    assert_eq!(rig.stored_orders().await, 0);

    // Asked, the same service's surface lists the item tools and then the
    // nine, each with the family's provenance, and still serves an item
    // tool.
    let with = rig.principal("alice");
    assert!(with.offers_order_tools());
    let mut expected = names.clone();
    expected.extend(ORDER_TOOL_NAMES.iter().map(|name| (*name).to_string()));
    assert_eq!(surface_names(&with), expected);
    assert_eq!(with.tool_catalog().len(), expected.len());
    for tool in with.tools().iter() {
        let provenance = tool.provenance.as_ref().expect("provenance");
        assert_eq!(
            provenance.kind,
            meerkat_core::types::ToolSourceKind::WorkGraph
        );
    }
    let created = answer(
        &with,
        "workgraph_create",
        json!({ "title": "an item", "answer": "full" }),
    )
    .await;
    assert_eq!(created["item"]["title"], "an item");
    assert_eq!(
        surface_names(&with.with_order_tools()),
        expected,
        "asked twice, listed once"
    );
}

#[tokio::test]
async fn an_attention_scope_offers_and_serves_no_order_tool() {
    let rig = Rig::new();
    let service = rig.service_of(principal_actor("alice"));
    let session_id =
        meerkat_core::SessionId::parse("019e63c2-0000-7000-8000-0000000000c1").expect("session id");
    let goal = service
        .create_goal(GoalCreateRequest {
            failed_child_join_policy: Default::default(),
            cancelled_child_join_policy: Default::default(),
            priority: Default::default(),
            labels: Default::default(),
            due_at: None,
            not_before: None,
            snoozed_until: None,
            external_refs: Vec::new(),
            evidence_refs: Vec::new(),
            status: None,
            realm_id: None,
            namespace: None,
            title: "Coordinate".to_string(),
            description: None,
            completion_policy: WorkCompletionPolicy::SelfAttest,
            target: GoalAttentionTarget::Session { session_id },
            mode: WorkAttentionMode::Coordinate,
            delegated_authority: AttentionDelegatedAuthority::AddEvidence,
            projection_policy: AttentionProjectionPolicy::default(),
        })
        .await
        .expect("create goal");
    let projection = service
        .attention_projection(crate::AttentionProjectionRequest {
            binding_id: goal.attention.binding_id,
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("projection")
        .projection;

    // A surface built with the projection has none, asked or not.
    let scoped =
        WorkGraphToolSurface::with_attention_projection(service.clone(), projection.clone())
            .with_order_tools();
    assert!(!scoped.offers_order_tools());
    for name in ORDER_TOOL_NAMES {
        assert!(!surface_names(&scoped).iter().any(|listed| listed == name));
        assert!(matches!(
            error(&scoped, name, json!({})).await,
            ToolError::NotFound { .. }
        ));
    }

    // A turn that carries the projection names none in what it allows, and
    // a surface with the order tools refuses each under it.
    let overlay =
        WorkGraphToolSurface::turn_overlay_for_attention_projection(&projection).expect("overlay");
    let allowed = overlay.allowed_tools.clone().expect("an allow list");
    for name in ORDER_TOOL_NAMES {
        assert!(!allowed.iter().any(|tool| tool.as_str() == *name), "{name}");
    }
    let context = ToolDispatchContext::default().with_turn_metadata(overlay.dispatch_context);
    let broad = WorkGraphToolSurface::new(service).with_order_tools();
    let raw = serde_json::value::RawValue::from_string(json!({}).to_string()).expect("raw");
    for name in ORDER_TOOL_NAMES {
        let refused = broad
            .dispatch_with_context(
                ToolCallView {
                    id: "call",
                    name,
                    args: &raw,
                },
                &context,
            )
            .await
            .expect_err("an order tool under an attention scope");
        assert!(
            matches!(refused, ToolError::AccessDenied { .. }),
            "{name}: {refused:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// The schemas: what a model is told, and that no argument names the actor
// ---------------------------------------------------------------------------

/// Each tool's arguments, as its typed input holds them with every field
/// set. The literals name every field, so a field added to an input does
/// not build until it is placed here, and then must be in the schema too.
fn every_field_of_every_input() -> Vec<(&'static str, BTreeSet<String>)> {
    let key = WorkAdmissionKey::new("k").expect("key");
    let order_id = WorkOrderId::new("order_1").expect("order id");
    let item_id = WorkItemId::new("item_1").expect("item id");
    let designation = WorkOrderDesignation::local(principal_key("bob"));
    let reason = WorkOrderReason::new(WorkOrderReasonCode::Unspecified).with_note("why");
    let realm = Some(REALM.to_string());
    let namespace = Some(WorkNamespace::default());
    vec![
        (
            "workgraph_order_offer",
            field_names(&WorkOrderOfferArgs {
                realm_id: realm.clone(),
                namespace: namespace.clone(),
                kind: WorkOrderKind::Assign,
                acceptor: designation.clone(),
                subject: WorkOrderSubject::Proposed(ProposedWorkItem::new("a title")),
                parent: Some(WorkOrderParent::new(item_id.clone())),
                terms: WorkOrderTerms::default().with_note("a note"),
                supersedes: Some(order_id.clone()),
                input_key: key.clone(),
                answer: WorkOrderWriteAnswer::Full,
            }),
        ),
        (
            "workgraph_order_accept",
            field_names(&WorkOrderAcceptArgs {
                realm_id: realm.clone(),
                namespace: namespace.clone(),
                order_id: order_id.clone(),
                expected_version: 1,
                input_key: key.clone(),
                answer: WorkOrderWriteAnswer::Full,
            }),
        ),
        (
            "workgraph_order_decline",
            field_names(&WorkOrderDeclineArgs {
                realm_id: realm.clone(),
                namespace: namespace.clone(),
                order_id: order_id.clone(),
                expected_version: 1,
                reason: reason.clone(),
                input_key: key.clone(),
                answer: WorkOrderWriteAnswer::Full,
            }),
        ),
        (
            "workgraph_order_withdraw",
            field_names(&WorkOrderWithdrawArgs {
                realm_id: realm.clone(),
                namespace: namespace.clone(),
                order_id: order_id.clone(),
                expected_version: 1,
                reason: Some(reason.clone()),
                input_key: key.clone(),
                answer: WorkOrderWriteAnswer::Full,
            }),
        ),
        (
            "workgraph_order_sever",
            field_names(&WorkOrderSeverArgs {
                realm_id: realm.clone(),
                namespace: namespace.clone(),
                order_id: order_id.clone(),
                expected_version: 1,
                reason: Some(reason.clone()),
                input_key: key.clone(),
                answer: WorkOrderWriteAnswer::Full,
            }),
        ),
        (
            "workgraph_order_close",
            field_names(&WorkOrderCloseArgs {
                file_result: Some(
                    serde_json::from_value(json!({
                        "file":{"realm":"demo","artifact_id":"report","revision":1},
                        "evidence_id":"ev", "operation_id":"61bb1c49-a849-4b16-a7e8-e654fdb41d13"
                    }))
                    .expect("file result"),
                ),
                realm_id: realm.clone(),
                namespace: namespace.clone(),
                order_id: order_id.clone(),
                expected_version: 1,
                outcome: WorkOrderCloseOutcome::Failed,
                evidence_ids: vec!["e1".to_string()],
                reason: Some(reason),
                result: Some("the answer".to_string()),
                input_key: key,
                answer: WorkOrderWriteAnswer::Full,
            }),
        ),
        (
            "workgraph_order_get",
            field_names(&WorkOrderGetArgs {
                realm_id: realm.clone(),
                namespace: namespace.clone(),
                order_id,
            }),
        ),
        (
            "workgraph_order_list",
            // The list's arguments are the order service's filter and, beside
            // it, the tool's own `answer`, which the filter has no member
            // for: the handler reads it before it parses the filter.
            {
                let mut fields = field_names(&WorkOrderFilter {
                    realm_id: realm.clone(),
                    namespace: namespace.clone(),
                    mine: Some(WorkOrderRole::Holder),
                    acceptor: Some(designation.clone()),
                    offerer: Some(designation),
                    item_id: Some(item_id.clone()),
                    parent_item_id: Some(item_id),
                    exchange: Some(WorkExchangeId::new("exchange-1").expect("exchange")),
                    counterpart_order: Some(WorkCounterpartOrderRef::new("theirs").expect("ref")),
                    states: BTreeSet::from([WorkOrderState::Offered]),
                    limit: Some(1),
                    cursor: Some("cursor".to_string()),
                });
                assert!(
                    !fields.contains("answer"),
                    "the domain filter has no member for the tool's answer form"
                );
                fields.insert("answer".to_string());
                fields
            },
        ),
        (
            "workgraph_order_pending",
            field_names(&WorkOrderPendingArgs {
                realm_id: realm,
                namespace,
                limit: Some(1),
                cursor: Some("cursor".to_string()),
                answer: WorkOrderListAnswer::Full,
            }),
        ),
    ]
}

/// The acting party is never a tool argument. Each tool's schema names
/// exactly the fields of its typed input and refuses every other; the
/// property names are pinned here, and none of them names who acts.
/// (`acceptor` and `offerer` on the list are selections among the caller's
/// own orders, and `acceptor` on an offer is the OTHER party.)
#[test]
fn no_order_tool_has_an_argument_for_the_acting_party() {
    let pinned: BTreeMap<&str, &[&str]> = BTreeMap::from([
        (
            "workgraph_order_offer",
            &[
                "acceptor",
                "answer",
                "input_key",
                "kind",
                "namespace",
                "parent",
                "realm_id",
                "subject",
                "supersedes",
                "terms",
            ][..],
        ),
        (
            "workgraph_order_accept",
            &[
                "answer",
                "expected_version",
                "input_key",
                "namespace",
                "order_id",
                "realm_id",
            ][..],
        ),
        (
            "workgraph_order_decline",
            &[
                "answer",
                "expected_version",
                "input_key",
                "namespace",
                "order_id",
                "realm_id",
                "reason",
            ][..],
        ),
        (
            "workgraph_order_withdraw",
            &[
                "answer",
                "expected_version",
                "input_key",
                "namespace",
                "order_id",
                "realm_id",
                "reason",
            ][..],
        ),
        (
            "workgraph_order_sever",
            &[
                "answer",
                "expected_version",
                "input_key",
                "namespace",
                "order_id",
                "realm_id",
                "reason",
            ][..],
        ),
        (
            "workgraph_order_close",
            &[
                "answer",
                "evidence_ids",
                "expected_version",
                "file_result",
                "input_key",
                "namespace",
                "order_id",
                "outcome",
                "realm_id",
                "reason",
                "result",
            ][..],
        ),
        (
            "workgraph_order_get",
            &["namespace", "order_id", "realm_id"][..],
        ),
        (
            "workgraph_order_list",
            &[
                "acceptor",
                "answer",
                "counterpart_order",
                "cursor",
                "exchange",
                "item_id",
                "limit",
                "mine",
                "namespace",
                "offerer",
                "parent_item_id",
                "realm_id",
                "states",
            ][..],
        ),
        (
            "workgraph_order_pending",
            &["answer", "cursor", "limit", "namespace", "realm_id"][..],
        ),
    ]);
    let tools = work_order_tools_list();
    let typed: BTreeMap<&str, BTreeSet<String>> =
        every_field_of_every_input().into_iter().collect();
    assert_eq!(typed.len(), ORDER_TOOL_NAMES.len());
    for name in ORDER_TOOL_NAMES {
        let tool = listed(&tools, name);
        let properties = property_names(tool);
        let expected: BTreeSet<String> = pinned[name].iter().map(|n| (*n).to_string()).collect();
        assert_eq!(properties, expected, "{name}: the pinned arguments");
        assert_eq!(properties, typed[name], "{name}: schema and typed input");
        assert_eq!(
            tool["inputSchema"]["additionalProperties"], false,
            "{name} refuses an argument it does not name"
        );
        for required in tool["inputSchema"]["required"]
            .as_array()
            .expect("required")
        {
            assert!(
                properties.contains(required.as_str().expect("a name")),
                "{name} requires {required}"
            );
        }
    }
    // The other side's order and the order protocol are host matters: an
    // offer has no argument for either.
    let offer = property_names(listed(&tools, "workgraph_order_offer"));
    assert!(!offer.contains("counterpart_order"));
    assert!(!offer.contains("protocol"));
    assert!(!offer.contains("offerer"));
}

/// Agents can copy a roster identity for an offer. A list still filters by
/// the party on a stored order, without a new shorthand or a roster read.
#[test]
fn only_offers_advertise_the_same_mob_member_form() {
    let tools = work_order_tools_list();
    let offer = listed(&tools, "workgraph_order_offer");
    let acceptor = &offer["inputSchema"]["properties"]["acceptor"];
    assert_eq!(
        acceptor["properties"]["kind"]["enum"],
        json!(["member_id", "identity", "local", "counterpart"])
    );
    assert_eq!(acceptor["properties"]["member_id"]["type"], "string");
    assert_eq!(acceptor["properties"]["identity"]["type"], "string");
    assert!(
        acceptor["properties"]["member_id"]["description"]
            .as_str()
            .expect("instructions")
            .contains("agent_identity")
    );
    let list = listed(&tools, "workgraph_order_list");
    for property in ["acceptor", "offerer"] {
        let filter = &list["inputSchema"]["properties"][property];
        assert_eq!(
            filter["properties"]["kind"]["enum"],
            json!(["local", "counterpart"])
        );
        assert!(filter["properties"].get("member_id").is_none());
        assert!(filter["properties"].get("identity").is_none());
    }
}

/// The provider rules the item tools' schemas keep, kept by these: an
/// object root with no combinator, no array without items, no object
/// without properties; and no choice of shapes anywhere, so no provider
/// client has to lower one.
#[test]
fn order_tool_schemas_are_provider_safe() {
    fn walk(path: &str, schema: &Value) {
        match schema {
            Value::Object(map) => {
                for combinator in ["not", "oneOf", "anyOf", "allOf", "if", "const"] {
                    assert!(
                        !map.contains_key(combinator),
                        "{path} carries `{combinator}`"
                    );
                }
                let kind = map.get("type").and_then(Value::as_str);
                assert!(
                    kind != Some("array") || map.contains_key("items"),
                    "{path} is an array without items"
                );
                assert!(
                    kind != Some("object") || map.contains_key("properties"),
                    "{path} is an object without properties"
                );
                for (key, value) in map {
                    walk(&format!("{path}.{key}"), value);
                }
            }
            Value::Array(items) => {
                for (index, value) in items.iter().enumerate() {
                    walk(&format!("{path}[{index}]"), value);
                }
            }
            _ => {}
        }
    }
    for tool in work_order_tools_list() {
        let name = tool["name"].as_str().expect("name");
        assert_eq!(tool["inputSchema"]["type"], "object", "{name}");
        assert!(
            !tool["description"]
                .as_str()
                .expect("description")
                .is_empty(),
            "{name} says what it does"
        );
        walk(name, &tool["inputSchema"]);
    }
}

/// The pending read says when it is made. Nothing arrives in its answer
/// unless a party offers the reader work, so its description names the two
/// occasions of the read and says that it is not made between tool calls.
#[test]
fn the_pending_read_says_when_it_is_made() {
    let description = WorkOrderToolContract::Pending.description();
    assert!(
        description.contains(
            "call this once when your turn begins and when a party tells you of an order, not \
             between tool calls"
        ),
        "{description}"
    );
}

// ---------------------------------------------------------------------------
// The acting party
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_agent_cannot_name_itself_or_act_as_another() {
    let rig = Rig::new();
    let alice = rig.principal("alice");
    let bob = rig.principal("bob");
    let item = rig
        .item_held_by(&principal_key("alice"), "alice's item")
        .await;

    // Bob holds nothing. Whatever name it adds to an offer of Alice's item,
    // the call is refused for the argument, before the service is asked,
    // and nothing is written.
    for (field, value) in [
        ("actor", json!(principal_key("alice"))),
        ("offerer", local(&principal_key("alice"))),
        ("as", json!("alice")),
        ("counterpart_order", json!("theirs")),
        ("protocol", json!(1)),
    ] {
        let mut args = transfer_args(&principal_key("carol"), &item, "bob-k1");
        args[field] = value;
        let refused = error(&bob, "workgraph_order_offer", args).await;
        let text = failure_text(&refused);
        assert!(text.contains("(code invalid_arguments)"), "{field}: {text}");
        assert!(text.contains(field), "{field}: {text}");
    }
    assert_eq!(rig.stored_orders().await, 0);

    // Without such a field Bob offers as Bob, and Bob does not hold the
    // item: the offerer's own refusal.
    let refused = error(
        &bob,
        "workgraph_order_offer",
        transfer_args(&principal_key("carol"), &item, "bob-k1"),
    )
    .await;
    assert_eq!(refusal_code(&refused), "old_owner_mismatch");
    assert_eq!(rig.stored_orders().await, 0);

    // Alice's own offer records Alice, the bound actor, as its offerer.
    let offered = answer(
        &alice,
        "workgraph_order_offer",
        transfer_args(&principal_key("bob"), &item, "alice-k1"),
    )
    .await;
    let (order_id, version) = committed(&offered);
    let read = answer(
        &alice,
        "workgraph_order_get",
        json!({ "order_id": order_id }),
    )
    .await;
    assert_eq!(
        read["order"]["offerer"]["key"],
        json!(principal_key("alice"))
    );
    assert_eq!(
        read["order"]["decisions"][0]["actor"]["party"]["key"],
        json!(principal_key("alice"))
    );

    // The same holds for every input on the order: an accept that names
    // another actor is refused for the argument, and Alice, who is no
    // acceptor, cannot accept her own offer by any argument.
    let mut args = json!({
        "order_id": order_id, "expected_version": version, "input_key": "alice-k2"
    });
    args["actor"] = json!(principal_key("bob"));
    let refused = error(&alice, "workgraph_order_accept", args).await;
    assert!(failure_text(&refused).contains("(code invalid_arguments)"));
    let refused = error(
        &alice,
        "workgraph_order_accept",
        json!({ "order_id": order_id, "expected_version": version, "input_key": "alice-k2" }),
    )
    .await;
    assert_eq!(refusal_code(&refused), "not_intended_acceptor");
}

#[tokio::test]
async fn without_a_bound_actor_every_order_tool_answers_the_service_s_refusal() {
    let rig = Rig::new();
    let item = rig.item_held_by(&principal_key("alice"), "an item").await;
    let unbound = WorkGraphToolSurface::new(rig.unbound()).with_order_tools();
    let calls = [
        (
            "workgraph_order_offer",
            transfer_args(&principal_key("bob"), &item, "k1"),
        ),
        (
            "workgraph_order_accept",
            json!({ "order_id": "order_1", "expected_version": 1, "input_key": "k2" }),
        ),
        (
            "workgraph_order_decline",
            json!({ "order_id": "order_1", "expected_version": 1, "reason": {}, "input_key": "k3" }),
        ),
        (
            "workgraph_order_withdraw",
            json!({ "order_id": "order_1", "expected_version": 1, "input_key": "k4" }),
        ),
        (
            "workgraph_order_close",
            json!({
                "order_id": "order_1", "expected_version": 1, "outcome": "failed",
                "input_key": "k5"
            }),
        ),
        (
            "workgraph_order_sever",
            json!({ "order_id": "order_1", "expected_version": 1, "input_key": "k6" }),
        ),
        ("workgraph_order_get", json!({ "order_id": "order_1" })),
        ("workgraph_order_list", json!({})),
        ("workgraph_order_pending", json!({})),
    ];
    assert_eq!(calls.len(), ORDER_TOOL_NAMES.len());
    let expected = WorkOrderToolError::Refused(WorkOrderRefusal::ActorRequired).into_tool_error();
    for (name, args) in calls {
        // The typed refusal, as the service gives it.
        let typed = handle_work_order_tools_call(&rig.unbound(), name, &args)
            .await
            .expect_err("an unbound service refuses");
        assert_eq!(
            typed,
            WorkOrderToolError::Refused(WorkOrderRefusal::ActorRequired),
            "{name}"
        );
        // And the same through the surface, typed beside its text.
        let refused = error(&unbound, name, args).await;
        assert_eq!(refusal_code(&refused), "actor_required", "{name}");
        assert_eq!(
            refused.to_transcript_content(),
            expected.to_transcript_content(),
            "{name}"
        );
    }
    assert_eq!(rig.stored_orders().await, 0);
}

// ---------------------------------------------------------------------------
// The lifecycle through the tools
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_offer_is_pending_for_its_acceptor_and_its_acceptance_moves_the_claim() {
    let rig = Rig::new();
    let (alice, bob, carol) = (
        rig.principal("alice"),
        rig.principal("bob"),
        rig.principal("carol"),
    );
    let item = rig.item_held_by(&principal_key("alice"), "the work").await;

    let mut args = transfer_args(&principal_key("bob"), &item, "alice-offer");
    args["terms"] = json!({ "holder_lease_seconds": 600, "note": "please take this" });
    let offered = answer(&alice, "workgraph_order_offer", args).await;
    let (order_id, version) = committed(&offered);
    assert_eq!(version, 1);
    assert_eq!(offered["receipt"]["state"], "offered");

    // Pending for the acceptor, and for nobody else: one short row that
    // names the order, its version and the offerer, and says nothing of
    // how it stands while that is as its state says.
    let pending = answer(&bob, "workgraph_order_pending", json!({})).await;
    assert_eq!(order_ids(&pending), vec![order_id.clone()]);
    assert_eq!(pending["truncated"], false);
    assert!(pending.get("next_cursor").is_none());
    assert_eq!(
        pending["rows"][0],
        json!({
            "id": order_id, "version": version, "state": "offered", "kind": "transfer",
            "counterpart": { "kind": "local", "key": principal_key("alice") },
        })
    );
    // The whole offer, for the caller that asks for it.
    let whole = answer(&bob, "workgraph_order_pending", full(json!({}))).await;
    let order = &whole["orders"][0];
    assert_eq!(order["id"], json!(order_id));
    assert_eq!(order["state"], "offered");
    assert_eq!(order["standing"], "current");
    assert_eq!(order["terms"]["note"], "please take this");
    assert_eq!(order["offerer"]["key"], json!(principal_key("alice")));
    for other in [&alice, &carol] {
        let none = answer(other, "workgraph_order_pending", json!({})).await;
        assert_eq!(order_ids(&none), Vec::<String>::new());
    }
    // The claim has not moved yet.
    let before = rig.item(item.id.as_str()).await;
    assert_eq!(
        before.claim.as_ref().expect("claim").owner.key,
        principal_key("alice")
    );

    let accepted = answer(
        &bob,
        "workgraph_order_accept",
        json!({ "order_id": order_id, "expected_version": version, "input_key": "bob-accept" }),
    )
    .await;
    assert_eq!(accepted["outcome"], "committed");
    assert_eq!(accepted["receipt"]["state"], "accepted");
    assert_eq!(accepted["receipt"]["item"]["item_id"], json!(item.id));

    // The item's claim moved to the acceptor in that commit, under the
    // offered lease; the acceptor reads it with its own item tools.
    let after = answer(&bob, "workgraph_get", json!({ "id": item.id })).await;
    assert_eq!(
        after["item"]["claim"]["owner"]["key"],
        json!(principal_key("bob"))
    );
    assert!(after["item"]["claim"]["lease_expires_at"].is_string());
    assert_eq!(after["item"]["status"], "in_progress");

    // Nothing is pending any more; the holder lists what it holds, the
    // offerer what it offered.
    let none = answer(&bob, "workgraph_order_pending", json!({})).await;
    assert_eq!(order_ids(&none), Vec::<String>::new());
    let held = answer(&bob, "workgraph_order_list", json!({ "mine": "holder" })).await;
    assert_eq!(order_ids(&held), vec![order_id.clone()]);
    let offered_by_alice =
        answer(&alice, "workgraph_order_list", json!({ "mine": "offerer" })).await;
    assert_eq!(order_ids(&offered_by_alice), vec![order_id]);
    assert_eq!(offered_by_alice["rows"][0]["state"], "accepted");
    assert_eq!(
        offered_by_alice["rows"][0]["counterpart"]["key"],
        json!(principal_key("bob")),
        "the offerer's row names the acceptor"
    );
    assert_eq!(
        held["rows"][0]["counterpart"]["key"],
        json!(principal_key("alice")),
        "the holder's row names the offerer"
    );
}

#[tokio::test]
async fn a_decline_and_a_withdrawal_end_an_offer_and_leave_the_item_with_its_offerer() {
    let rig = Rig::new();
    let (alice, bob) = (rig.principal("alice"), rig.principal("bob"));
    let item = rig.item_held_by(&principal_key("alice"), "the work").await;

    // Declined by its acceptor, with the stated reason.
    let offered = answer(
        &alice,
        "workgraph_order_offer",
        transfer_args(&principal_key("bob"), &item, "offer-1"),
    )
    .await;
    let (first, version) = committed(&offered);
    let declined = answer(
        &bob,
        "workgraph_order_decline",
        json!({
            "order_id": first, "expected_version": version,
            "reason": { "note": "no capacity" }, "input_key": "decline-1"
        }),
    )
    .await;
    assert_eq!(declined["receipt"]["state"], "declined");
    let read = answer(&alice, "workgraph_order_get", json!({ "order_id": first })).await;
    assert_eq!(read["order"]["state"], "declined");
    assert_eq!(
        read["order"]["decisions"][1]["reason"]["note"],
        "no capacity"
    );

    // Offered again, and withdrawn by its offerer before a decision. The
    // acceptor cannot withdraw it.
    let offered = answer(
        &alice,
        "workgraph_order_offer",
        transfer_args(&principal_key("bob"), &item, "offer-2"),
    )
    .await;
    let (second, version) = committed(&offered);
    let withdrawal = json!({ "order_id": second, "expected_version": version, "input_key": "w-1" });
    let refused = error(&bob, "workgraph_order_withdraw", withdrawal.clone()).await;
    assert_eq!(refusal_code(&refused), "not_offerer");
    let withdrawn = answer(&alice, "workgraph_order_withdraw", withdrawal).await;
    assert_eq!(withdrawn["receipt"]["state"], "withdrawn");
    let none = answer(&bob, "workgraph_order_pending", json!({})).await;
    assert_eq!(order_ids(&none), Vec::<String>::new());

    // A decided order takes no acceptance, and the item never moved.
    let refused = error(
        &bob,
        "workgraph_order_accept",
        json!({ "order_id": second, "expected_version": version + 1, "input_key": "late" }),
    )
    .await;
    assert_eq!(refusal_code(&refused), "order_state_mismatch");
    let unmoved = rig.item(item.id.as_str()).await;
    assert_eq!(unmoved.revision, item.revision);
    assert_eq!(
        unmoved.claim.expect("claim").owner.key,
        principal_key("alice")
    );
}

#[tokio::test]
async fn a_holder_closes_with_evidence_and_the_item_ends() {
    let rig = Rig::new();
    let (alice, bob) = (rig.principal("alice"), rig.principal("bob"));

    // An assign: the item exists only once the offer is accepted.
    let offered = answer(
        &alice,
        "workgraph_order_offer",
        json!({
            "kind": "assign",
            "acceptor": local(&principal_key("bob")),
            "subject": { "proposed": { "title": "write the report", "description": "by Friday" } },
            "input_key": "assign-1",
        }),
    )
    .await;
    let (order_id, version) = committed(&offered);
    assert!(offered["receipt"].get("item").is_none(), "no item yet");
    let accepted = answer(
        &bob,
        "workgraph_order_accept",
        json!({ "order_id": order_id, "expected_version": version, "input_key": "accept-1" }),
    )
    .await;
    let item_id = accepted["receipt"]["item"]["item_id"]
        .as_str()
        .expect("the created item")
        .to_string();
    let version = accepted["receipt"]["order_version"]
        .as_u64()
        .expect("version");
    let created = answer(&bob, "workgraph_get", json!({ "id": item_id })).await;
    assert_eq!(created["item"]["title"], "write the report");
    assert_eq!(
        created["item"]["claim"]["owner"]["key"],
        json!(principal_key("bob"))
    );

    // A completed closure needs evidence, and evidence the item holds.
    let close = |evidence: Value, key: &str| {
        json!({
            "order_id": order_id, "expected_version": version, "outcome": "completed",
            "evidence_ids": evidence, "input_key": key,
        })
    };
    let refused = error(&bob, "workgraph_order_close", close(json!([]), "close-1")).await;
    assert_eq!(refusal_code(&refused), "evidence_required");
    let refused = error(
        &bob,
        "workgraph_order_close",
        close(json!(["e9"]), "close-1"),
    )
    .await;
    assert_eq!(refusal_code(&refused), "evidence_unknown");
    // Only the holder closes.
    let evidenced = answer(
        &bob,
        "workgraph_add_evidence",
        json!({
            "id": item_id,
            "expected_revision": created["item"]["revision"],
            "evidence": { "kind": "finding", "id": "e1", "summary": "the report" },
            "answer": "full"
        }),
    )
    .await;
    assert_eq!(evidenced["item"]["evidence_refs"][0]["id"], "e1");
    let refused = error(
        &alice,
        "workgraph_order_close",
        close(json!(["e1"]), "close-a"),
    )
    .await;
    assert_eq!(refusal_code(&refused), "not_intended_acceptor");

    // The holder says what the work came to, for the other party.
    let mut with_result = close(json!(["e1"]), "close-1");
    with_result["result"] = json!("the report is written: three findings, one of them open");
    let closed = answer(&bob, "workgraph_order_close", with_result).await;
    assert_eq!(closed["outcome"], "committed");
    assert_eq!(closed["receipt"]["state"], "closed");
    let item = answer(&bob, "workgraph_get", json!({ "id": item_id })).await;
    assert_eq!(item["item"]["status"], "completed");

    // Both parties read the closure, its evidence and the result.
    for party in [&alice, &bob] {
        let read = answer(
            party,
            "workgraph_order_get",
            json!({ "order_id": order_id }),
        )
        .await;
        assert_eq!(read["order"]["state"], "closed");
        assert_eq!(read["order"]["closure"]["outcome"], "completed");
        assert_eq!(
            read["order"]["closure"]["evidence"],
            json!([{ "kind": "item", "evidence_id": "e1" }])
        );
        assert_eq!(
            read["order"]["closure"]["result"],
            json!("the report is written: three findings, one of them open")
        );
    }
}

#[tokio::test]
async fn a_mob_member_offers_to_a_seated_member_through_the_tools() {
    let (ada, ben) = (member_key("ada"), member_key("ben"));
    let rig = Rig::with_answers(
        HostAnswers::default()
            .seated(&ada, seat(1))
            .seated(&ben, seat(1))
            .apply(&ben, WorkOfferApplyFact::NotDeclared),
    );
    let ada_tools = rig.tools_of(member_actor("ada", 1));
    let ben_tools = rig.tools_of(member_actor("ben", 1));
    let item = rig.item_held_by(&ada, "the work").await;

    let offered = answer(
        &ada_tools,
        "workgraph_order_offer",
        transfer_args(&ben, &item, "ada-offer"),
    )
    .await;
    let (order_id, version) = committed(&offered);

    // The offer is pinned to the seat the host answered. A member of the
    // same name in a later seat is another party: nothing is pending for
    // it, and the order answers it as one that does not exist.
    let later_ben = rig.tools_of(member_actor("ben", 2));
    let none = answer(&later_ben, "workgraph_order_pending", json!({})).await;
    assert_eq!(order_ids(&none), Vec::<String>::new());
    let refused = error(
        &later_ben,
        "workgraph_order_get",
        json!({ "order_id": order_id }),
    )
    .await;
    assert_eq!(refusal_code(&refused), "order_not_found");

    let pending = answer(&ben_tools, "workgraph_order_pending", json!({})).await;
    assert_eq!(order_ids(&pending), vec![order_id.clone()]);
    let accepted = answer(
        &ben_tools,
        "workgraph_order_accept",
        json!({ "order_id": order_id, "expected_version": version, "input_key": "ben-accept" }),
    )
    .await;
    assert_eq!(accepted["receipt"]["state"], "accepted");
    let moved = rig.item(item.id.as_str()).await;
    assert_eq!(moved.claim.expect("claim").owner.key, ben);
}

/// The offerer ends an accepted order whose holder is gone, and only then:
/// the service reads the item and asks the host, and the tool hands on
/// whatever it answers. A live holder is never ended.
#[tokio::test]
async fn the_offerer_severs_an_order_whose_holder_s_seat_ended_and_only_then() {
    let (ada, ben) = (member_key("ada"), member_key("ben"));
    let rig = Rig::with_answers(
        HostAnswers::default()
            .seated(&ada, seat(1))
            .seated(&ben, seat(1))
            .apply(&ben, WorkOfferApplyFact::NotDeclared),
    );
    let ada_tools = rig.tools_of(member_actor("ada", 1));
    let ben_tools = rig.tools_of(member_actor("ben", 1));
    let carol = rig.principal("carol");
    let item = rig.item_held_by(&ada, "the work").await;
    let offered = answer(
        &ada_tools,
        "workgraph_order_offer",
        transfer_args(&ben, &item, "ada-offer"),
    )
    .await;
    let (order_id, version) = committed(&offered);

    // An order that is only offered takes no sever: the offerer withdraws.
    let sever = |version: u64, key: &str| json!({ "order_id": order_id, "expected_version": version, "input_key": key });
    let refused = error(&ada_tools, "workgraph_order_sever", sever(version, "s0")).await;
    assert_eq!(refusal_code(&refused), "order_state_mismatch");

    let accepted = answer(
        &ben_tools,
        "workgraph_order_accept",
        json!({ "order_id": order_id, "expected_version": version, "input_key": "ben-accept" }),
    )
    .await;
    let version = accepted["receipt"]["order_version"]
        .as_u64()
        .expect("version");
    let held = rig.item(item.id.as_str()).await;
    assert_eq!(held.claim.as_ref().expect("claim").owner.key, ben);

    // Only the offerer. A caller that is no party is answered as for an
    // order that does not exist; the holder is a party and not the offerer.
    let refused = error(&carol, "workgraph_order_sever", sever(version, "c1")).await;
    assert_eq!(refusal_code(&refused), "order_not_found");
    let refused = error(&ben_tools, "workgraph_order_sever", sever(version, "b1")).await;
    assert_eq!(refusal_code(&refused), "not_offerer");
    // No argument makes a caller an operator or names who asks.
    for field in ["operator", "actor", "as_operator"] {
        let mut args = sever(version, "c2");
        args[field] = json!(true);
        let refused = error(&carol, "workgraph_order_sever", args).await;
        assert!(
            failure_text(&refused).contains("(code invalid_arguments)"),
            "{field}"
        );
    }

    // The holder's seat stands: refused, naming the holder, nothing written.
    let refused = error(&ada_tools, "workgraph_order_sever", sever(version, "s1")).await;
    assert_eq!(refusal_code(&refused), "order_state_mismatch");
    let ToolError::ExecutionFailedWithData { data, .. } = &refused else {
        panic!("a typed refusal");
    };
    assert_eq!(data["refusal"]["state"], "accepted");
    assert_eq!(data["refusal"]["holder"]["key"], json!(ben));

    // The host cannot tell (the member is seated nowhere and no end of its
    // seat is known): the one answer, nothing written.
    let was = rig.answers.lose_sight_of(&ben).expect("ben was seated");
    let refused = error(&ada_tools, "workgraph_order_sever", sever(version, "s1")).await;
    assert_eq!(
        refused.to_transcript_content(),
        WorkOrderToolError::Refused(WorkOrderRefusal::AuthorityNotLive)
            .into_tool_error()
            .to_transcript_content()
    );
    let read = answer(
        &ada_tools,
        "workgraph_order_get",
        json!({ "order_id": order_id }),
    )
    .await;
    assert_eq!(read["order"]["state"], "accepted");
    assert_eq!(read["order"]["version"], json!(version));
    let unmoved = rig.item(item.id.as_str()).await;
    assert_eq!(unmoved.revision, held.revision);
    assert_eq!(unmoved.claim.as_ref().expect("claim").owner.key, ben);

    // The host knows the seat ended: the order is severed, and the item's
    // claim is released in the same commit, so the work is free again.
    rig.answers.end_seat(&ben, was);
    // Not at a version the offerer read before the acceptance, though: a
    // stale version is refused, naming the version the order stands at,
    // and nothing is written.
    let refused = error(
        &ada_tools,
        "workgraph_order_sever",
        sever(version - 1, "s-stale"),
    )
    .await;
    assert_eq!(refusal_code(&refused), "stale_order_version");
    let ToolError::ExecutionFailedWithData { data, .. } = &refused else {
        panic!("a typed refusal");
    };
    assert_eq!(data["refusal"]["expected"], json!(version - 1));
    assert_eq!(data["refusal"]["current"], json!(version));
    let still_held = rig.item(item.id.as_str()).await;
    assert_eq!(still_held.revision, held.revision);
    assert_eq!(still_held.claim.as_ref().expect("claim").owner.key, ben);
    let severed = answer(
        &ada_tools,
        "workgraph_order_sever",
        json!({
            "order_id": order_id, "expected_version": version,
            "reason": { "note": "the holder is gone" }, "input_key": "s1"
        }),
    )
    .await;
    assert_eq!(severed["outcome"], "committed");
    assert_eq!(severed["receipt"]["input"], "sever");
    assert_eq!(severed["receipt"]["state"], "severed");
    assert_eq!(severed["receipt"]["item"]["item_id"], json!(item.id));
    let freed = rig.item(item.id.as_str()).await;
    assert!(freed.claim.is_none(), "the gone holder's claim is released");
    let read = answer(
        &ada_tools,
        "workgraph_order_get",
        json!({ "order_id": order_id }),
    )
    .await;
    assert_eq!(read["order"]["state"], "severed");
    assert_eq!(read["order"]["standing"], "current");
    let decisions = read["order"]["decisions"].as_array().expect("decisions");
    let last = decisions.last().expect("the sever");
    assert_eq!(last["input"], "sever");
    assert_eq!(last["actor"]["party"]["key"], json!(ada));
    assert_eq!(last["reason"]["note"], "the holder is gone");
    assert_eq!(last["sever_cause"], "party_seat_ended");
}

/// Where the holder holds the item no longer, the offerer's sever records
/// the lapse. Until then a read says so in `standing`, and against a holder
/// that still has the claim and is no mob member the sever is refused.
#[tokio::test]
async fn a_sever_records_the_lapse_of_a_holder_that_holds_no_longer() {
    let rig = Rig::new();
    let (alice, bob) = (rig.principal("alice"), rig.principal("bob"));
    let item = rig.item_held_by(&principal_key("alice"), "the work").await;
    let offered = answer(
        &alice,
        "workgraph_order_offer",
        transfer_args(&principal_key("bob"), &item, "offer"),
    )
    .await;
    let (order_id, version) = committed(&offered);
    let accepted = answer(
        &bob,
        "workgraph_order_accept",
        json!({ "order_id": order_id, "expected_version": version, "input_key": "accept" }),
    )
    .await;
    let version = accepted["receipt"]["order_version"]
        .as_u64()
        .expect("version");
    let sever =
        |key: &str| json!({ "order_id": order_id, "expected_version": version, "input_key": key });

    // Bob holds the item and no host seats him: a live holder, not ended.
    let refused = error(&alice, "workgraph_order_sever", sever("s1")).await;
    assert_eq!(refusal_code(&refused), "order_state_mismatch");
    let read = answer(
        &alice,
        "workgraph_order_get",
        json!({ "order_id": order_id }),
    )
    .await;
    assert_eq!(read["order"]["standing"], "current");

    // Bob gives the item up with his item tools. The order is still stored
    // as accepted; each party's read says how it stands.
    let held = answer(&bob, "workgraph_get", json!({ "id": item.id })).await;
    answer(
        &bob,
        "workgraph_release",
        json!({ "id": item.id, "expected_revision": held["item"]["revision"] }),
    )
    .await;
    for party in [&alice, &bob] {
        let read = answer(
            party,
            "workgraph_order_get",
            json!({ "order_id": order_id }),
        )
        .await;
        assert_eq!(read["order"]["state"], "accepted");
        assert_eq!(read["order"]["standing"], "holder_lapsed_unobserved");
    }
    let listed = answer(&alice, "workgraph_order_list", json!({ "mine": "offerer" })).await;
    assert_eq!(
        listed["rows"][0]["standing"], "holder_lapsed_unobserved",
        "a list's row says a standing that is not current"
    );
    let whole = answer(
        &alice,
        "workgraph_order_list",
        full(json!({ "mine": "offerer" })),
    )
    .await;
    assert_eq!(
        whole["orders"][0]["standing"], "holder_lapsed_unobserved",
        "the whole order of a list reads the same standing"
    );

    // The offerer's sever records the lapse, under the offerer's key.
    let ended = answer(&alice, "workgraph_order_sever", sever("s1")).await;
    assert_eq!(ended["outcome"], "committed");
    assert_eq!(ended["receipt"]["input"], "lapse");
    assert_eq!(ended["receipt"]["state"], "lapsed");
    let again = answer(&alice, "workgraph_order_sever", sever("s1")).await;
    assert_eq!(again["outcome"], "replayed");
    assert_eq!(again["receipt"], ended["receipt"]);
    let read = answer(&bob, "workgraph_order_get", json!({ "order_id": order_id })).await;
    assert_eq!(read["order"]["state"], "lapsed");
    assert_eq!(read["order"]["standing"], "current");
}

// ---------------------------------------------------------------------------
// Reads: only the reader's own side
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_read_by_a_non_party_is_the_answer_for_an_order_that_does_not_exist() {
    let rig = Rig::new();
    let (alice, bob, carol) = (
        rig.principal("alice"),
        rig.principal("bob"),
        rig.principal("carol"),
    );
    let item = rig.item_held_by(&principal_key("alice"), "the work").await;
    let offered = answer(
        &alice,
        "workgraph_order_offer",
        transfer_args(&principal_key("bob"), &item, "alice-offer"),
    )
    .await;
    let (order_id, version) = committed(&offered);

    // Carol is no party. Her read of the order is, byte for byte, her read
    // of the same id in a graph that holds no order at all.
    let empty = Rig::new();
    let carol_elsewhere = empty.principal("carol");
    let get = json!({ "order_id": order_id });
    let refused = error(&carol, "workgraph_order_get", get.clone()).await;
    assert_eq!(refusal_code(&refused), "order_not_found");
    let nothing_there = error(&carol_elsewhere, "workgraph_order_get", get).await;
    assert_eq!(
        refused.to_transcript_content(),
        nothing_there.to_transcript_content()
    );

    // So is each input she tries on it, and nothing she lists holds it,
    // whatever her filter names.
    for (name, args) in [
        (
            "workgraph_order_accept",
            json!({ "order_id": order_id, "expected_version": version, "input_key": "c1" }),
        ),
        (
            "workgraph_order_decline",
            json!({
                "order_id": order_id, "expected_version": version, "reason": {},
                "input_key": "c2"
            }),
        ),
        (
            "workgraph_order_withdraw",
            json!({ "order_id": order_id, "expected_version": version, "input_key": "c3" }),
        ),
    ] {
        let refused = error(&carol, name, args.clone()).await;
        assert_eq!(refusal_code(&refused), "order_not_found", "{name}");
        let nothing_there = error(&carol_elsewhere, name, args).await;
        assert_eq!(
            refused.to_transcript_content(),
            nothing_there.to_transcript_content(),
            "{name}"
        );
    }
    for filter in [
        json!({}),
        json!({ "item_id": item.id }),
        json!({ "acceptor": local(&principal_key("bob")) }),
        json!({ "offerer": local(&principal_key("alice")), "states": ["offered"] }),
    ] {
        let listed = answer(&carol, "workgraph_order_list", filter.clone()).await;
        assert_eq!(order_ids(&listed), Vec::<String>::new(), "{filter}");
    }

    // Each party reads it, and only its own side of the keys: the offer's
    // key and digest are on Alice's read and not on Bob's.
    let alice_read = answer(
        &alice,
        "workgraph_order_get",
        json!({ "order_id": order_id }),
    )
    .await;
    assert_eq!(
        alice_read["order"]["decisions"][0]["identity"]["key"],
        "alice-offer"
    );
    let bob_read = answer(&bob, "workgraph_order_get", json!({ "order_id": order_id })).await;
    assert_eq!(bob_read["order"]["id"], json!(order_id));
    assert!(bob_read["order"]["decisions"][0].get("identity").is_none());
    assert!(!bob_read.to_string().contains("alice-offer"));

    // A stated scope is the graph's own or refused, as for an item read.
    let elsewhere = error(
        &alice,
        "workgraph_order_get",
        json!({ "order_id": order_id, "realm_id": "another.realm" }),
    )
    .await;
    assert!(failure_text(&elsewhere).contains("(code invalid_arguments)"));
    let stated = answer(
        &alice,
        "workgraph_order_get",
        json!({ "order_id": order_id, "realm_id": REALM, "namespace": "default" }),
    )
    .await;
    assert_eq!(stated, alice_read);
}

#[tokio::test]
async fn a_list_ends_early_with_a_cursor_that_continues_it() {
    let rig = Rig::new();
    let (alice, bob) = (rig.principal("alice"), rig.principal("bob"));
    let mut offered = Vec::new();
    for index in 0..3 {
        let item = rig
            .item_held_by(&principal_key("alice"), &format!("work {index}"))
            .await;
        let outcome = answer(
            &alice,
            "workgraph_order_offer",
            transfer_args(&principal_key("bob"), &item, &format!("offer-{index}")),
        )
        .await;
        offered.push(committed(&outcome).0);
    }
    offered.reverse(); // newest first

    let first = answer(&bob, "workgraph_order_pending", json!({ "limit": 2 })).await;
    assert_eq!(order_ids(&first), offered[..2]);
    assert_eq!(first["truncated"], true);
    let cursor = first["next_cursor"].as_str().expect("a cursor");
    let rest = answer(
        &bob,
        "workgraph_order_pending",
        json!({ "limit": 2, "cursor": cursor }),
    )
    .await;
    assert_eq!(order_ids(&rest), offered[2..]);
    assert_eq!(rest["truncated"], false);
    assert!(rest.get("next_cursor").is_none());

    // The same page through the list, by the filter pending stands for.
    let listed = answer(
        &bob,
        "workgraph_order_list",
        json!({ "mine": "acceptor", "states": ["offered"], "limit": 2 }),
    )
    .await;
    assert_eq!(listed, first);
}

// ---------------------------------------------------------------------------
// Refusals and keys
// ---------------------------------------------------------------------------

/// A shorthand is scoped to a bound mob member. Neither a profile, a mob
/// override nor a mixture of a designation and a member is a valid address.
#[tokio::test]
async fn member_offers_are_scoped_strict_and_replay_as_the_canonical_party() {
    let (ada, ben) = (member_key("ada"), member_key("mk--ops_ctester"));
    let rig = Rig::with_answers(
        HostAnswers::default()
            .seated(&ada, seat(1))
            .seated(&ben, seat(2))
            .apply(&ben, WorkOfferApplyFact::NotDeclared),
    );
    let tools = rig.tools_of(member_actor("ada", 1));
    let offer = "workgraph_order_offer";
    let item = rig.item_held_by(&ada, "review the report").await;
    let explicit = transfer_args(&ben, &item, "review");
    let mut args = explicit.clone();
    for invalid in [
        json!({"kind":"member","member":"ben"}),
        json!({"kind":"identity","identity":"ben","member_id":"ben"}),
        json!({"kind":"identity","identity":" ben"}),
        json!({"kind":"identity","identity":"ben/joe"}),
        json!({"kind":"identity","identity":""}),
        json!({"kind":"identity","identity":"ops:\nreviewer"}),
        json!({"kind":"member_id","member_id":"ops:tester"}),
        json!({"kind":"member_id","member_id":"ben","identity":"ben"}),
        json!({"kind":"member_id","member_id":""}),
        json!(["member_id", "mk--ops_ctester"]),
        json!({"kind":"member_id","member_id":"ops:\nreviewer"}),
        json!({"kind":"member_id","member_id":"  "}),
        json!({"kind":"member_id","member_id":"mob/other/agent/ben"}),
        json!({"kind":"member_id","member_id":"ben","mob_id":"other"}),
        json!({"kind":"member_id","member_id":"ben","key":ben}),
        json!({"kind":"member_id","profile":"tester"}),
        json!({"kind":"member_id","peer_id":"peer"}),
        json!({"kind":"local","member_id":"ben","key":ben}),
    ] {
        args["acceptor"] = invalid;
        let err = error(&tools, offer, args.clone()).await;
        assert!(err.to_string().contains("invalid_arguments"), "{err:?}");
    }
    args["acceptor"] = json!({"kind":"member_id","member_id":"mk--ops_ctester"});
    let refused = error(&rig.principal("principal"), offer, args.clone()).await;
    assert!(refused.to_string().contains("invalid_arguments"));
    let unbound = WorkGraphToolSurface::new(rig.unbound()).with_order_tools();
    let refused = error(&unbound, offer, args.clone()).await;
    assert_eq!(refusal_code(&refused), "actor_required");
    assert_eq!(rig.stored_orders().await, 0);
    let recorded = answer(&tools, offer, args).await;
    assert_eq!(recorded["outcome"], "committed");
    let mut by_identity = explicit.clone();
    by_identity["acceptor"] = json!({"kind":"identity","identity":"ops:tester"});
    let also = answer(&tools, offer, by_identity).await;
    assert_eq!(also["outcome"], "replayed");
    assert_eq!(also["receipt"], recorded["receipt"]);
    let replay = answer(&tools, offer, explicit).await;
    assert_eq!(replay["outcome"], "replayed");
    assert_eq!(replay["receipt"], recorded["receipt"]);
    assert_eq!(rig.stored_orders().await, 1);
}

/// Whatever is wrong on the other party's side is one answer. Through the
/// tools it is one text and one typed value, byte for byte: for a member
/// the host's declaration names and no apply reached, for a name nobody
/// holds, and where the host installed no answers at all.
#[tokio::test]
async fn whatever_is_wrong_with_the_other_party_is_one_answer_byte_for_byte() {
    let declared = member_key("declared-not-applied");
    let nobody = member_key("nobody");
    let rig = Rig::with_answers(
        HostAnswers::default()
            .seated(&declared, seat(1))
            .apply(&declared, WorkOfferApplyFact::NotApplied)
            .apply(&nobody, WorkOfferApplyFact::NotDeclared),
    );
    let alice = rig.principal("alice");
    let no_answers = WorkGraphToolSurface::new(rig.unbound().bound_to(principal_actor("alice")))
        .with_order_tools();
    let first = rig.item_held_by(&principal_key("alice"), "first").await;
    let second = rig.item_held_by(&principal_key("alice"), "second").await;
    let third = rig.item_held_by(&principal_key("alice"), "third").await;

    let to_declared = error(
        &alice,
        "workgraph_order_offer",
        transfer_args(&declared, &first, "k-declared"),
    )
    .await;
    let to_nobody = error(
        &alice,
        "workgraph_order_offer",
        transfer_args(&nobody, &second, "k-nobody"),
    )
    .await;
    let without_answers = error(
        &no_answers,
        "workgraph_order_offer",
        transfer_args(&declared, &third, "k-no-answers"),
    )
    .await;

    let one = to_declared.to_transcript_content();
    assert_eq!(one, to_nobody.to_transcript_content());
    assert_eq!(one, without_answers.to_transcript_content());
    assert_eq!(
        one,
        WorkOrderToolError::Refused(WorkOrderRefusal::AuthorityNotLive)
            .for_tool(WorkOrderToolContract::Offer, &json!({}))
            .to_transcript_content()
    );
    // The whole of it, pinned: the refusal, fixed offer guidance, its typed
    // form, and not a word of who was asked about.
    assert_eq!(
        serde_json::from_str::<Value>(&one).expect("payload"),
        json!({
            "error": "execution_failed",
            "message": "Tool execution failed: the authority for this order input is not current (code authority_not_live). No offer was recorded. This does not establish a host outage. For a teammate, check the exact member identity against your permitted roster (list_members agent_identity for member_id or Meta identity_list name for identity, when available). A profile or peer_id cannot substitute. Do not offer again this turn.",
            "data": { "refusal": { "code": "authority_not_live" } }
        })
    );
    assert_eq!(
        rig.stored_orders().await,
        0,
        "a refused offer writes nothing"
    );

    // The refused keys were not recorded: each commits once the cause is
    // gone, here with an acceptor that needs no host answer.
    let committed_now = answer(
        &alice,
        "workgraph_order_offer",
        transfer_args(&principal_key("bob"), &first, "k-declared"),
    )
    .await;
    assert_eq!(committed_now["outcome"], "committed");
}

#[tokio::test]
async fn the_same_key_again_is_the_recorded_answer_to_its_caller_and_nothing_to_another() {
    let rig = Rig::new();
    let (alice, bob, carol) = (
        rig.principal("alice"),
        rig.principal("bob"),
        rig.principal("carol"),
    );
    let item = rig.item_held_by(&principal_key("alice"), "the work").await;
    let offer = transfer_args(&principal_key("bob"), &item, "shared-key");
    let first = answer(&alice, "workgraph_order_offer", offer.clone()).await;
    let (order_id, version) = committed(&first);

    // The same key and arguments again, to the caller that made the input:
    // the first receipt, nothing written.
    let again = answer(&alice, "workgraph_order_offer", offer.clone()).await;
    assert_eq!(again["outcome"], "replayed");
    assert_eq!(again["receipt"], first["receipt"]);
    assert_eq!(rig.stored_orders().await, 1);

    // The same key with other arguments, to that caller: a conflict that
    // names its own order, nothing written.
    let mut other = offer.clone();
    other["terms"] = json!({ "note": "another request" });
    let conflict = answer(&alice, "workgraph_order_offer", other).await;
    assert_eq!(
        conflict,
        json!({
            "outcome": "conflict", "input_key": "shared-key", "order_id": order_id,
            "step": "offer"
        })
    );
    assert_eq!(rig.stored_orders().await, 1);

    // A key is its caller's. The same key text from another caller is a
    // new key there: that caller is answered for its own request, as if
    // the text had never been used, and gets nothing of what is recorded
    // under Alice's key, neither a replay nor a conflict.
    //
    // Carol, no party, sends Alice's very arguments under the same text:
    // her own offer, refused on her own standing (she does not hold the
    // item).
    let refused = error(&carol, "workgraph_order_offer", offer.clone()).await;
    assert_eq!(refusal_code(&refused), "old_owner_mismatch");
    assert!(!refused.to_transcript_content().contains(&order_id));
    // Carol's own request under the same text commits as a new input.
    let carol_item = rig.item_held_by(&principal_key("carol"), "carol's").await;
    let carols = answer(
        &carol,
        "workgraph_order_offer",
        transfer_args(&principal_key("bob"), &carol_item, "shared-key"),
    )
    .await;
    let (carol_order, _) = committed(&carols);
    assert_ne!(carol_order, order_id);
    assert_eq!(rig.stored_orders().await, 2);
    // Bob, the other party of Alice's order, sends her arguments under the
    // same text: his own offer, to himself, refused as that.
    let refused = error(&bob, "workgraph_order_offer", offer.clone()).await;
    let text = failure_text(&refused);
    assert!(text.contains("(code invalid_arguments)"), "{text}");
    assert!(!text.contains(&order_id), "{text}");
    // And Bob's acceptance under the same text is his own new input: it
    // commits, and repeats to him as his own receipt.
    let accept = json!({
        "order_id": order_id, "expected_version": version, "input_key": "shared-key"
    });
    let accepted = answer(&bob, "workgraph_order_accept", accept.clone()).await;
    assert_eq!(accepted["outcome"], "committed");
    assert_eq!(accepted["receipt"]["input"], "accept");
    let accepted_again = answer(&bob, "workgraph_order_accept", accept).await;
    assert_eq!(accepted_again["outcome"], "replayed");
    assert_eq!(accepted_again["receipt"], accepted["receipt"]);

    // Alice's key still answers Alice with her first receipt, whatever the
    // order has become since.
    let still = answer(&alice, "workgraph_order_offer", offer).await;
    assert_eq!(still["outcome"], "replayed");
    assert_eq!(still["receipt"], first["receipt"]);
    assert_eq!(rig.stored_orders().await, 2);
}

#[tokio::test]
async fn what_the_service_calls_invalid_input_is_invalid_arguments_and_writes_nothing() {
    let rig = Rig::new();
    let alice = rig.principal("alice");
    let item = rig.item_held_by(&principal_key("alice"), "the work").await;

    // An offer whose stated time already ran out is no offer.
    let mut expired = transfer_args(&principal_key("bob"), &item, "k1");
    expired["terms"] = json!({ "offer_expires_at": "2020-01-01T00:00:00Z" });
    // A kind that does not fit its subject.
    let mut misfit = transfer_args(&principal_key("bob"), &item, "k2");
    misfit["kind"] = json!("assign");
    // A scope outside the grant.
    let mut elsewhere = transfer_args(&principal_key("bob"), &item, "k3");
    elsewhere["realm_id"] = json!("another.realm");
    // A hand-over cannot be requested, and a digest is no evidence of a
    // holder of this graph: neither has a place in the arguments.
    let hand_over = json!({
        "order_id": "order_1", "expected_version": 1, "outcome": "handed_over",
        "input_key": "k4"
    });
    let digest = json!({
        "order_id": "order_1", "expected_version": 1, "outcome": "completed",
        "evidence": [{ "kind": "counterpart_digest", "evidence_kind": "report", "digest": "d" }],
        "input_key": "k5"
    });
    // A result text belongs to a completed closure: a closure without
    // success states its reason.
    let result_of_a_failure = json!({
        "order_id": "order_1", "expected_version": 1, "outcome": "failed",
        "result": "half of it", "input_key": "k6"
    });
    for (name, args) in [
        ("workgraph_order_offer", expired),
        ("workgraph_order_offer", misfit),
        ("workgraph_order_offer", elsewhere),
        ("workgraph_order_close", hand_over),
        ("workgraph_order_close", digest),
        ("workgraph_order_close", result_of_a_failure),
        ("workgraph_order_list", json!({ "limit": 1001 })),
        (
            "workgraph_order_pending",
            json!({ "cursor": "not a cursor" }),
        ),
    ] {
        let refused = error(&alice, name, args.clone()).await;
        let text = failure_text(&refused);
        assert!(
            text.contains("(code invalid_arguments)"),
            "{name} {args}: {text}"
        );
    }
    assert_eq!(rig.stored_orders().await, 0);

    // The typed form of such a failure is the family's own error.
    let typed = handle_work_order_tools_call(
        &rig.service_of(principal_actor("alice")),
        "workgraph_order_list",
        &json!({ "limit": 1001 }),
    )
    .await
    .expect_err("a limit above the maximum");
    let WorkOrderToolError::Tool(typed) = typed else {
        panic!("expected the family's tool error, got {typed:?}");
    };
    assert_eq!(typed.code, WorkGraphToolErrorCode::InvalidArguments);

    // A name outside the catalog is no order tool.
    let unknown = handle_work_order_tools_call(
        &rig.service_of(principal_actor("alice")),
        "workgraph_claim",
        &json!({}),
    )
    .await
    .expect_err("an item tool is no order tool");
    let WorkOrderToolError::Tool(unknown) = unknown else {
        panic!("expected the family's tool error, got {unknown:?}");
    };
    assert_eq!(unknown.code, WorkGraphToolErrorCode::NotFound);
}

// ---------------------------------------------------------------------------
// The caller of the session a call is dispatched in
// ---------------------------------------------------------------------------

const SESSION_OF_BOB: &str = "019e63c2-0000-7000-8000-0000000000b2";

/// The host's answer for a session: the member whose session it is.
struct SessionCallers(BTreeMap<String, WorkOwnerKey>);

#[async_trait]
impl crate::AttentionTargetRealmResolver for SessionCallers {
    async fn member_owner_key_for_session(
        &self,
        session_id: &meerkat_core::SessionId,
    ) -> Result<Option<WorkOwnerKey>, crate::WorkGraphError> {
        Ok(self.0.get(&session_id.to_string()).cloned())
    }
}

/// A host whose answer for a session fails, and how often it was asked.
struct NoSessionAnswer(std::sync::atomic::AtomicUsize);

impl NoSessionAnswer {
    fn asked(&self) -> usize {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait]
impl crate::AttentionTargetRealmResolver for NoSessionAnswer {
    async fn member_owner_key_for_session(
        &self,
        _session_id: &meerkat_core::SessionId,
    ) -> Result<Option<WorkOwnerKey>, crate::WorkGraphError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(crate::WorkGraphError::Store(
            "the host cannot say whose session this is".to_string(),
        ))
    }
}

/// Call `name` on `tools` as the model of the session `session` does: with
/// that session's runtime identity in the dispatch context.
async fn call_in_session(
    tools: &WorkGraphToolSurface,
    session: &str,
    name: &str,
    args: Value,
) -> Result<Value, ToolError> {
    let raw = serde_json::value::RawValue::from_string(args.to_string()).expect("raw arguments");
    let context = ToolDispatchContext::default().with_runtime_identity(
        meerkat_core::SessionId::parse(session).expect("session id"),
        None,
    );
    let outcome = tools
        .dispatch_with_context(
            ToolCallView {
                id: "call",
                name,
                args: &raw,
            },
            &context,
        )
        .await?;
    Ok(serde_json::from_str(&outcome.result.text_content()).expect("a JSON answer"))
}

/// The records of the item ledger of `service`'s scope: each event with who
/// wrote it.
async fn item_records(service: &WorkGraphService) -> Vec<crate::WorkGraphEventRecord> {
    service
        .events_page_in_feed(
            crate::WorkGraphEventFilter::default(),
            &crate::WorkGraphFeedFilter::default(),
        )
        .await
        .expect("the item ledger's records")
        .events
}

fn accept_args(order: &str, version: u64, key: &str) -> Value {
    json!({ "order_id": order, "expected_version": version, "input_key": key })
}

/// An order input made through the tools is written for the caller of the
/// session its call is dispatched in: the events of the item ledger its step
/// appends name the host's key for that session, as a plain write's do, and
/// not the order's own actor. A call with no runtime identity is written for
/// the actor the host bound for orders.
#[tokio::test]
async fn an_order_input_through_the_tools_is_written_for_the_caller_of_its_session() {
    let rig = Rig::new();
    let in_session = member_key("bob-in-session");
    let callers: Arc<dyn crate::AttentionTargetRealmResolver> = Arc::new(SessionCallers(
        BTreeMap::from([(SESSION_OF_BOB.to_string(), in_session.clone())]),
    ));
    let tools = |actor: WorkActor| {
        WorkGraphToolSurface::new(
            rig.service_of(actor)
                .with_attention_realm_resolver(callers.clone()),
        )
        .with_order_tools()
    };
    let alice = tools(principal_actor("alice"));
    let bob = tools(principal_actor("bob"));

    // In bob's session: the accept moves the item to bob, and its events
    // are the session's caller's.
    let first = rig.item_held_by(&principal_key("alice"), "review").await;
    let (order, version) = committed(
        &answer(
            &alice,
            "workgraph_order_offer",
            transfer_args(&principal_key("bob"), &first, "offer-1"),
        )
        .await,
    );
    let before = item_records(&rig.unbound()).await.len();
    let accepted = call_in_session(
        &bob,
        SESSION_OF_BOB,
        "workgraph_order_accept",
        accept_args(&order, version, "accept-1"),
    )
    .await
    .expect("bob accepts in its session");
    assert_eq!(accepted["outcome"], "committed", "{accepted}");
    let written = item_records(&rig.unbound()).await.split_off(before);
    assert!(!written.is_empty(), "the accept wrote to the item ledger");
    for record in &written {
        assert_eq!(
            record.actor.as_ref(),
            Some(&in_session),
            "{:?} names the caller of the session, not the order's actor",
            record.event.kind
        );
    }

    // With no runtime identity the surface serves its own service, bound
    // to no caller: the step is written for the order's actor.
    let second = rig.item_held_by(&principal_key("alice"), "audit").await;
    let (order, version) = committed(
        &answer(
            &alice,
            "workgraph_order_offer",
            transfer_args(&principal_key("bob"), &second, "offer-2"),
        )
        .await,
    );
    let before = item_records(&rig.unbound()).await.len();
    let accepted = answer(
        &bob,
        "workgraph_order_accept",
        accept_args(&order, version, "accept-2"),
    )
    .await;
    assert_eq!(accepted["outcome"], "committed", "{accepted}");
    let written = item_records(&rig.unbound()).await.split_off(before);
    assert!(!written.is_empty(), "the accept wrote to the item ledger");
    for record in &written {
        assert_eq!(
            record.actor.as_ref(),
            Some(&principal_key("bob")),
            "{:?} names the actor bound for orders",
            record.event.kind
        );
    }
}

/// The host is asked whose session a call is made in only where the answer
/// of the call depends on it. A work order read and a tool of the
/// responsibility register do not: they are answered by a host that cannot
/// say, and it is not asked. An order input does: it is refused and writes
/// nothing.
#[tokio::test]
async fn an_order_read_and_a_register_tool_ask_the_host_nothing_of_the_session() {
    let host = Arc::new(NoSessionAnswer(std::sync::atomic::AtomicUsize::new(0)));
    let resolver: Arc<dyn crate::AttentionTargetRealmResolver> = host.clone();

    let rig = Rig::new();
    let tools = |actor: WorkActor| {
        WorkGraphToolSurface::new(
            rig.service_of(actor)
                .with_attention_realm_resolver(resolver.clone()),
        )
        .with_order_tools()
    };
    let alice = tools(principal_actor("alice"));
    let bob = tools(principal_actor("bob"));
    let item = rig.item_held_by(&principal_key("alice"), "review").await;
    let (order, version) = committed(
        &answer(
            &alice,
            "workgraph_order_offer",
            transfer_args(&principal_key("bob"), &item, "offer-1"),
        )
        .await,
    );

    for (name, args) in [
        ("workgraph_order_get", json!({ "order_id": order })),
        ("workgraph_order_list", json!({})),
        ("workgraph_order_pending", json!({})),
    ] {
        let answered = call_in_session(&bob, SESSION_OF_BOB, name, args.clone()).await;
        assert!(
            answered.is_ok(),
            "{name} {args} depends on no caller and is answered: {answered:?}"
        );
    }
    assert_eq!(
        host.asked(),
        0,
        "the host is not asked whose session it is for an order read"
    );

    let before = item_records(&rig.unbound()).await.len();
    let refused = call_in_session(
        &bob,
        SESSION_OF_BOB,
        "workgraph_order_accept",
        accept_args(&order, version, "accept-1"),
    )
    .await;
    assert!(
        refused.is_err(),
        "an order input depends on the caller and is refused: {refused:?}"
    );
    assert_eq!(host.asked(), 1, "the host was asked for the order input");
    let still = answer(&bob, "workgraph_order_get", json!({ "order_id": order })).await;
    assert_eq!(still["order"]["state"], "offered", "{still}");
    assert_eq!(
        item_records(&rig.unbound()).await.len(),
        before,
        "the refused input wrote nothing"
    );

    // The register's tools are served by the register's own service.
    let register = crate::register_rows::Rig::on(crate::register_rows::StoreKind::Memory);
    let plan = register
        .held_item(&crate::register_rows::member("liaison"), "release plan")
        .await;
    let surface = WorkGraphToolSurface::new(
        register
            .graph()
            .with_attention_realm_resolver(resolver.clone()),
    )
    .with_register_tools(register.as_actor("liaison", 3));
    let asked_before = host.asked();
    let opened = call_in_session(
        &surface,
        SESSION_OF_BOB,
        "workgraph_register_open",
        json!({ "work_id": plan.id.as_str(), "input_key": "open-1" }),
    )
    .await
    .expect("a register input in a session the host cannot name");
    assert_eq!(opened["outcome"], "committed", "{opened}");
    call_in_session(
        &surface,
        SESSION_OF_BOB,
        "workgraph_register_read",
        json!({ "work_id": plan.id.as_str() }),
    )
    .await
    .expect("a register read in a session the host cannot name");
    assert_eq!(
        host.asked(),
        asked_before,
        "the host is not asked whose session it is for a register tool"
    );
}

// ---------------------------------------------------------------------------
// The answer forms
// ---------------------------------------------------------------------------

/// The six tools that write, in catalog order.
const WRITE_TOOL_NAMES: &[&str] = &[
    "workgraph_order_offer",
    "workgraph_order_accept",
    "workgraph_order_decline",
    "workgraph_order_withdraw",
    "workgraph_order_close",
    "workgraph_order_sever",
];

/// One committed call of a tool that writes.
struct Write {
    tool: &'static str,
    /// Alice made the call, the offerer of every order of the walk; where
    /// not, Bob did, its acceptor.
    by_alice: bool,
    args: Value,
    answer: Value,
    /// The caller's own get of the order, made right after the call.
    read: Value,
}

/// Make one call of `tool` that commits, and read the order as its caller
/// does right after it. Answers the order and its version after the call.
async fn write_and_read(
    writes: &mut Vec<Write>,
    tool: &'static str,
    (by_alice, caller): (bool, &WorkGraphToolSurface),
    args: Value,
) -> (String, u64) {
    let outcome = answer(caller, tool, args.clone()).await;
    let (order_id, version) = committed(&outcome);
    let read = answer(
        caller,
        "workgraph_order_get",
        json!({ "order_id": order_id }),
    )
    .await;
    writes.push(Write {
        tool,
        by_alice,
        args,
        answer: outcome,
        read: read["order"].clone(),
    });
    (order_id, version)
}

/// One committed call of each of the six tools that write, in one graph in
/// which Alice offers and Bob is offered to. `form` is the `answer`
/// argument each of the six states, if any; the calls that only set a
/// scene state none.
async fn the_six_writes(
    rig: &Rig,
    alice: &WorkGraphToolSurface,
    bob: &WorkGraphToolSurface,
    form: Option<&str>,
) -> Vec<Write> {
    let stated = |mut args: Value| {
        if let Some(form) = form {
            args["answer"] = json!(form);
        }
        args
    };
    let offerer = principal_key("alice");
    let acceptor = principal_key("bob");
    let mut writes = Vec::new();

    // An order that is offered, accepted and closed.
    let item = rig.item_held_by(&offerer, "work that is closed").await;
    let (order, version) = write_and_read(
        &mut writes,
        "workgraph_order_offer",
        (true, alice),
        stated(transfer_args(&acceptor, &item, "w-offer")),
    )
    .await;
    let (_, version) = write_and_read(
        &mut writes,
        "workgraph_order_accept",
        (false, bob),
        stated(json!({ "order_id": order, "expected_version": version, "input_key": "w-accept" })),
    )
    .await;
    write_and_read(
        &mut writes,
        "workgraph_order_close",
        (false, bob),
        stated(json!({
            "order_id": order, "expected_version": version, "outcome": "failed",
            "reason": { "note": "no time for it" }, "input_key": "w-close"
        })),
    )
    .await;

    // An offer that is declined.
    let item = rig.item_held_by(&offerer, "work that is declined").await;
    let (order, version) = committed(
        &answer(
            alice,
            "workgraph_order_offer",
            transfer_args(&acceptor, &item, "w-offer-2"),
        )
        .await,
    );
    write_and_read(
        &mut writes,
        "workgraph_order_decline",
        (false, bob),
        stated(json!({
            "order_id": order, "expected_version": version,
            "reason": { "note": "no capacity" }, "input_key": "w-decline"
        })),
    )
    .await;

    // An offer that is withdrawn.
    let item = rig.item_held_by(&offerer, "work that is withdrawn").await;
    let (order, version) = committed(
        &answer(
            alice,
            "workgraph_order_offer",
            transfer_args(&acceptor, &item, "w-offer-3"),
        )
        .await,
    );
    write_and_read(
        &mut writes,
        "workgraph_order_withdraw",
        (true, alice),
        stated(
            json!({ "order_id": order, "expected_version": version, "input_key": "w-withdraw" }),
        ),
    )
    .await;

    // An accepted order whose holder gave the item up, ended by its offerer.
    let item = rig.item_held_by(&offerer, "work that is given up").await;
    let (order, version) = committed(
        &answer(
            alice,
            "workgraph_order_offer",
            transfer_args(&acceptor, &item, "w-offer-4"),
        )
        .await,
    );
    let (_, version) = committed(
        &answer(
            bob,
            "workgraph_order_accept",
            json!({ "order_id": order, "expected_version": version, "input_key": "w-accept-4" }),
        )
        .await,
    );
    let held = answer(bob, "workgraph_get", json!({ "id": item.id })).await;
    answer(
        bob,
        "workgraph_release",
        json!({ "id": item.id, "expected_revision": held["item"]["revision"] }),
    )
    .await;
    write_and_read(
        &mut writes,
        "workgraph_order_sever",
        (true, alice),
        stated(json!({ "order_id": order, "expected_version": version, "input_key": "w-sever" })),
    )
    .await;

    assert_eq!(
        writes
            .iter()
            .map(|write| write.tool)
            .collect::<BTreeSet<_>>(),
        WRITE_TOOL_NAMES.iter().copied().collect::<BTreeSet<_>>(),
        "each of the six tools that write, once"
    );
    assert_eq!(writes.len(), WRITE_TOOL_NAMES.len());
    writes
}

fn names(members: &[&str]) -> BTreeSet<String> {
    members.iter().map(|name| (*name).to_string()).collect()
}

/// A tool that writes answers the service's outcome with its receipt, and
/// nothing else, where its call states no `answer`: the two members
/// `outcome` and `receipt`, for each of the six tools, on the first call
/// and on its repeat. The receipt of the repeat is the first receipt.
///
/// A pin: it holds before the `answer` argument existed and after.
#[tokio::test]
async fn a_write_that_states_no_answer_is_answered_its_outcome_and_receipt_alone() {
    let rig = Rig::new();
    let (alice, bob) = (rig.principal("alice"), rig.principal("bob"));
    let writes = the_six_writes(&rig, &alice, &bob, None).await;
    let receipt_alone = names(&["outcome", "receipt"]);
    for write in &writes {
        let tool = write.tool;
        let caller = if write.by_alice { &alice } else { &bob };
        assert_eq!(
            field_names(&write.answer),
            receipt_alone,
            "{tool}: {}",
            write.answer
        );
        assert_eq!(write.answer["outcome"], "committed", "{tool}");
        let again = answer(caller, tool, write.args.clone()).await;
        assert_eq!(field_names(&again), receipt_alone, "{tool}: {again}");
        assert_eq!(again["outcome"], "replayed", "{tool}");
        assert_eq!(again["receipt"], write.answer["receipt"], "{tool}");
    }
}

/// With `answer: "full"` a write is answered the same outcome and receipt
/// and, beside them as `order`, the order as its caller reads it after the
/// write: member for member the `order` of that caller's own
/// `workgraph_order_get`, at the version the receipt names. It is the
/// caller's read, so the acceptor's shows no key of the offerer's input.
///
/// The form is no part of the input. The same key with another form is the
/// same input: it is answered `replayed` with the first receipt, in the
/// form the repeat asks for, and a repeat that asks for the whole answer
/// reads the order as it stands by then.
///
/// RED before the argument existed: a call that states `answer` was
/// refused as an argument the tool does not know.
#[tokio::test]
async fn a_write_asked_for_the_whole_answer_adds_its_caller_s_own_read_of_the_order() {
    let rig = Rig::new();
    let (alice, bob) = (rig.principal("alice"), rig.principal("bob"));
    let writes = the_six_writes(&rig, &alice, &bob, Some("full")).await;
    let with_the_order = names(&["order", "outcome", "receipt"]);
    for write in &writes {
        let tool = write.tool;
        let caller = if write.by_alice { &alice } else { &bob };
        assert_eq!(
            field_names(&write.answer),
            with_the_order,
            "{tool}: {}",
            write.answer
        );
        assert_eq!(write.answer["outcome"], "committed", "{tool}");
        assert_eq!(
            write.answer["order"], write.read,
            "{tool}: the order beside the receipt is the caller's own get"
        );
        assert_eq!(
            write.answer["order"]["id"], write.answer["receipt"]["order_id"],
            "{tool}"
        );
        assert_eq!(
            write.answer["order"]["version"], write.answer["receipt"]["order_version"],
            "{tool}"
        );
        if !write.by_alice {
            assert!(
                !write.answer.to_string().contains("w-offer"),
                "{tool}: the acceptor's read holds no key of the offerer's input: {}",
                write.answer
            );
        }

        // The same input again, in the two forms that answer the receipt
        // alone: the first receipt, and no order.
        let mut as_receipt = write.args.clone();
        as_receipt["answer"] = json!("receipt");
        let mut unstated = write.args.clone();
        unstated
            .as_object_mut()
            .expect("arguments")
            .remove("answer");
        for args in [as_receipt, unstated] {
            let again = answer(caller, tool, args).await;
            assert_eq!(
                again,
                json!({ "outcome": "replayed", "receipt": write.answer["receipt"] }),
                "{tool}"
            );
        }
        // And asking for the whole answer again: the first receipt, and
        // the order as the caller reads it now.
        let again = answer(caller, tool, write.args.clone()).await;
        assert_eq!(field_names(&again), with_the_order, "{tool}: {again}");
        assert_eq!(again["outcome"], "replayed", "{tool}");
        assert_eq!(again["receipt"], write.answer["receipt"], "{tool}");
        let now = answer(
            caller,
            "workgraph_order_get",
            json!({ "order_id": write.answer["receipt"]["order_id"] }),
        )
        .await;
        assert_eq!(
            again["order"], now["order"],
            "{tool}: a repeat reads the order as it stands by then"
        );
    }
}

/// Any other word for `answer` is refused as an invalid argument before
/// the service is asked: a tool that writes writes nothing and records no
/// key, and a list reads nothing. `summary` is no word of a write and
/// `receipt` none of a list.
///
/// RED before the argument existed in one part: the words were refused,
/// as every argument a tool does not know is, but so were `receipt`,
/// `summary` and `full`.
#[tokio::test]
async fn another_word_for_the_answer_is_refused_and_nothing_is_written() {
    let rig = Rig::new();
    let (alice, bob) = (rig.principal("alice"), rig.principal("bob"));
    let item = rig.item_held_by(&principal_key("alice"), "the work").await;
    let refused_for_the_argument = |refused: &ToolError, what: &str| {
        let text = failure_text(refused);
        assert!(text.contains("(code invalid_arguments)"), "{what}: {text}");
    };
    let no_word_of_a_write = [
        json!("everything"),
        json!("Full"),
        json!("summary"),
        json!(1),
    ];
    let no_word_of_a_list = [
        json!("everything"),
        json!("Full"),
        json!("receipt"),
        json!(1),
    ];

    // An offer.
    for word in &no_word_of_a_write {
        let mut args = transfer_args(&principal_key("bob"), &item, "k-offer");
        args["answer"] = word.clone();
        let refused = error(&alice, "workgraph_order_offer", args).await;
        refused_for_the_argument(&refused, &format!("an offer with answer {word}"));
    }
    assert_eq!(rig.stored_orders().await, 0);

    // The five inputs on an order that stands offered. The service would
    // decide each on its own grounds; none reaches it.
    let (order, version) = committed(
        &answer(
            &alice,
            "workgraph_order_offer",
            transfer_args(&principal_key("bob"), &item, "k-offer"),
        )
        .await,
    );
    let get = json!({ "order_id": order });
    let before = answer(&alice, "workgraph_order_get", get.clone()).await;
    for (tool, caller, extra) in [
        ("workgraph_order_accept", &bob, json!({})),
        ("workgraph_order_decline", &bob, json!({ "reason": {} })),
        ("workgraph_order_withdraw", &alice, json!({})),
        (
            "workgraph_order_close",
            &bob,
            json!({ "outcome": "failed" }),
        ),
        ("workgraph_order_sever", &alice, json!({})),
    ] {
        for word in &no_word_of_a_write {
            let mut args = json!({
                "order_id": order, "expected_version": version, "input_key": format!("k-{tool}")
            });
            for (name, value) in extra.as_object().expect("extra arguments") {
                args[name.as_str()] = value.clone();
            }
            args["answer"] = word.clone();
            let refused = error(caller, tool, args).await;
            refused_for_the_argument(&refused, &format!("{tool} with answer {word}"));
        }
    }
    assert_eq!(
        answer(&alice, "workgraph_order_get", get).await,
        before,
        "no refused call moved the order"
    );
    assert_eq!(rig.stored_orders().await, 1);
    // No refused call recorded its key: the accept's commits as a new input.
    let accepted = answer(
        &bob,
        "workgraph_order_accept",
        json!({
            "order_id": order, "expected_version": version,
            "input_key": "k-workgraph_order_accept"
        }),
    )
    .await;
    assert_eq!(accepted["outcome"], "committed", "{accepted}");

    // The two lists.
    for tool in ["workgraph_order_list", "workgraph_order_pending"] {
        for word in &no_word_of_a_list {
            let refused = error(&bob, tool, json!({ "answer": word })).await;
            refused_for_the_argument(&refused, &format!("{tool} with answer {word}"));
        }
    }
}

/// A refusal is the same refusal whatever answer was asked for: its text
/// and its typed form are equal, byte for byte, with `answer` absent, with
/// `receipt` and with `full`, for each of the six tools. The form adds
/// nothing to a refusal, and a refused call reads no order.
///
/// RED before the argument existed: a call that states `answer` was
/// refused for the argument, which is another answer than the service's.
#[tokio::test]
async fn a_refusal_is_the_same_bytes_whatever_answer_was_asked_for() {
    let rig = Rig::new();
    let (alice, carol) = (rig.principal("alice"), rig.principal("carol"));
    let item = rig.item_held_by(&principal_key("alice"), "the work").await;
    let (order, version) = committed(
        &answer(
            &alice,
            "workgraph_order_offer",
            transfer_args(&principal_key("bob"), &item, "k-offer"),
        )
        .await,
    );

    // Carol is no party of the order and holds no item: her offer of
    // Alice's item and each of her inputs on the order is refused.
    let on_the_order = |extra: Value, key: &str| {
        let mut args = json!({ "order_id": order, "expected_version": version, "input_key": key });
        for (name, value) in extra.as_object().expect("extra arguments") {
            args[name.as_str()] = value.clone();
        }
        args
    };
    let calls = [
        (
            "workgraph_order_offer",
            transfer_args(&principal_key("bob"), &item, "c-offer"),
        ),
        (
            "workgraph_order_accept",
            on_the_order(json!({}), "c-accept"),
        ),
        (
            "workgraph_order_decline",
            on_the_order(json!({ "reason": {} }), "c-decline"),
        ),
        (
            "workgraph_order_withdraw",
            on_the_order(json!({}), "c-withdraw"),
        ),
        (
            "workgraph_order_close",
            on_the_order(json!({ "outcome": "failed" }), "c-close"),
        ),
        ("workgraph_order_sever", on_the_order(json!({}), "c-sever")),
    ];
    assert_eq!(
        calls.iter().map(|(tool, _)| *tool).collect::<Vec<_>>(),
        WRITE_TOOL_NAMES
    );
    for (tool, args) in calls {
        let unstated = error(&carol, tool, args.clone()).await;
        for form in ["receipt", "full"] {
            let mut stated = args.clone();
            stated["answer"] = json!(form);
            let refused = error(&carol, tool, stated).await;
            assert_eq!(
                refused.to_transcript_content(),
                unstated.to_transcript_content(),
                "{tool} with answer {form}"
            );
        }
        // The refusals of the service among them are typed, as before.
        match tool {
            "workgraph_order_offer" => assert_eq!(refusal_code(&unstated), "old_owner_mismatch"),
            "workgraph_order_accept" | "workgraph_order_decline" | "workgraph_order_withdraw" => {
                assert_eq!(refusal_code(&unstated), "order_not_found", "{tool}");
            }
            _ => {}
        }
    }
    assert_eq!(rig.stored_orders().await, 1, "no refused call wrote");
}

/// A list that states no `answer` answers one short row for each order:
/// what its reader needs to name the order for its next step (its id and
/// its version), its state and kind, the other party, the title of an item
/// an assign proposes, and a standing only where the order no longer
/// stands as its state says. Nothing else of an order is on a row: no
/// terms, no decision, no description, no note. `answer: "summary"` is the
/// same answer.
///
/// RED before the rows: a list answered the whole orders, as `orders`.
#[tokio::test]
async fn a_list_answers_short_rows_that_name_each_order_for_its_next_step() {
    let rig = Rig::new();
    let (alice, bob) = (rig.principal("alice"), rig.principal("bob"));

    // An assign with a note for the acceptor, then a transfer.
    let assigned = answer(
        &alice,
        "workgraph_order_offer",
        json!({
            "kind": "assign",
            "acceptor": local(&principal_key("bob")),
            "subject": {
                "proposed": { "title": "write the report", "description": "the long description" }
            },
            "terms": { "note": "a note for the acceptor" },
            "input_key": "assign-1",
        }),
    )
    .await;
    let (assign_id, assign_version) = committed(&assigned);
    let item = rig.item_held_by(&principal_key("alice"), "the work").await;
    let (transfer_id, transfer_version) = committed(
        &answer(
            &alice,
            "workgraph_order_offer",
            transfer_args(&principal_key("bob"), &item, "transfer-1"),
        )
        .await,
    );

    // The acceptor's rows, newest first, whole: each names the offerer.
    let offerer = json!({ "kind": "local", "key": principal_key("alice") });
    let pending = answer(&bob, "workgraph_order_pending", json!({})).await;
    assert_eq!(
        pending,
        json!({
            "rows": [
                {
                    "id": transfer_id, "version": transfer_version, "state": "offered",
                    "kind": "transfer", "counterpart": offerer,
                },
                {
                    "id": assign_id, "version": assign_version, "state": "offered",
                    "kind": "assign", "counterpart": offerer, "title": "write the report",
                },
            ],
            "truncated": false,
        })
    );
    let text = pending.to_string();
    for absent in [
        "a note for the acceptor",
        "the long description",
        "assign-1",
        "transfer-1",
        "terms",
        "decisions",
    ] {
        assert!(!text.contains(absent), "a row holds no {absent:?}: {text}");
    }
    assert_eq!(
        answer(
            &bob,
            "workgraph_order_pending",
            json!({ "answer": "summary" })
        )
        .await,
        pending,
        "`summary` is the answer of a call that states none"
    );

    // The offerer's rows name the acceptor.
    let offered = answer(&alice, "workgraph_order_list", json!({ "mine": "offerer" })).await;
    assert_eq!(
        order_ids(&offered),
        vec![transfer_id.clone(), assign_id.clone()]
    );
    for row in offered["rows"].as_array().expect("rows") {
        assert_eq!(
            row["counterpart"]["key"],
            json!(principal_key("bob")),
            "{row}"
        );
    }

    // A row is enough for the next step: the acceptor accepts the assign
    // by the id and the version its row names.
    let row = &pending["rows"][1];
    let accepted = answer(
        &bob,
        "workgraph_order_accept",
        json!({
            "order_id": row["id"], "expected_version": row["version"], "input_key": "accept-1"
        }),
    )
    .await;
    assert_eq!(accepted["outcome"], "committed", "{accepted}");
    assert_eq!(accepted["receipt"]["state"], "accepted", "{accepted}");
}

/// With `answer: "full"` a list answers what it answered before it had
/// rows: the whole orders as `orders`, each as its reader may have it,
/// with `truncated` and `next_cursor`. Member for member it is the page
/// the order service gives that reader. The page and its cursor are the
/// same in both forms, so the cursor of one continues the other.
///
/// RED before the argument existed: a list refused `answer`.
#[tokio::test]
async fn a_list_asked_for_the_whole_answer_is_the_service_s_page_of_whole_orders() {
    let rig = Rig::new();
    let (alice, bob) = (rig.principal("alice"), rig.principal("bob"));
    for index in 0..3 {
        let item = rig
            .item_held_by(&principal_key("alice"), &format!("work {index}"))
            .await;
        committed(
            &answer(
                &alice,
                "workgraph_order_offer",
                transfer_args(&principal_key("bob"), &item, &format!("offer-{index}")),
            )
            .await,
        );
    }

    // The page the service gives Bob, by the filter pending stands for.
    let (orders, next_cursor) = rig
        .service_of(principal_actor("bob"))
        .orders_page(WorkOrderFilter {
            mine: Some(WorkOrderRole::Acceptor),
            states: BTreeSet::from([WorkOrderState::Offered]),
            limit: Some(2),
            ..WorkOrderFilter::default()
        })
        .await
        .expect("the service's page");
    assert_eq!(orders.len(), 2);
    let cursor = next_cursor.expect("orders remain after the page");
    let page = json!({ "orders": orders, "truncated": true, "next_cursor": cursor });

    let whole = answer(
        &bob,
        "workgraph_order_pending",
        json!({ "limit": 2, "answer": "full" }),
    )
    .await;
    assert_eq!(whole, page, "pending");
    let listed = answer(
        &bob,
        "workgraph_order_list",
        json!({ "mine": "acceptor", "states": ["offered"], "limit": 2, "answer": "full" }),
    )
    .await;
    assert_eq!(listed, page, "the list, by the same filter");

    // The rows of the same call are the same orders in the same order, cut
    // at the same place.
    let rows = answer(&bob, "workgraph_order_pending", json!({ "limit": 2 })).await;
    let whole_ids: Vec<String> = whole["orders"]
        .as_array()
        .expect("orders")
        .iter()
        .map(|order| order["id"].as_str().expect("order id").to_string())
        .collect();
    assert_eq!(order_ids(&rows), whole_ids);
    assert_eq!(rows["truncated"], true);
    assert_eq!(rows["next_cursor"], whole["next_cursor"]);

    // The cursor of the rows continues the whole orders.
    let rest = answer(
        &bob,
        "workgraph_order_pending",
        json!({ "limit": 2, "cursor": rows["next_cursor"], "answer": "full" }),
    )
    .await;
    assert_eq!(rest["orders"].as_array().expect("orders").len(), 1);
    assert_eq!(rest["truncated"], false);
    assert!(rest.get("next_cursor").is_none());
}

/// A replay was readable when the service returned it. The optional full
/// answer must not fall back to those bytes after the item's audience changes.
#[tokio::test]
async fn a_full_offer_replay_rechecks_the_receipt_after_losing_item_access() {
    use crate::{WorkAudience, WorkGraphAudienceGrant, WorkOrderOutcome};

    let rig = Rig::new();
    let item = rig
        .item_held_by(&principal_key("alice"), "release plan")
        .await;
    rig.store.opt_into_named_audiences().await.unwrap();
    let service = rig
        .service_of(principal_actor("alice"))
        .with_audience_grant(WorkGraphAudienceGrant::outside_every_audience());
    let args = transfer_args(&principal_key("bob"), &item, "offer-key");
    let call = || handle_work_order_tools_call(&service, "workgraph_order_offer", &args);
    let committed = call().await.unwrap();
    let replay: WorkOrderOutcome = serde_json::from_value(call().await.unwrap()).unwrap();
    assert!(
        matches!(&replay, WorkOrderOutcome::Replayed { receipt } if json!(receipt) == committed["receipt"])
    );

    let limited = WorkAudience::new("reviewers").unwrap();
    let host = rig
        .unbound()
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([limited.clone()]));
    let current = host.get(None, None, item.id).await.unwrap();
    host.set_audience(None, None, current.id, current.revision, Some(limited))
        .await
        .unwrap();
    let fallback = super::orders::written(&service, &replay, WorkOrderWriteAnswer::Full)
        .await
        .unwrap_err();
    let lookup = call().await.unwrap_err();
    assert_eq!(fallback, lookup);
    assert!(
        matches!(lookup, WorkOrderToolError::Tool(error) if error.code == WorkGraphToolErrorCode::Conflict)
    );
}

/// A write that committed is never answered as a failure for the read made
/// after it. The answer of a write is composed from the service's outcome
/// and the caller's own read of the order; given a committed outcome and a
/// caller whose read of that order is refused, or fails, a call that asked
/// for the whole answer is answered the outcome and its receipt, without
/// `order`. So is an outcome that holds no receipt.
#[tokio::test]
async fn a_committed_write_whose_read_is_refused_or_fails_is_answered_its_receipt() {
    let rig = Rig::new();
    let alice = rig.principal("alice");
    let item = rig.item_held_by(&principal_key("alice"), "the work").await;
    let offered = answer(
        &alice,
        "workgraph_order_offer",
        transfer_args(&principal_key("bob"), &item, "k-offer"),
    )
    .await;
    let (order, _) = committed(&offered);
    let order_id = WorkOrderId::new(order.as_str()).expect("order id");
    let outcome: crate::order::WorkOrderOutcome =
        serde_json::from_value(offered.clone()).expect("the committed outcome");

    // The caller reads its order: the whole answer holds it.
    let read = super::orders::written(
        &rig.service_of(principal_actor("alice")),
        &outcome,
        WorkOrderWriteAnswer::Full,
    )
    .await
    .expect("the answer of the write");
    assert_eq!(read["order"]["id"], json!(order), "{read}");
    assert_eq!(read["receipt"], offered["receipt"]);

    // A caller whose read of the order is refused: no party of it.
    let refused_read = rig.service_of(principal_actor("carol"));
    assert!(
        matches!(
            refused_read.get_order(&order_id).await,
            Err(crate::order::WorkOrderError::Refused(
                WorkOrderRefusal::OrderNotFound { .. }
            ))
        ),
        "the read is refused"
    );
    // A caller whose read of the order fails: its store keeps no orders.
    let keeps_no_orders: Arc<dyn WorkGraphStore> = Arc::new(crate::store::DisabledWorkGraphStore);
    let failing_read =
        WorkGraphService::with_scope(keeps_no_orders, REALM, WorkNamespace::default())
            .bound_to(principal_actor("alice"));
    assert!(
        matches!(
            failing_read.get_order(&order_id).await,
            Err(crate::order::WorkOrderError::Graph(_))
        ),
        "the read fails"
    );
    for (what, service) in [
        ("a refused read", refused_read),
        ("a failing read", failing_read),
    ] {
        let answered = super::orders::written(&service, &outcome, WorkOrderWriteAnswer::Full)
            .await
            .unwrap_or_else(|error| panic!("{what} failed the answer of the write: {error:?}"));
        assert_eq!(
            answered, offered,
            "{what}: the outcome and its receipt, and no order"
        );
    }

    // An outcome that holds no receipt is answered as it is.
    let mut other = transfer_args(&principal_key("bob"), &item, "k-offer");
    other["terms"] = json!({ "note": "another request" });
    other["answer"] = json!("full");
    let conflict = answer(&alice, "workgraph_order_offer", other).await;
    assert_eq!(
        conflict,
        json!({
            "outcome": "conflict", "input_key": "k-offer", "order_id": order, "step": "offer"
        })
    );
}

#[tokio::test]
async fn local_file_assignment_through_tools_needs_the_registered_result_and_current_evidence() {
    struct Files;
    impl crate::WorkOrderFileAuthority for Files {
        fn commit_while_authorized(
            &self,
            order: &crate::WorkOrder,
            commit: &mut dyn FnMut(),
        ) -> crate::WorkOrderHoldAnswer {
            if let Some(result) = order
                .closure
                .as_ref()
                .and_then(|closure| closure.file_result.as_ref())
                && result.file.artifact_id.as_str() != "registered"
            {
                return crate::WorkOrderHoldAnswer::NotCurrent;
            }
            commit();
            crate::WorkOrderHoldAnswer::Held
        }
        fn may_disclose(
            &self,
            _: &WorkActor,
            _: &crate::WorkOrder,
            _: &meerkat_core::artifact::FileRevision,
        ) -> bool {
            true
        }
    }

    let rig = Rig::new();
    let service = rig.service_of(principal_actor("alice"));
    assert!(
        service
            .install_order_file_authority(Arc::new(Files))
            .is_ok()
    );
    let bob = WorkGraphToolSurface::new(service.clone().bound_to(principal_actor("bob")))
        .with_order_tools();
    let alice = WorkGraphToolSurface::new(service).with_order_tools();
    let files = json!({
        "inputs":[{"realm":"test","artifact_id":"statement","revision":2}],
        "rights":["read","derive"], "purpose":"total", "expires_at_ms":4102444800000_u64,
        "result_required":true,"grant_temporary":true,
        "return_to":{"kind":"personal_agent","id":"alice","qualification":{"kind":"qualified","trust_domain_id":"test"}}
    });
    let (id, version) = committed(
        &answer(
            &alice,
            "workgraph_order_offer",
            json!({
                "kind":"assign", "acceptor":local(&principal_key("bob")), "input_key":"assign",
                "subject":{"proposed":{"title":"produce totals"}}, "terms":{"files":files},
            }),
        )
        .await,
    );
    let accepted = answer(
        &bob,
        "workgraph_order_accept",
        full(accept_args(&id, version, "take")),
    )
    .await;
    assert_eq!(accepted["order"]["terms"]["files"], files);
    let item_id = &accepted["receipt"]["item"]["item_id"];
    let item = answer(&bob, "workgraph_get", json!({"id":item_id})).await;
    answer(&bob, "workgraph_add_evidence", json!({
        "id":item_id, "expected_revision":item["item"]["revision"], "evidence":{"kind":"report","id":"ev"}
    })).await;
    let mut close = json!({
        "order_id":id,"expected_version":accepted["receipt"]["order_version"],
        "outcome":"completed","input_key":"done","evidence_ids":["ev"],
        "file_result":{"file":{"realm":"test","artifact_id":"unregistered","revision":1},
            "evidence_id":"ev","operation_id":uuid::Uuid::new_v4()}
    });
    let denied = error(&bob, "workgraph_order_close", close.clone()).await;
    assert_eq!(refusal_code(&denied), "authority_not_live");
    assert!(
        denied
            .to_transcript_content()
            .contains("exact result registration")
    );
    close["file_result"]["file"]["artifact_id"] = json!("registered");
    committed(&answer(&bob, "workgraph_order_close", close.clone()).await);
    let received = answer(&alice, "workgraph_order_get", json!({"order_id":id})).await;
    assert_eq!(
        received["order"]["closure"]["file_result"],
        close["file_result"]
    );
}
