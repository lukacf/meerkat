//! Wire rows for the work order requests of a member placed on another
//! host, and for the member of the portable spec that gives it the tools.
//!
//! Every row speaks the wire form itself (JSON), so the same rows read a
//! build that does not know the four requests and one that does.

#![allow(clippy::expect_used, clippy::panic)]

use meerkat_contracts::wire::{MemberOperatorOp, PortableMemberSpec, portable_member_spec_digest};
use serde_json::{Value, json};

/// The four requests, each in the smallest and the fullest form it has.
fn work_order_requests() -> Vec<Value> {
    vec![
        json!({"op": "work_order_pending"}),
        json!({"op": "work_order_pending", "limit": 20, "cursor": "cursor-1"}),
        json!({"op": "work_order_get", "order_id": "order_0001"}),
        json!({
            "op": "work_order_accept",
            "order_id": "order_0001",
            "expected_version": 3,
            "input_key": "accept-1",
        }),
        json!({
            "op": "work_order_decline",
            "order_id": "order_0001",
            "expected_version": 3,
            "reason": {"code": "unspecified", "note": "no capacity this week"},
            "input_key": "decline-1",
        }),
    ]
}

fn decoded(wire: &Value) -> MemberOperatorOp {
    serde_json::from_value(wire.clone())
        .unwrap_or_else(|error| panic!("the request {wire} decodes: {error}"))
}

/// A spec that asks for nothing beyond its required members.
fn plain_spec() -> Value {
    json!({
        "mob_id": "mob-1",
        "profile_name": "worker",
        "agent_identity": "worker-1",
        "profile": {"model": "claude-opus-4-8", "provider": "anthropic"},
        "definition_extract": {},
        "overlay": {
            "system_prompt": {"prompt": "disable"},
            "runtime_mode": "turn_driven",
        },
    })
}

fn spec_with_overlay_member(name: &str, value: Value) -> Value {
    let mut spec = plain_spec();
    spec["overlay"][name] = value;
    spec
}

/// Each of the four requests decodes from its wire form and is written back
/// as exactly that form: the optional members of a page are left out when
/// they are not stated.
#[test]
fn the_four_work_order_requests_keep_their_wire_form() {
    for wire in work_order_requests() {
        let op = decoded(&wire);
        assert_eq!(
            serde_json::to_value(&op).expect("the request encodes"),
            wire,
            "a work order request is written back as it was read"
        );
    }
}

/// A request names an order, the version read, the member's own key, a
/// decline's reason and a page. It has no member for a realm, a namespace,
/// an acting party, an acceptor, a seat, a host or an answer form, and one
/// that carries any of them is refused whole.
#[test]
fn a_work_order_request_with_a_member_it_does_not_have_is_refused() {
    for wire in work_order_requests() {
        // The control: the request as it stands is read.
        decoded(&wire);
        for foreign in [
            "realm_id",
            "namespace",
            "actor",
            "acceptor",
            "seat",
            "host",
            "host_id",
            "member_id",
            "agent_identity",
            "answer",
        ] {
            let mut with_foreign = wire.clone();
            with_foreign[foreign] = json!("stated-by-the-caller");
            assert!(
                serde_json::from_value::<MemberOperatorOp>(with_foreign).is_err(),
                "{wire} with `{foreign}` is refused at decode"
            );
        }
    }
}

/// An accept and a decline need the order, the version and the key; a
/// decline needs its reason as well. An id or a key that is not canonical
/// text is refused at decode, before any host reads it.
#[test]
fn a_work_order_request_without_a_required_member_or_with_bad_text_is_refused() {
    let accept = json!({
        "op": "work_order_accept",
        "order_id": "order_0001",
        "expected_version": 3,
        "input_key": "accept-1",
    });
    decoded(&accept);
    for required in ["order_id", "expected_version", "input_key"] {
        let mut missing = accept.clone();
        missing
            .as_object_mut()
            .expect("the request is an object")
            .remove(required);
        assert!(
            serde_json::from_value::<MemberOperatorOp>(missing).is_err(),
            "an accept without `{required}` is refused"
        );
    }
    let decline_without_reason = json!({
        "op": "work_order_decline",
        "order_id": "order_0001",
        "expected_version": 3,
        "input_key": "decline-1",
    });
    assert!(
        serde_json::from_value::<MemberOperatorOp>(decline_without_reason).is_err(),
        "a decline without its reason is refused"
    );
    for (member, bad) in [
        ("order_id", ""),
        ("input_key", ""),
        ("input_key", " padded "),
    ] {
        let mut with_bad_text = accept.clone();
        with_bad_text[member] = json!(bad);
        assert!(
            serde_json::from_value::<MemberOperatorOp>(with_bad_text).is_err(),
            "an accept whose `{member}` is {bad:?} is refused"
        );
    }
}

/// The spec states the work order tools only where its controlling host
/// gave them: `overlay.work_orders` is read as true, written back as true,
/// and a stated false is read and then left out.
#[test]
fn a_spec_overlay_states_the_work_order_tools_only_when_given() {
    let given: PortableMemberSpec =
        serde_json::from_value(spec_with_overlay_member("work_orders", json!(true)))
            .expect("a spec that gives the work order tools decodes");
    let written = serde_json::to_value(&given).expect("the spec encodes");
    assert_eq!(
        written["overlay"]["work_orders"],
        json!(true),
        "the given tools are written back"
    );

    let stated_false: PortableMemberSpec =
        serde_json::from_value(spec_with_overlay_member("work_orders", json!(false)))
            .expect("a spec that states false decodes");
    let written = serde_json::to_value(&stated_false).expect("the spec encodes");
    assert!(
        written["overlay"].get("work_orders").is_none(),
        "a spec without the tools has no such member: {written}"
    );
}

/// A spec that asks for nothing is the spec it was before the member
/// existed: the same members, the same canonical digest whether or not a
/// false is stated, and another digest once the tools are given.
#[test]
fn a_spec_that_asks_for_nothing_keeps_its_members_and_its_digest() {
    let plain: PortableMemberSpec =
        serde_json::from_value(plain_spec()).expect("the plain spec decodes");
    let written = serde_json::to_value(&plain).expect("the spec encodes");
    assert!(
        written["overlay"].get("work_orders").is_none(),
        "a spec that asks for nothing writes no work order member: {written}"
    );
    let plain_digest = portable_member_spec_digest(&plain).expect("the plain spec's digest");

    let stated_false: PortableMemberSpec =
        serde_json::from_value(spec_with_overlay_member("work_orders", json!(false)))
            .expect("a spec that states false decodes");
    assert_eq!(
        portable_member_spec_digest(&stated_false).expect("the digest"),
        plain_digest,
        "a stated false is the plain spec"
    );

    let given: PortableMemberSpec =
        serde_json::from_value(spec_with_overlay_member("work_orders", json!(true)))
            .expect("a spec that gives the work order tools decodes");
    assert_ne!(
        portable_member_spec_digest(&given).expect("the digest"),
        plain_digest,
        "the given tools are covered by the digest"
    );
}

/// A member of the overlay that no build knows is refused, as before: the
/// new member did not open the overlay to unknown keys.
#[test]
fn a_spec_overlay_still_refuses_a_member_it_does_not_know() {
    serde_json::from_value::<PortableMemberSpec>(plain_spec())
        .expect("the control: the plain spec decodes");
    assert!(
        serde_json::from_value::<PortableMemberSpec>(spec_with_overlay_member(
            "work_order_tools",
            json!(true)
        ))
        .is_err(),
        "an unknown overlay member is refused"
    );
}

/// The definition's key in both wire forms of a profile's tool config: a
/// config that does not state it writes no member, so a profile sent to a
/// release without the key is the profile that release always took; a config
/// that states it writes it and reads it back; and an absent member reads as
/// off.
#[test]
fn a_profile_tool_config_writes_the_placed_work_orders_key_only_when_set() {
    use meerkat_contracts::wire::{MobToolConfigInput, WireMobToolConfig};

    let plain = serde_json::to_value(MobToolConfigInput::default()).expect("the input encodes");
    assert!(plain.get("placed_work_orders").is_none(), "{plain}");
    let set = serde_json::to_value(MobToolConfigInput {
        placed_work_orders: true,
        ..MobToolConfigInput::default()
    })
    .expect("the input encodes");
    assert_eq!(set["placed_work_orders"], json!(true), "{set}");
    let read: MobToolConfigInput = serde_json::from_value(set).expect("the input decodes");
    assert!(read.placed_work_orders);
    let absent: MobToolConfigInput = serde_json::from_value(plain).expect("the input decodes");
    assert!(!absent.placed_work_orders);

    let plain = serde_json::to_value(WireMobToolConfig::default()).expect("the config encodes");
    assert!(plain.get("placed_work_orders").is_none(), "{plain}");
    let set = serde_json::to_value(WireMobToolConfig {
        placed_work_orders: true,
        ..WireMobToolConfig::default()
    })
    .expect("the config encodes");
    assert_eq!(set["placed_work_orders"], json!(true), "{set}");
    let read: WireMobToolConfig = serde_json::from_value(set).expect("the config decodes");
    assert!(read.placed_work_orders);
    let absent: WireMobToolConfig = serde_json::from_value(plain).expect("the config decodes");
    assert!(!absent.placed_work_orders);
}
