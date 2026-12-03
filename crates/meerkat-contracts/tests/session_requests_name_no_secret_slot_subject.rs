//! A session's named secret slots are granted by its host by who the session
//! is: its realm and its id, both stamped by the host.
//!
//! These rows hold the wire side of that: no request that builds a session
//! carries a member for a slot, for the session's realm, for a member binding
//! or for the id of the session it creates, so a caller of a surface cannot
//! supply one. (The realm a caller may name in `auth_binding` selects a
//! provider credential, not the session's realm.)

#![allow(clippy::expect_used, clippy::panic)]

use meerkat_contracts::wire::{CoreCreateParams, MobSpawnParams, RestCreateSessionRequest};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// What a caller might send to name its own slots or to pose as another
/// subject.
fn foreign_members() -> Vec<(&'static str, Value)> {
    vec![
        ("shell_secret_slots", json!(["ROW_SLOT"])),
        ("secret_slots", json!(["ROW_SLOT"])),
        ("realm_id", json!("another-realm")),
        (
            "mob_member_binding",
            json!({"mob_id": "home", "role": "payments", "member": "payments-1"}),
        ),
        ("session_id", json!("0192f5c4-7a3e-7d21-9b0e-4c1d2e3f4a5b")),
    ]
}

/// `request` is one the type reads; with each foreign member added the type
/// either refuses it or reads the same request and holds nothing of the
/// member.
#[track_caller]
fn assert_carries_no_subject<T: Serialize + DeserializeOwned>(name: &str, request: &Value) {
    let plain = serde_json::from_value::<T>(request.clone())
        .unwrap_or_else(|error| panic!("{name} reads the row's plain request: {error}"));
    let plain = serde_json::to_value(plain).expect("the request serializes");
    for (member, value) in foreign_members() {
        assert!(
            plain.get(member).is_none(),
            "{name} itself has a member `{member}`"
        );
        let mut sent = request.clone();
        sent.as_object_mut()
            .expect("the row's request is an object")
            .insert(member.to_owned(), value);
        if let Ok(read) = serde_json::from_value::<T>(sent) {
            assert_eq!(
                serde_json::to_value(read).expect("the request serializes"),
                plain,
                "{name} holds something of the caller's `{member}`"
            );
        }
    }
}

#[test]
fn the_rpc_session_create_request_names_no_slot_realm_member_or_session() {
    assert_carries_no_subject::<CoreCreateParams>("session/create", &json!({"prompt": "row"}));
}

#[test]
fn the_rest_session_create_request_names_no_slot_realm_member_or_session() {
    assert_carries_no_subject::<RestCreateSessionRequest>(
        "POST /sessions",
        &json!({"prompt": "row"}),
    );
}

#[test]
fn the_mob_spawn_request_names_no_slot_realm_member_binding_or_session() {
    let request = json!({"mob_id": "home", "profile": "worker", "agent_identity": "worker-1"});
    assert_carries_no_subject::<MobSpawnParams>("mob/spawn", &request);
    // This request refuses what it does not know, so each foreign member is
    // refused outright.
    for (member, value) in foreign_members() {
        let mut sent = request.clone();
        sent.as_object_mut()
            .expect("the row's request is an object")
            .insert(member.to_owned(), value);
        assert!(
            serde_json::from_value::<MobSpawnParams>(sent).is_err(),
            "mob/spawn read a request with `{member}`"
        );
    }
}
