//! Agent lifecycle, conversations and pending operator work.
use super::*;

fn member() -> Value {
    text(
        "Use identity from meta_list_agents or agent_identity from meta_list_members. Encoded roster keys (mk--) are reserved.",
    )
}

fn spec(edit: bool) -> Value {
    let mut fields = json!({
        "display_name":string(), "profile":string(), "instructions":strings(),
        "labels":{"type":"object","additionalProperties":string()},
        "presentation_group":string(), "context":{"description":"JSON context from the host's profile."},
        "addressability":choices(&["addressable","internal_only"]), "runtime_mode_override":choices(&["turn_driven","autonomous_host"]),
        "tool_overrides":{"type":"object","description":"Replace the overrides as a whole. Use only changes allowed by meta_agent_tools.",
            "properties":{"families":{"type":"object","additionalProperties":string()},"tools":strings()},
            "additionalProperties":false},
    });
    if edit {
        fields["labels_remove"] = strings();
        fields["clear_presentation_group"] = boolean();
        fields["model"] = text(
            "An ID from this agent's model_choices in meta_get_agent. Omit profile and clear_model.",
        );
        fields["clear_model"] = json!({"type":"boolean", "description":"Set true to follow the profile model again. Omit profile and model."});
        object(fields, &[])
    } else {
        fields["name"] = text("Unique durable name in this team.");
        fields["model"] = text(
            "Optional model ID from this profile's model_choices in meta_agent_directory. Omit for the profile default.",
        );
        fields["first_message"] = text("Optional kickoff. Requires messages_send.");
        fields["peers"] = strings();
        object(fields, &["name", "profile"])
    }
}

pub(super) fn tools() -> Vec<DoorTool> {
    let reference = json!({
        "request_id":request_id(), "name":string(),
        "expected_spec_digest":text("Copy spec_digest from meta_get_agent. Re-read if the spec changed."),
    });
    let agents = json!({"type":"array","minItems":1,"maxItems":256,"items":spec(false)});
    let loaded = json!({
        "type":"boolean",
        "description":"Set true with mob_id to refuse the operation if the team is asleep instead of waking it."
    });
    let mut update = reference.clone();
    update["only_if_loaded"] = loaded.clone();
    update["set"] = spec(true);
    update["peers_add"] = strings();
    update["peers_remove"] = strings();
    let mut plan = update.clone();
    plan["change"] = choices(&[
        "create",
        "update",
        "archive",
        "unarchive",
        "remove",
        "adopt",
    ]);
    plan["agents"] = agents.clone();
    let mut tools = vec![
        entry(
            "meta_list_teams",
            "meta/mobs/list",
            &[AgentsRead],
            "List teams this gateway serves to you. Use the team's mob_id on other tools.",
            json!({}),
            &[],
        ),
        entry(
            "meta_team_status",
            "meta/mobs/standing",
            &[AgentsRead],
            "Read whether a team is busy, idle or has unknown standing.",
            json!({"mob_id":string()}),
            &["mob_id"],
        ),
        entry(
            "meta_list_members",
            "meta/list_members",
            &[AgentsRead],
            "Browse members of a team by name or label. Use next_cursor as cursor.",
            json!({}),
            &[],
        ),
        entry(
            "meta_get_member",
            "meta/get_member",
            &[AgentsRead],
            "Read a visible member of a team by ID.",
            json!({"member_id":member()}),
            &["member_id"],
        ),
        entry(
            "meta_find_members",
            "meta/find_members",
            &[AgentsRead],
            "Find visible members with an exact label value.",
            json!({"label_key":string(),"label_value":string()}),
            &["label_key", "label_value"],
        ),
        entry(
            "meta_get_attachment",
            "meta/blob/get",
            &[ConversationsRead],
            "Download an image from a visible timeline frame. Pass next_offset as offset and concatenate base64 data until next_offset is null.",
            json!({"identity":identity_argument(),"frame_cursor":text("The cursor of the frame containing the image."),"blob_id":string(),"offset":{"type":"integer","minimum":0,"multipleOf":4}}),
            &["identity", "frame_cursor", "blob_id"],
        ),
        entry(
            "meta_upload_image",
            "meta/blob/upload",
            &[MessagesSend],
            "Store an image for a message. Send base64 bytes without a data URL prefix. Include the returned content_block unchanged in meta_send_message on this team.",
            json!({"media_type":choices(&["image/png","image/jpeg","image/gif","image/webp"]),"data":string()}),
            &["media_type", "data"],
        ),
        entry(
            "meta_agent_directory",
            "meta/identity/directory",
            &[AgentsRead],
            "Search profiles and allowed peers for agent creation. Pass next as after.",
            json!({"query":string(),"after":string()}),
            &[],
        ),
        entry(
            "meta_list_managed_agents",
            "meta/identity/list",
            &[AgentsRead],
            "Page through long-term agents by name. Optionally include archived agents. Continue with next as after.",
            json!({"profile":string(),"include_archived":boolean(),"after":string()}),
            &[],
        ),
        entry(
            "meta_get_agent",
            "meta/identity/get",
            &[AgentsRead],
            "Read a long-term agent's current spec, readiness, provenance and spec digest by name.",
            json!({"name":string(),"only_if_loaded":loaded}),
            &["name"],
        ),
        entry(
            "meta_agent_tools",
            "meta/identity/tools",
            &[AgentsRead],
            "Read an agent's or profile's available and active tools, grants and switches. Give name or profile.",
            json!({"name":string(),"profile":string(),"only_if_loaded":loaded}),
            &[],
        ),
        entry(
            "meta_agent_operation",
            "meta/identity/operation",
            &[AgentsRead],
            "Check a change, including pending decisions. Give operation_id or your request_id.",
            json!({"operation_id":string(),"request_id":string()}),
            &[],
        ),
        entry(
            "meta_plan_agent_change",
            "meta/identity/plan",
            &[AgentsRead],
            "Preview a proposed change and its policy outcome without committing it. Supply a preview request_id and change alongside the operation's fields.",
            plan,
            &["change", "request_id"],
        ),
        entry(
            "meta_create_agents",
            "meta/identity/create",
            &[AgentsManage],
            "Create one or more long-term agents atomically. Use meta_agent_directory first. A pending outcome requires follow-up with meta_agent_operation.",
            json!({"request_id":request_id(),"agents":agents}),
            &["request_id", "agents"],
        ),
        entry(
            "meta_update_agent",
            "meta/identity/update",
            &[AgentsManage],
            "Edit a long-term agent against the spec digest you read. Peer changes also need topology_write.",
            update,
            &["request_id", "name", "expected_spec_digest"],
        ),
        entry(
            "meta_withdraw_agent_change",
            "meta/identity/withdraw",
            &[AgentsManage],
            "Withdraw a pending agent change. Give either the operation_id or your original request_id.",
            json!({"operation_id":string(),"request_id":request_id()}),
            &[],
        ),
        entry(
            "meta_hold_agent_changes",
            "meta/identity/changes_hold",
            &[AgentsManage],
            "Hold or release agent configuration changes for this team.",
            json!({"held":boolean(),"reason":string()}),
            &["held"],
        ),
        entry(
            "meta_reload_agent",
            "meta/reload_member",
            &[AgentsManage],
            "Reload the member's registration on the same session.",
            json!({"member_id":member()}),
            &["member_id"],
        ),
        entry(
            "meta_agent_health",
            "meta/member_health",
            &[AgentsRead],
            "Check one member's materialization, delivery and actor health.",
            json!({"member_id":member()}),
            &["member_id"],
        ),
        entry(
            "meta_agent_inbox",
            "meta/member_inbox",
            &[ConversationsRead],
            "Inspect running, waiting, queued, delivered and ended rows, then sender totals. They share one page limit. Follow next_cursor. Browser drafts are local.",
            json!({"identity":identity_argument(),"member_mob_id":string()}),
            &["identity"],
        ),
        entry(
            "meta_recover_send",
            "meta/console/recover_send",
            &[MessagesSend],
            "Recover the acceptance of your MCP send by its original idempotency key. Does not send again.",
            json!({"identity":identity_argument(),"idempotency_key":string()}),
            &["identity", "idempotency_key"],
        ),
        entry(
            "meta_stop_run",
            "meta/stop_member_run",
            &[MessagesSend],
            "Stop one active run by its exact ID. A stale ID returns not_current and leaves any newer run alone.",
            json!({"member_id":member(),"run_id":text("UUID from a run_started frame in meta_read_timeline."),"reason":string()}),
            &["member_id", "run_id", "reason"],
        ),
        entry(
            "meta_fork_conversation",
            "meta/fork_member",
            &[AgentsManage, ConversationsRead],
            "Open a durable side chat from an idle member's committed conversation. The original conversation stays intact.",
            json!({"source_member_id":member(),"agent_identity":text("New side chat name."),"display_name":string()}),
            &["source_member_id", "agent_identity"],
        ),
        entry(
            "meta_list_attention",
            "meta/console/attention",
            &[ConversationsRead],
            "Read replies and attention items addressed to you.",
            json!({}),
            &[],
        ),
        entry(
            "meta_dismiss_attention",
            "meta/console/attention/dismiss",
            &[MessagesSend],
            "Dismiss one of your attention items.",
            json!({"item_id":string()}),
            &["item_id"],
        ),
    ];
    for (name, method, description) in [
        (
            "meta_archive_agent",
            "meta/identity/archive",
            "Archive a long-term agent, preserving its name.",
        ),
        (
            "meta_unarchive_agent",
            "meta/identity/unarchive",
            "Restore an archived agent.",
        ),
        (
            "meta_remove_agent",
            "meta/identity/remove",
            "Permanently retire a long-term agent's name.",
        ),
        (
            "meta_adopt_agent",
            "meta/identity/adopt",
            "Move a configured agent to runtime management.",
        ),
    ] {
        tools.push(entry(
            name,
            method,
            &[AgentsManage],
            description,
            reference.clone(),
            &["request_id", "name", "expected_spec_digest"],
        ));
    }
    for (name, method, permission, description) in [
        (
            "meta_retire_agent",
            "meta/retire",
            &[AgentsManage][..],
            "Retire a live agent or close a side chat.",
        ),
        (
            "meta_reset_agent",
            "meta/reset",
            &[AgentsManage][..],
            "Start a fresh session, ending any running and queued inputs.",
        ),
        (
            "meta_respawn_agent",
            "meta/respawn",
            &[AgentsManage][..],
            "Replace a member on the same session at a new generation.",
        ),
        (
            "meta_warm_agent",
            "meta/identity/warm",
            &[AgentsManage][..],
            "Wake an agent without sending a message.",
        ),
        (
            "meta_resolved_tools",
            "meta/identity/resolved_tools",
            &[AgentsRead][..],
            "Read tool resolution for this agent without waking a sleeping team.",
        ),
        (
            "meta_routing_status",
            "meta/identity/routing_status",
            &[TopologyRead][..],
            "Inspect an agent's current delivery routing without waking a sleeping team.",
        ),
    ] {
        tools.push(entry(
            name,
            method,
            permission,
            description,
            json!({"identity":identity_argument()}),
            &["identity"],
        ));
    }
    tools
}
