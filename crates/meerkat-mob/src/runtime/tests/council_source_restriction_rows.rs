//! Where a council source restriction (`council outside <mob> ...` in a
//! profile's `tools.deny`) is kept when a member of its profile is spawned:
//! in the definition only.

use super::*;

const RESTRICTION: &str = "council outside syn-a syn-b";

/// `sample_definition` whose `worker` profile denies `shell` and holds a
/// council source restriction.
fn restricted_definition(label: &str) -> MobDefinition {
    let mut definition = with_unique_mob_id(sample_definition(), label);
    definition
        .profiles
        .get_mut(&ProfileName::from("worker"))
        .and_then(|binding| binding.as_inline_mut())
        .expect("the worker profile is inline")
        .tools
        .deny = vec!["shell".to_string(), RESTRICTION.to_string()];
    definition
}

/// A member whose spawn makes its record keep a profile of its own (a tool
/// category override does) is recorded without the restriction, in its
/// roster entry and in the spawn event the log holds: the restriction stays
/// in the role's definition profile, where each council reads it, and no
/// copy outlives a definition update that drops it. The profile a fork of
/// a member of the role would run on holds the plain `council` deny in its
/// place, whether the member is recorded with a profile of its own or not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_members_record_holds_no_council_source_restriction() {
    let (handle, _service) = create_test_mob(restricted_definition("council-record")).await;
    let member = AgentIdentity::from("desk-north");
    let mut spec = SpawnMemberSpec::new("worker", member.clone());
    spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    spec.tool_category_overrides.shell = ToolCategoryOverride::Disable;
    handle.spawn_spec(spec).await.expect("the member spawns");

    let declared = handle
        .definition()
        .profiles
        .get(&ProfileName::from("worker"))
        .and_then(crate::profile::ProfileBinding::as_inline)
        .expect("the worker profile is inline")
        .tools
        .deny
        .clone();
    assert_eq!(declared, ["shell", RESTRICTION], "the definition holds it");

    let recorded = handle
        .roster()
        .await
        .get(&member)
        .expect("the member's roster entry")
        .effective_profile_override
        .clone()
        .expect("the override makes the record keep a profile");
    assert_eq!(
        recorded.tools.deny,
        ["shell"],
        "the roster entry's profile holds the tool names only"
    );

    let spawned: Vec<Vec<String>> = handle
        .events()
        .replay_all()
        .await
        .expect("the log is read")
        .into_iter()
        .filter_map(|event| match event.kind {
            MobEventKind::MemberSpawned(spawned) if spawned.agent_identity == member => Some(
                spawned
                    .effective_profile_override
                    .expect("the spawn event keeps the profile")
                    .tools
                    .deny,
            ),
            _ => None,
        })
        .collect();
    assert_eq!(
        spawned,
        [vec!["shell".to_string()]],
        "the spawn event's profile holds the tool names only"
    );

    assert_eq!(
        handle
            .effective_member_profile(&member)
            .await
            .expect("the profile a fork would run on")
            .tools
            .deny,
        ["shell", "council"],
        "a fork of a member recorded without the restriction runs on the plain council deny"
    );
    let plain = AgentIdentity::from("desk-south");
    let mut spec = SpawnMemberSpec::new("worker", plain.clone());
    spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    handle.spawn_spec(spec).await.expect("the member spawns");
    assert_eq!(
        handle
            .effective_member_profile(&plain)
            .await
            .expect("the profile a fork would run on")
            .tools
            .deny,
        ["shell", "council"],
        "a fork of a member on the role's own profile runs on the plain council deny"
    );
}
