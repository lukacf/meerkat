//! The work order tools of a member placed on another host.
//!
//! A placed member holds no WorkGraph service: the graph stays with its
//! controlling host. Where the controlling host gave it the work order
//! tools (the member's spec carries `overlay.work_orders`), the member host
//! mounts four forwarding tools, and each call travels as one typed request
//! on the member upcall lane ([`MemberOperatorOp`]'s four `WorkOrder*`
//! variants). This module holds what both ends share:
//!
//! - the four tool definitions as the member sees them
//!   ([`remote_work_order_tool_defs`]): the local catalog's own definitions
//!   without the three arguments the wire has no member for (`realm_id`,
//!   `namespace`, `answer`);
//! - the map from a member's tool call to the typed request
//!   ([`work_order_op_of_call`]), which refuses every argument the request
//!   has no member for;
//! - the map from the typed request back to the local tool's name and
//!   arguments ([`work_order_call_of_op`]), which the controlling host
//!   hands to the order tools' own handler.
//!
//! A request carries an order id, the version the member read, the member's
//! key for the input, a decline's reason and a page of a read. Who acts is
//! never in it: the controlling host binds the mob's WorkGraph service to
//! the member that signed the request, in the seat the mob placed it in.

use std::sync::Arc;

use meerkat::WorkOrderToolContract;
use meerkat_core::error::ToolError;
use meerkat_core::types::{ToolCallView, ToolDef, ToolProvenance, ToolSourceKind};
use serde::Deserialize;
use serde_json::{Value, json};

use super::bridge_protocol::MemberOperatorOp;

/// The four work order tools a placed member is given, in catalog order.
pub(crate) const REMOTE_WORK_ORDER_TOOLS: [WorkOrderToolContract; 4] = [
    WorkOrderToolContract::Accept,
    WorkOrderToolContract::Decline,
    WorkOrderToolContract::Get,
    WorkOrderToolContract::Pending,
];

/// The arguments of the local tools that a placed member's tools do not
/// have: the wire has no member for them.
const ARGUMENTS_NOT_CARRIED: [&str; 3] = ["realm_id", "namespace", "answer"];

/// What the local catalog says of the answer form of a write, and what a
/// placed member is told instead.
const LOCAL_WRITE_ANSWER: &str = " Answers the outcome with its receipt; `answer: \"full\"` adds `order`, the order as you read it after the write.";
const REMOTE_WRITE_ANSWER: &str = " Answers the outcome with its receipt.";

/// What the local catalog says of the answer form of the pending list.
const LOCAL_PENDING_ANSWER: &str =
    " With `answer: \"full\"` it answers the whole orders, as `orders`.";
const REMOTE_PENDING_ANSWER: &str = " Read one order whole with workgraph_order_get.";

/// The source every WorkGraph tool definition names.
const WORKGRAPH_SOURCE_ID: &str = "workgraph";

/// The description a placed member reads for `contract`: the local
/// catalog's text, without what it says of an argument the member's tool
/// does not have.
fn remote_description(contract: WorkOrderToolContract) -> String {
    let local = contract.description();
    match contract {
        WorkOrderToolContract::Accept | WorkOrderToolContract::Decline => {
            local.replace(LOCAL_WRITE_ANSWER, REMOTE_WRITE_ANSWER)
        }
        WorkOrderToolContract::Pending => {
            local.replace(LOCAL_PENDING_ANSWER, REMOTE_PENDING_ANSWER)
        }
        _ => local.to_string(),
    }
}

/// The local catalog's schema of one tool, without the arguments the wire
/// does not carry.
fn remote_schema(mut schema: Value) -> Value {
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        for argument in ARGUMENTS_NOT_CARRIED {
            properties.remove(argument);
        }
    }
    if let Some(required) = schema.get_mut("required").and_then(Value::as_array_mut) {
        required.retain(|name| {
            name.as_str()
                .is_none_or(|name| !ARGUMENTS_NOT_CARRIED.contains(&name))
        });
    }
    schema
}

/// The four work order tools as a placed member sees them.
///
/// Each is the local catalog's own definition
/// ([`meerkat::work_order_tools_list`]) of the same name, minus the three
/// arguments the wire has no member for and the sentences about them. The
/// names are the local names, so a profile's deny list and a member's tool
/// access policy name them as they name the local tools.
pub(crate) fn remote_work_order_tool_defs() -> Vec<Arc<ToolDef>> {
    let local = meerkat::work_order_tools_list();
    REMOTE_WORK_ORDER_TOOLS
        .iter()
        .filter_map(|contract| {
            let name = contract.name();
            let tool = local.iter().find(|tool| tool["name"] == json!(name))?;
            Some(Arc::new(ToolDef {
                audience: Default::default(),
                name: name.into(),
                description: remote_description(*contract),
                input_schema: remote_schema(tool["inputSchema"].clone()),
                provenance: Some(ToolProvenance {
                    kind: ToolSourceKind::WorkGraph,
                    source_id: WORKGRAPH_SOURCE_ID.into(),
                    artifact: None,
                }),
            }))
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PendingArgs {
    #[serde(default)]
    limit: Option<u32>,
    #[serde(default)]
    cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GetArgs {
    order_id: meerkat::WorkOrderId,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AcceptArgs {
    order_id: meerkat::WorkOrderId,
    expected_version: u64,
    input_key: meerkat::WorkAdmissionKey,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeclineArgs {
    order_id: meerkat::WorkOrderId,
    expected_version: u64,
    reason: meerkat::WorkOrderReason,
    input_key: meerkat::WorkAdmissionKey,
}

/// The typed request of a member's work order tool call; `None` for a call
/// of any other tool.
///
/// The arguments are read into the request's own members and nothing else:
/// an argument the request has no member for (a realm, a namespace, an
/// answer form, anything that would name who acts) is refused here as an
/// invalid argument, before anything is sent.
pub(crate) fn work_order_op_of_call(
    call: ToolCallView<'_>,
) -> Option<Result<MemberOperatorOp, ToolError>> {
    let contract = REMOTE_WORK_ORDER_TOOLS
        .iter()
        .find(|contract| contract.name() == call.name)?;
    let invalid =
        |error: serde_json::Error| ToolError::invalid_arguments(call.name, error.to_string());
    Some(match contract {
        WorkOrderToolContract::Pending => call
            .parse_args::<PendingArgs>()
            .map(|args| MemberOperatorOp::WorkOrderPending {
                limit: args.limit,
                cursor: args.cursor,
            })
            .map_err(invalid),
        WorkOrderToolContract::Get => call
            .parse_args::<GetArgs>()
            .map(|args| MemberOperatorOp::WorkOrderGet {
                order_id: args.order_id,
            })
            .map_err(invalid),
        WorkOrderToolContract::Accept => call
            .parse_args::<AcceptArgs>()
            .map(|args| MemberOperatorOp::WorkOrderAccept {
                order_id: args.order_id,
                expected_version: args.expected_version,
                input_key: args.input_key,
            })
            .map_err(invalid),
        WorkOrderToolContract::Decline => call
            .parse_args::<DeclineArgs>()
            .map(|args| MemberOperatorOp::WorkOrderDecline {
                order_id: args.order_id,
                expected_version: args.expected_version,
                reason: args.reason,
                input_key: args.input_key,
            })
            .map_err(invalid),
        // The list above holds no other tool.
        _ => Err(ToolError::not_found(call.name)),
    })
}

/// The local tool a work order request stands for, with the arguments the
/// request states and no others; `None` for a request of the operator
/// family.
///
/// The arguments name no realm and no namespace, so the order tools'
/// handler acts in the scope of the service it is given, and no answer
/// form, so a write answers its receipt and a list its short rows.
pub(crate) fn work_order_call_of_op(op: &MemberOperatorOp) -> Option<(&'static str, Value)> {
    match op {
        MemberOperatorOp::WorkOrderPending { limit, cursor } => {
            let mut arguments = serde_json::Map::new();
            if let Some(limit) = limit {
                arguments.insert("limit".to_string(), json!(limit));
            }
            if let Some(cursor) = cursor {
                arguments.insert("cursor".to_string(), json!(cursor));
            }
            Some((
                WorkOrderToolContract::Pending.name(),
                Value::Object(arguments),
            ))
        }
        MemberOperatorOp::WorkOrderGet { order_id } => Some((
            WorkOrderToolContract::Get.name(),
            json!({ "order_id": order_id }),
        )),
        MemberOperatorOp::WorkOrderAccept {
            order_id,
            expected_version,
            input_key,
        } => Some((
            WorkOrderToolContract::Accept.name(),
            json!({
                "order_id": order_id,
                "expected_version": expected_version,
                "input_key": input_key,
            }),
        )),
        MemberOperatorOp::WorkOrderDecline {
            order_id,
            expected_version,
            reason,
            input_key,
        } => Some((
            WorkOrderToolContract::Decline.name(),
            json!({
                "order_id": order_id,
                "expected_version": expected_version,
                "reason": reason,
                "input_key": input_key,
            }),
        )),
        MemberOperatorOp::SpawnMember(_)
        | MemberOperatorOp::SpawnManyMembers { .. }
        | MemberOperatorOp::RetireMember { .. }
        | MemberOperatorOp::ForceCancelMember { .. }
        | MemberOperatorOp::MemberStatus { .. }
        | MemberOperatorOp::WireMembers { .. }
        | MemberOperatorOp::UnwireMembers { .. }
        | MemberOperatorOp::ListMembers
        | MemberOperatorOp::MobListFlows
        | MemberOperatorOp::MobRunFlow { .. }
        | MemberOperatorOp::MobFlowStatus { .. }
        | MemberOperatorOp::MobCancelFlow { .. } => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn raw(value: Value) -> Box<serde_json::value::RawValue> {
        serde_json::value::RawValue::from_string(value.to_string()).expect("raw json")
    }

    fn op_of(name: &str, arguments: Value) -> Result<MemberOperatorOp, ToolError> {
        let arguments = raw(arguments);
        work_order_op_of_call(ToolCallView {
            id: "call-1",
            name,
            args: &arguments,
        })
        .expect("a work order tool")
    }

    /// The member is given exactly the four tools, under the local names,
    /// and each definition has the local definition's arguments minus the
    /// three the wire does not carry.
    #[test]
    fn the_remote_tools_are_the_local_four_without_the_arguments_not_carried() {
        let defs = remote_work_order_tool_defs();
        let names: Vec<&str> = defs.iter().map(|def| def.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "workgraph_order_accept",
                "workgraph_order_decline",
                "workgraph_order_get",
                "workgraph_order_pending",
            ]
        );
        let local = meerkat::work_order_tools_list();
        for def in &defs {
            let local_tool = local
                .iter()
                .find(|tool| tool["name"] == json!(def.name.as_str()))
                .expect("the local catalog holds the tool");
            let local_properties = local_tool["inputSchema"]["properties"]
                .as_object()
                .expect("local properties");
            let remote_properties = def.input_schema["properties"]
                .as_object()
                .expect("remote properties");
            for argument in ARGUMENTS_NOT_CARRIED {
                assert!(
                    !remote_properties.contains_key(argument),
                    "{} offers no `{argument}`",
                    def.name
                );
            }
            for (argument, schema) in local_properties {
                if ARGUMENTS_NOT_CARRIED.contains(&argument.as_str()) {
                    continue;
                }
                assert_eq!(
                    remote_properties.get(argument),
                    Some(schema),
                    "{} keeps the local `{argument}`",
                    def.name
                );
            }
            assert!(
                !def.description.contains("`answer"),
                "{} says nothing of an answer form: {}",
                def.name,
                def.description
            );
            assert!(
                def.provenance
                    .as_ref()
                    .is_some_and(|provenance| provenance.kind == ToolSourceKind::WorkGraph),
                "{} is a WorkGraph tool",
                def.name
            );
        }
    }

    /// The local catalog still says what the remote text takes out: were
    /// the local sentences reworded, the remote text would keep them.
    #[test]
    fn the_local_catalog_holds_the_sentences_the_remote_text_replaces() {
        for contract in [
            WorkOrderToolContract::Accept,
            WorkOrderToolContract::Decline,
        ] {
            assert!(contract.description().contains(LOCAL_WRITE_ANSWER));
            assert!(remote_description(contract).ends_with(REMOTE_WRITE_ANSWER));
        }
        assert!(
            WorkOrderToolContract::Pending
                .description()
                .contains(LOCAL_PENDING_ANSWER)
        );
        assert!(remote_description(WorkOrderToolContract::Pending).contains(REMOTE_PENDING_ANSWER));
    }

    /// A call maps to its request and the request maps back to the local
    /// tool with the same arguments.
    #[test]
    fn a_call_maps_to_its_request_and_back_to_the_local_call() {
        for (name, arguments) in [
            ("workgraph_order_pending", json!({})),
            (
                "workgraph_order_pending",
                json!({"limit": 5, "cursor": "cursor-1"}),
            ),
            ("workgraph_order_get", json!({"order_id": "order_0001"})),
            (
                "workgraph_order_accept",
                json!({"order_id": "order_0001", "expected_version": 2, "input_key": "accept-1"}),
            ),
            (
                "workgraph_order_decline",
                json!({
                    "order_id": "order_0001",
                    "expected_version": 2,
                    "reason": {"code": "unspecified", "note": "no capacity"},
                    "input_key": "decline-1",
                }),
            ),
        ] {
            let op = op_of(name, arguments.clone()).expect("the call maps");
            let (local_name, local_arguments) =
                work_order_call_of_op(&op).expect("a work order request");
            assert_eq!(local_name, name);
            assert_eq!(local_arguments, arguments, "{name}");
        }
    }

    /// An argument the request has no member for is refused before anything
    /// is sent: a realm, a namespace, an answer form, a party. Each of the
    /// four tools refuses it: a decline, whose request has the most
    /// members, as much as the reads.
    #[test]
    fn a_call_with_an_argument_the_request_does_not_have_is_refused() {
        for (name, arguments) in [
            ("workgraph_order_pending", json!({})),
            ("workgraph_order_get", json!({"order_id": "order_0001"})),
            (
                "workgraph_order_accept",
                json!({"order_id": "order_0001", "expected_version": 2, "input_key": "accept-1"}),
            ),
            (
                "workgraph_order_decline",
                json!({
                    "order_id": "order_0001",
                    "expected_version": 2,
                    "reason": {"code": "unspecified", "note": "no capacity"},
                    "input_key": "decline-1",
                }),
            ),
        ] {
            op_of(name, arguments.clone()).expect("the call maps without the foreign argument");
            for foreign in [
                "realm_id",
                "namespace",
                "answer",
                "actor",
                "acceptor",
                "seat",
            ] {
                let mut with_foreign = arguments.clone();
                with_foreign[foreign] = json!("stated");
                let error = op_of(name, with_foreign).expect_err("refused");
                assert!(
                    matches!(error, ToolError::InvalidArguments { .. }),
                    "{name} with `{foreign}`: {error:?}"
                );
            }
        }
    }

    /// The four tools alone do not match the work order guidance: that text
    /// is for a build that composes the eight tools it names, so the host
    /// of a placed member adds no guidance text for these four. The member
    /// has their descriptions.
    #[test]
    fn the_four_tools_alone_do_not_match_the_work_order_guidance() {
        let defs = remote_work_order_tool_defs();
        assert_eq!(defs.len(), 4);
        assert!(!meerkat::work_order_tools_composed(&defs));
        for def in &defs {
            assert!(
                !def.description.trim().is_empty(),
                "{} says how it is used",
                def.name
            );
        }
    }

    /// Every other tool is no work order tool of a placed member, the five
    /// other order tools and the item tools included.
    #[test]
    fn only_the_four_tools_are_work_order_tools_of_a_placed_member() {
        let empty = raw(json!({}));
        for name in [
            "workgraph_order_offer",
            "workgraph_order_withdraw",
            "workgraph_order_close",
            "workgraph_order_sever",
            "workgraph_order_list",
            "workgraph_create",
            "list_members",
        ] {
            assert!(
                work_order_op_of_call(ToolCallView {
                    id: "call-1",
                    name,
                    args: &empty,
                })
                .is_none(),
                "{name}"
            );
        }
        assert!(work_order_call_of_op(&MemberOperatorOp::ListMembers).is_none());
    }
}
