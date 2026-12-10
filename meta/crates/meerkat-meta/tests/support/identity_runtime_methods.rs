//! The hand-kept list of the Meta RPC methods that need an identity runtime.
//!
//! # Why this file exists
//!
//! Two test targets read one list. `e2e_sdk_wire` walks it on a dispatch
//! that is handed no identity context and checks each method's answer.
//! `operator_instructions` compares it with what `meta/capabilities` lists
//! with and without an identity context, so a method `meta/capabilities`
//! starts or stops listing only with an identity context turns that row red
//! until this list says the same. Neither row sees a method whose own step
//! needs the identity context and which `meta/capabilities` does not list
//! that way: such a method is added to its capabilities block, to this list
//! and to the page by hand.
//!
//! The RPC reference names the same methods by hand, in the section
//! "Methods that need an identity runtime" of `meta/docs/api/rpc.mdx`. No
//! row reads that page: a change of this list is a change of that section
//! too.

/// The methods `meta/capabilities` lists only for a mob that has an identity
/// context. Without one each of them answers `-32601` with the message
/// `identity-first runtime not configured`.
pub const IDENTITY_RUNTIME_METHODS: &[&str] = &[
    "meta/send",
    "meta/send_status",
    "meta/input_facts",
    "meta/interact",
    "meta/dispatch",
    "meta/recover_delivery",
    "meta/registered_spec",
    "meta/subscribe",
    "meta/turn_result",
    "meta/wait_for_turn",
    "meta/wait_for_completion",
    "meta/completion_cursor",
    "meta/status_identity",
    "meta/inspect_identity",
    "meta/respawn",
    "meta/retire",
    "meta/reset",
    "meta/delete_identity",
    "meta/reconcile_identity",
    "meta/identity/warm",
    "meta/identity/launch_preview",
    "meta/status_identity_bootstrap",
    "meta/wait_identity_bootstrap",
    "meta/set_instruction",
    "meta/revoke_instruction",
    "meta/instruction_status",
    "meta/member_activate_instruction",
    "meta/member_instruction_activations",
    "meta/compact_member",
    "meta/bound_member_transcript",
    "meta/prune_member_system_rows",
];
