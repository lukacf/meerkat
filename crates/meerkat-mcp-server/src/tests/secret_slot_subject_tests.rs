//! A session's named secret slots are granted by its host by who the session
//! is. The run tool creates a session: its input names no slot, no realm for
//! the session, no member binding and no id for the session it creates, so a
//! caller of this surface cannot supply one.

use super::super::MeerkatRunInput;

#[test]
fn the_run_tool_input_names_no_slot_realm_member_binding_or_session() {
    let schema =
        serde_json::to_value(schemars::schema_for!(MeerkatRunInput)).expect("the input's schema");
    let properties = schema["properties"]
        .as_object()
        .expect("the run tool's input is an object with named members");
    assert!(
        properties.contains_key("prompt"),
        "the row reads the run tool's own input"
    );
    for member in [
        "shell_secret_slots",
        "secret_slots",
        "realm_id",
        "mob_member_binding",
        "session_id",
    ] {
        assert!(
            !properties.contains_key(member),
            "the run tool's input has a member `{member}`"
        );
    }
}
