//! The member inbox read at the mob surface's door (`mob/member_inbox`).
//!
//! The door makes the read with no caller member and decides nothing about
//! sight: the mob's member tool audience is asked as for any call made by
//! no member of the mob.

use super::*;
use crate::member_inbox_wire::member_inbox_result;

const STEP: Duration = Duration::from_secs(10);
const ENDED_TAIL: usize = 16;

/// A host's audience that hides a kept member from a member that is not its
/// keeper, as [`HideKeptMembers`] does, and says that a call made by no
/// member of the mob is shown every member.
struct HostCallsSeeEveryMember;

impl meerkat_mob::MemberToolAudience for HostCallsSeeEveryMember {
    fn hides(
        &self,
        mob_id: &MobId,
        caller: Option<&AgentIdentity>,
        caller_labels: Option<&BTreeMap<String, String>>,
        target: &AgentIdentity,
        target_labels: Option<&BTreeMap<String, String>>,
    ) -> bool {
        caller.is_some()
            && meerkat_mob::MemberToolAudience::hides(
                &HideKeptMembers,
                mob_id,
                caller,
                caller_labels,
                target,
                target_labels,
            )
    }

    fn shows_every_member_to(
        &self,
        _mob_id: &MobId,
        caller: Option<&AgentIdentity>,
        _caller_labels: Option<&BTreeMap<String, String>>,
    ) -> bool {
        caller.is_none()
    }
}

/// A mob registered with a mob surface state, built with `audience` as its
/// member tool audience when one is given, with `members` seated: each with
/// the keeper its row's `kept_for` label names, if any.
async fn hosted_mob(
    mob_id: &str,
    audience: Option<Arc<dyn meerkat_mob::MemberToolAudience>>,
    members: &[(&str, Option<&str>)],
) -> (Arc<MobMcpState>, MobId) {
    let svc = Arc::new(MockSessionSvc::new());
    let state = Arc::new(
        MobMcpState::new(svc.clone(), meerkat_mob::MobControlPrincipal::Owner)
            .expect("construct runtime authority"),
    );
    let mut builder = MobBuilder::new(explicit_definition(mob_id), MobStorage::in_memory())
        .with_session_service(svc)
        .allow_ephemeral_sessions(true);
    if let Some(audience) = audience {
        builder = builder.with_member_tool_audience(audience);
    }
    let handle = tokio::time::timeout(STEP, builder.create())
        .await
        .expect("the create answers")
        .expect("create the mob");
    for (member, keeper) in members.iter().copied() {
        let spec = SpawnMemberSpec::new("worker", AgentIdentity::from(member))
            .with_runtime_mode(MobRuntimeMode::TurnDriven)
            .with_labels(kept_for_labels(keeper));
        tokio::time::timeout(STEP, handle.spawn_spec(spec))
            .await
            .expect("the spawn answers")
            .expect("spawn the member");
    }
    let id = handle.mob_id().clone();
    state.mob_insert_handle(id.clone(), handle).await;
    state.declare_mob_set_restored();
    (state, id)
}

/// The wire answer of the door's read of `member`.
async fn wire_answer(state: &MobMcpState, mob_id: &MobId, member: &str) -> serde_json::Value {
    let read = tokio::time::timeout(
        STEP,
        state.mob_member_inbox(mob_id, &AgentIdentity::from(member), ENDED_TAIL),
    )
    .await
    .expect("the read answers")
    .expect("the member is shown");
    serde_json::to_value(member_inbox_result(mob_id, &read).expect("the read has a wire form"))
        .expect("the answer serializes")
}

fn state_of<'a>(answer: &'a serde_json::Value, part: &str) -> &'a str {
    answer[part]["state"]
        .as_str()
        .unwrap_or_else(|| panic!("{part} names no state: {answer}"))
}

/// A member the audience hides from a call made by no member, and a member
/// the mob does not hold, are refused alike: the same error, differing in
/// nothing but the name that was asked, and nothing else is said of either.
/// A member the call is shown is answered.
#[tokio::test]
async fn a_hidden_member_and_an_absent_one_are_refused_alike() {
    let (state, mob_id) = hosted_mob(
        "inbox-door-hidden",
        Some(Arc::new(HideKeptMembers)),
        &[("desk", None), ("kept", Some("keeper"))],
    )
    .await;

    let refusal = |member: &'static str| {
        let state = Arc::clone(&state);
        let mob_id = mob_id.clone();
        async move {
            let error = tokio::time::timeout(
                STEP,
                state.mob_member_inbox(&mob_id, &AgentIdentity::from(member), ENDED_TAIL),
            )
            .await
            .expect("the read answers")
            .expect_err("the member is refused");
            assert!(
                matches!(&error, MobError::MemberNotFound(asked) if asked.as_str() == member),
                "{member}: {error:?}"
            );
            (
                format!("{error:?}").replace(member, "<asked>"),
                error.to_string().replace(member, "<asked>"),
            )
        }
    };
    let hidden = refusal("kept").await;
    let absent = refusal("nobody").await;
    assert_eq!(hidden, absent);

    // The contrast: the member beside it, which the call is shown.
    let shown = wire_answer(&state, &mob_id, "desk").await;
    assert_eq!(shown["agent_identity"], "desk");
}

/// Under a host audience that does not say the call is shown every member,
/// the door's answer says that it may be incomplete and withholds what the
/// read withholds from such a caller; it holds the wire's members and no
/// total. A mob without an audience answers complete, with nothing hidden.
#[tokio::test]
async fn the_door_says_may_be_incomplete_under_an_audience_and_complete_without_one() {
    const MEMBERS: [&str; 9] = [
        "agent_identity",
        "completeness",
        "delivered",
        "ended",
        "mob_id",
        "queued",
        "running",
        "senders",
        "waiting",
    ];
    let members_of = |answer: &serde_json::Value| -> Vec<String> {
        let mut members: Vec<String> = answer
            .as_object()
            .expect("the answer is an object")
            .keys()
            .cloned()
            .collect();
        members.sort();
        members
    };

    let (guarded, guarded_id) = hosted_mob(
        "inbox-door-guarded",
        Some(Arc::new(HideKeptMembers)),
        &[("desk", None), ("kept", Some("keeper"))],
    )
    .await;
    let answer = wire_answer(&guarded, &guarded_id, "desk").await;
    assert_eq!(members_of(&answer), MEMBERS);
    assert_eq!(answer["mob_id"], guarded_id.as_str());
    assert_eq!(answer["completeness"], "may_be_incomplete");
    assert_eq!(answer["delivered"], serde_json::json!({"state": "hidden"}));
    assert_eq!(answer["ended"], serde_json::json!({"state": "hidden"}));
    for part in ["queued", "waiting", "running"] {
        assert_ne!(state_of(&answer, part), "hidden", "{answer}");
    }
    let text = answer.to_string();
    assert!(
        !text.contains("\"kept\"") && !text.contains("keeper"),
        "nothing of the hidden member is in the answer: {text}"
    );

    let (open, open_id) = hosted_mob("inbox-door-open", None, &[("desk", None)]).await;
    let answer = wire_answer(&open, &open_id, "desk").await;
    assert_eq!(members_of(&answer), MEMBERS);
    assert_eq!(answer["completeness"], "complete");
    for part in ["queued", "waiting", "running", "delivered", "ended"] {
        let state = state_of(&answer, part);
        assert!(
            state == "observed" || state == "not_observed",
            "{part} is observed or not read, never hidden, for a complete read: {answer}"
        );
        if state == "not_observed" {
            assert!(answer[part]["cause"].is_string(), "{answer}");
            assert!(answer[part].get("value").is_none(), "{answer}");
        }
    }
}

/// The door itself gives nobody a wider sight: a host whose operator is to
/// be shown every member says so through its audience, and the door's
/// answer then says complete and shows the member the audience hides from
/// other members.
#[tokio::test]
async fn a_host_that_shows_its_own_calls_every_member_says_so_through_its_audience() {
    let (state, mob_id) = hosted_mob(
        "inbox-door-host",
        Some(Arc::new(HostCallsSeeEveryMember)),
        &[("desk", None), ("kept", Some("keeper"))],
    )
    .await;
    let desk = wire_answer(&state, &mob_id, "desk").await;
    assert_eq!(desk["completeness"], "complete");
    for part in ["delivered", "ended"] {
        assert_ne!(state_of(&desk, part), "hidden", "{desk}");
    }
    let kept = wire_answer(&state, &mob_id, "kept").await;
    assert_eq!(kept["agent_identity"], "kept");
    assert_eq!(kept["completeness"], "complete");
}
