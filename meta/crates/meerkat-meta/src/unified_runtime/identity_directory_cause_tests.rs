//! What the directory read says of a profile the host's rules refuse the
//! caller, and of who the caller is for those rules.
//!
//! A profile's entry that is `not_allowed` carries a `cause`: `no_rule`
//! where no rule governs a create of an agent of the profile by the caller
//! and the default outcome denies, `rule_denies` where a rule that governs
//! it denies, `approval_unavailable` where the outcome that answers it, a
//! rule's or the default's, asks for a person and nobody can be named, and
//! `no_policy` on a launch that attached no identity policy. The page
//! carries `requester`: the caller's kind as the rules read it and, for
//! the host, its surface.
//!
//! Where a rule governs a create of certain agents only (it lists their
//! names, or selects them by an authority label), a profile's entry is the
//! most generous answer the rules give a create of any agent they tell
//! apart: allowed, else a decision, else refused. Each such agent is judged
//! as its create is, by the strictest rule that governs it, and the create
//! still judges the name it is given. What the rules give a create is read
//! from the plan of that create, which holds nothing and writes nothing.
//!
//! The rows ask the family as the stdio host asks it, as an agent of the
//! mob asks it, and through the Console's door under a sign-in that names
//! shared accounts and under one that names persons. Each reads the JSON
//! answer.

use serde_json::{Value, json};

use super::*;
use crate::identity_creation::{ChangeRequester, IdentityCreationPolicy, IdentityFamilyOptions};

/// The policy whose approval rules are `rules` and that rules nothing else:
/// what no rule governs gets the default outcome, which denies.
fn policy_of(rules: Value) -> Arc<IdentityCreationPolicy> {
    Arc::new(
        IdentityCreationPolicy::parse(&json!({
            "enabled": true,
            "approval": {"rules": rules},
        }))
        .expect("the policy parses")
        .expect("the policy is enabled"),
    )
}

/// A rule for a create of an agent of the profile `worker` by `requester`,
/// with `outcome`.
fn creates_workers(requester: Value, outcome: Value) -> Value {
    json!({
        "change": ["create"],
        "requester": requester,
        "target": {"profile": ["worker"]},
        "outcome": outcome,
    })
}

/// [`policy_of`], with the authority field `clearance` declared: a rule can
/// select the agents it governs by it, and a create can set it.
fn policy_with_clearance(rules: Value) -> Arc<IdentityCreationPolicy> {
    Arc::new(
        IdentityCreationPolicy::parse(&json!({
            "enabled": true,
            "reserved_keys": {"labels": ["clearance"]},
            "authority_fields": {"clearance": {"values": ["basic", "elevated"]}},
            "approval": {"rules": rules},
        }))
        .expect("the policy parses")
        .expect("the policy is enabled"),
    )
}

/// A rule for a create by the stdio host of the agents `target` selects,
/// with `outcome`.
fn the_host_creates(target: Value, outcome: Value) -> Value {
    json!({
        "change": ["create"],
        "requester": {"kind": "host", "surface": "rpc"},
        "target": target,
        "outcome": outcome,
    })
}

/// The outcome that asks for the decision of an approver who can decide.
fn a_decision() -> Value {
    json!({"kind": "require_approval", "approver": {"id": "owner"}})
}

/// A create of the agent `name` of the profile `worker`, as `request_id`.
fn create_of(request_id: &str, name: &str) -> Value {
    json!({
        "request_id": request_id,
        "agents": [{"name": name, "profile": "worker"}],
    })
}

/// The policy that lets agents, and nobody else, create an agent of the
/// profile `worker`: no rule of it governs a create by the host or by a
/// person.
fn agents_create_workers() -> Arc<IdentityCreationPolicy> {
    policy_of(json!([creates_workers(
        json!({"kind": "agent"}),
        json!({"kind": "allow"}),
    )]))
}

/// A launch whose launch mob holds the agents `desk` and `front`, under
/// `policy` where one is given.
async fn launch_under(
    temp: &tempfile::TempDir,
    policy: Option<Arc<IdentityCreationPolicy>>,
) -> UnifiedRuntime {
    let (host, _sessions) = launch_with_identities(temp).await;
    if let Some(policy) = policy {
        assert!(
            host.attach_identity_policy(policy, IdentityFamilyOptions::new()),
            "the launch attaches its identity policy"
        );
    }
    host
}

/// The launch mob's directory as the stdio host is answered it.
async fn directory_of(host: &UnifiedRuntime) -> Result<Value, String> {
    asked_of_the_family(host, None, "meta/identity/directory", json!({})).await
}

/// The launch mob's directory as the family answers it to `requester`.
async fn directory_as(host: &UnifiedRuntime, requester: ChangeRequester) -> Result<Value, String> {
    directory_of_mob_as(host, None, requester).await
}

/// The directory of the mob `mob_id` of `host` (the launch mob for `None`)
/// as the family answers it to `requester`.
async fn directory_of_mob_as(
    host: &UnifiedRuntime,
    mob_id: Option<&MobId>,
    requester: ChangeRequester,
) -> Result<Value, String> {
    let mob = host
        .resolve_mob(mob_id)
        .await
        .map_err(|error| format!("the mob is not served: {error:?}"))?;
    let family = mob
        .identity_runtime_ref()
        .and_then(|identities| identities.identity_family())
        .ok_or_else(|| "the mob has no family of its agents' changes".to_string())?;
    let handle = mob.mob_runtime().handle();
    let surface = crate::rpc::identity_methods::IdentityFamilySurface {
        mob: &handle,
        family: family.as_ref(),
        requester,
        access: None,
        tools_change_refused: None,
        tools: crate::rpc::identity_methods::SurfaceTools::Left,
    };
    let answer = crate::rpc::identity_methods::handle_identity_family_rpc(
        &surface,
        "meta/identity/directory",
        json!(1),
        &json!({}),
    )
    .await
    .ok_or_else(|| "the directory read is outside the family".to_string())?;
    match (answer.result, answer.error) {
        (Some(result), _) => Ok(result),
        (None, Some(error)) => Err(format!("{}: {:?}", error.message, error.data)),
        (None, None) => Err("the family answered neither a result nor an error".to_string()),
    }
}

/// What the rules give the stdio host's create, in the mob `mob_id`, of the
/// agent `name` of the profile `worker` whose create sets the authority
/// fields `labels`, as the plan of the create (`request_id`) answers it:
/// the outcome, or the kind of the refusal.
async fn planned_create(
    host: &UnifiedRuntime,
    mob_id: &MobId,
    request_id: &str,
    name: &str,
    labels: Value,
) -> String {
    in_a_word(
        &asked_as(
            host,
            Some(mob_id),
            crate::rpc::identity_methods::stdio_requester(),
            "meta/identity/plan",
            json!({
                "change": "create",
                "request_id": request_id,
                "agents": [{"name": name, "profile": "worker", "labels": labels}],
            }),
        )
        .await,
    )
}

/// The entry of the profile `worker` on a directory page, or `Null` where
/// the page names no such profile.
fn worker(page: &Value) -> Value {
    page["profiles"]
        .as_array()
        .and_then(|profiles| profiles.iter().find(|entry| entry["profile"] == "worker"))
        .cloned()
        .unwrap_or(Value::Null)
}

/// A rule that allows a create by the agent's name governs no create of an
/// agent no rule names, which is all the directory could ask before a name
/// is typed. The directory answers such a profile with the most generous
/// answer an agent the rules name would get: here `allowed`, with no
/// cause. The create still judges the name it is given: the named agent's
/// is carried out, another name's is refused.
#[tokio::test]
async fn a_profile_whose_create_a_rule_allows_by_the_agents_name_is_not_refused_in_the_directory() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = policy_of(json!([the_host_creates(
        json!({"identity": ["named-one"]}),
        json!({"kind": "allow"}),
    )]));
    let host = launch_under(&temp, Some(policy)).await;
    let page = directory_of(&host).await;
    let named = asked_of_the_family(
        &host,
        None,
        "meta/identity/create",
        create_of("create-the-named-one", "named-one"),
    )
    .await;
    let another = asked_of_the_family(
        &host,
        None,
        "meta/identity/create",
        create_of("create-another-one", "another-one"),
    )
    .await;
    shut_down(&host, &[]).await;
    assert!(
        matches!(&named, Ok(answer) if answer["outcome"] == "done"),
        "the create of the agent the rule names is carried out: {named:?}"
    );
    assert!(
        another.is_err(),
        "a create of an agent the rule does not name is refused: {another:?}"
    );
    assert_eq!(
        page.as_ref().map(worker),
        Ok(
            json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "allowed"})
        ),
        "the directory answers the profile whose create a rule allows by the agent's name \
         `allowed`, with no cause"
    );
}

/// An identity selector can list names reserved for roster members and
/// runtime aliases. No create can use those names, even under an allow rule.
#[tokio::test]
async fn a_rule_that_allows_only_reserved_names_leaves_the_profile_refused() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = policy_of(json!([the_host_creates(
        json!({"identity": ["mk--keeper", "rt:keeper"]}),
        json!({"kind": "allow"}),
    )]));
    let host = launch_under(&temp, Some(policy)).await;
    let page = directory_of(&host).await;
    let mut outcomes = Vec::new();
    for (id, name) in [
        ("roster-name", "mk--keeper"),
        ("runtime-name", "rt:keeper"),
        ("plain-name", "keeper"),
    ] {
        let mut request = create_of(id, name);
        request["change"] = json!("create");
        outcomes.push(
            planned_as(
                &host,
                None,
                crate::rpc::identity_methods::stdio_requester(),
                request,
            )
            .await,
        );
    }
    shut_down(&host, &[]).await;
    assert_eq!(
        outcomes,
        [
            Err("invalid_name".to_string()),
            Err("invalid_name".to_string()),
            Err("change_denied".to_string()),
        ]
    );
    assert_eq!(
        page.as_ref().map(worker),
        Ok(
            json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "not_allowed", "cause": "no_rule"})
        ),
        "a rule that selects no valid name cannot allow a create"
    );
}

/// The first and last names in this list are reserved. The middle one
/// needs only the normal encoding of a durable name containing `:`.
#[tokio::test]
async fn a_reserved_name_does_not_hide_a_valid_name_on_the_same_list() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = policy_of(json!([the_host_creates(
        json!({"identity": ["mk--keeper", "ops:calendar", "rt:keeper"]}),
        json!({"kind": "allow"}),
    )]));
    let host = launch_under(&temp, Some(policy)).await;
    let page = directory_of(&host).await;
    let mut request = create_of("valid-name", "ops:calendar");
    request["change"] = json!("create");
    let valid = planned_as(
        &host,
        None,
        crate::rpc::identity_methods::stdio_requester(),
        request,
    )
    .await;
    shut_down(&host, &[]).await;
    assert_eq!(valid, Ok("allow".to_string()));
    assert_eq!(
        page.as_ref().map(worker),
        Ok(
            json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "allowed"})
        ),
    );
}

/// A named agent is judged as its create is, by the strictest rule that
/// governs it, before the list takes the best agent: a rule that allows a
/// create of `named-one` beside a rule that denies every create of the
/// profile leaves no agent whose create is carried out, and the entry
/// stays refused by a rule.
#[tokio::test]
async fn the_list_judges_a_named_agent_by_its_strictest_rule_before_it_takes_the_best() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = policy_of(json!([
        the_host_creates(json!({"identity": ["named-one"]}), json!({"kind": "allow"})),
        creates_workers(
            json!({"kind": "host", "surface": "rpc"}),
            json!({"kind": "deny"}),
        ),
    ]));
    let host = launch_under(&temp, Some(policy)).await;
    let page = directory_of(&host).await;
    let named = asked_of_the_family(
        &host,
        None,
        "meta/identity/create",
        create_of("create-the-named-one", "named-one"),
    )
    .await;
    shut_down(&host, &[]).await;
    assert!(
        named.is_err(),
        "the create of the named agent is refused by the stricter rule: {named:?}"
    );
    assert_eq!(
        page.as_ref().map(worker),
        Ok(
            json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "not_allowed", "cause": "rule_denies"})
        ),
        "no agent's create is carried out, so the entry stays refused by a rule"
    );
}

/// The first and last names on the allow list are also on the deny list.
/// The middle name is not: one representative for the whole allow list
/// would miss the only name the planner allows.
#[tokio::test]
async fn overlapping_name_lists_keep_the_name_only_the_allow_rule_lists() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = policy_of(json!([
        the_host_creates(
            json!({"identity": ["first", "middle", "third"]}),
            json!({"kind": "allow"}),
        ),
        the_host_creates(
            json!({"identity": ["first", "third"]}),
            json!({"kind": "deny"}),
        ),
    ]));
    let host = launch_under(&temp, Some(policy)).await;
    let page = directory_of(&host).await;
    let mut outcomes = Vec::new();
    for name in ["first", "middle", "third"] {
        let mut request = create_of(name, name);
        request["change"] = json!("create");
        outcomes.push(
            planned_as(
                &host,
                None,
                crate::rpc::identity_methods::stdio_requester(),
                request,
            )
            .await,
        );
    }
    shut_down(&host, &[]).await;
    assert_eq!(
        outcomes,
        [
            Err("change_denied".to_string()),
            Ok("allow".to_string()),
            Err("change_denied".to_string()),
        ]
    );
    assert_eq!(
        page.as_ref().map(worker),
        Ok(
            json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "allowed"})
        ),
    );
}

/// Where the best a named agent gets is a decision, the entry needs a
/// decision and carries no cause.
#[tokio::test]
async fn the_list_answers_a_decision_where_that_is_the_best_a_named_agent_gets() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = policy_of(json!([the_host_creates(
        json!({"identity": ["named-one"]}),
        a_decision(),
    )]));
    let host = launch_under(&temp, Some(policy)).await;
    let page = directory_of(&host).await;
    shut_down(&host, &[]).await;
    let page = page.expect("the directory is read");
    let entry = worker(&page);
    assert_eq!(
        entry["verdict"], "needs_decision",
        "the entry needs a decision, the best a named agent gets: {page}"
    );
    assert!(
        entry.get("cause").is_none(),
        "an entry that needs a decision carries no cause: {page}"
    );
}

/// Allowed is more generous than a decision: one named agent a rule allows
/// beside another whose create needs a decision answers the profile
/// `allowed`.
#[tokio::test]
async fn the_list_answers_allowed_where_one_named_agent_is_allowed_and_another_needs_a_decision() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = policy_of(json!([
        the_host_creates(json!({"identity": ["decided-one"]}), a_decision()),
        the_host_creates(json!({"identity": ["named-one"]}), json!({"kind": "allow"})),
    ]));
    let host = launch_under(&temp, Some(policy)).await;
    let page = directory_of(&host).await;
    shut_down(&host, &[]).await;
    let page = page.expect("the directory is read");
    assert_eq!(
        worker(&page),
        json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "allowed"}),
        "the entry is the more generous of the two answers: {page}"
    );
}

/// Under a default that asks for a person the entry of a profile is a
/// decision, what an agent no rule names gets, until a rule allows a
/// create of a named agent outright: the entry is then the more generous
/// answer, `allowed`, while a create of any other name is still a
/// person's to decide. In a mob beside the launch mob the rule by name
/// only tightens: the default stands, and the entry stays a decision.
#[tokio::test]
async fn under_a_default_that_asks_for_a_decision_a_rule_that_allows_by_name_raises_the_entry() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = Arc::new(
        IdentityCreationPolicy::parse(&json!({
            "enabled": true,
            "approval": {
                "default": a_decision(),
                "rules": [the_host_creates(
                    json!({"identity": ["named-one"]}),
                    json!({"kind": "allow"}),
                )],
            },
        }))
        .expect("the policy parses")
        .expect("the policy is enabled"),
    );
    let (host, second_id) = two_mobs(&temp, Some(policy)).await;
    let beside = asked_of_the_family(
        &host,
        Some(&second_id),
        "meta/identity/directory",
        json!({}),
    )
    .await;
    let launch = directory_of(&host).await;
    let stdio = crate::rpc::identity_methods::stdio_requester;
    let plan_of = |request_id: &str, name: &str| {
        let mut plan = create_of(request_id, name);
        plan["change"] = json!("create");
        plan
    };
    let planned = (
        planned_as(
            &host,
            None,
            stdio(),
            plan_of("plan-the-named-one", "named-one"),
        )
        .await,
        planned_as(
            &host,
            None,
            stdio(),
            plan_of("plan-another-one", "another-one"),
        )
        .await,
    );
    shut_down(&host, &[&second_id]).await;
    assert_eq!(
        planned,
        (Ok("allow".to_string()), Ok("require_approval".to_string())),
        "in the launch mob the rules allow the create of the named agent and have a person decide \
         the create of any other"
    );
    assert_eq!(
        launch.as_ref().map(worker),
        Ok(
            json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "allowed"})
        ),
        "in the launch mob the entry is the named agent's answer, the more generous one"
    );
    assert_eq!(
        beside.as_ref().map(|page| worker(page)["verdict"].clone()),
        Ok(json!("needs_decision")),
        "beside the launch mob the default stands, and the entry stays a decision"
    );
}

/// A rule that selects the agents it governs by an authority label: a
/// create that sets an authority field needs a person's decision whatever
/// a rule gives it, so under a rule that asks for one the best such an
/// agent gets is a decision.
#[tokio::test]
async fn the_list_answers_a_decision_for_the_agents_a_rule_selects_by_an_authority_label() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = policy_with_clearance(json!([the_host_creates(
        json!({"labels": {"clearance": "elevated"}}),
        a_decision(),
    )]));
    let host = launch_under(&temp, Some(policy)).await;
    let page = directory_of(&host).await;
    shut_down(&host, &[]).await;
    let page = page.expect("the directory is read");
    let entry = worker(&page);
    assert_eq!(
        entry["verdict"], "needs_decision",
        "the entry needs a decision, the best an agent with the label gets: {page}"
    );
    assert!(
        entry.get("cause").is_none(),
        "an entry that needs a decision carries no cause: {page}"
    );
}

/// A rule that allows a create of the agents an authority label selects
/// raises nothing: a create that sets an authority field is refused unless
/// a person decides it, so no agent's create is carried out and the entry
/// stays what it is for an agent no rule names.
#[tokio::test]
async fn a_rule_that_allows_by_an_authority_label_leaves_the_entry_refused() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = policy_with_clearance(json!([the_host_creates(
        json!({"labels": {"clearance": "elevated"}}),
        json!({"kind": "allow"}),
    )]));
    let host = launch_under(&temp, Some(policy)).await;
    let page = directory_of(&host).await;
    shut_down(&host, &[]).await;
    let page = page.expect("the directory is read");
    assert_eq!(
        worker(&page),
        json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "not_allowed", "cause": "no_rule"}),
        "the entry stays refused, with the cause an agent no rule names meets: {page}"
    );
}

/// In a mob beside the launch mob a rule that selects by a name only
/// tightens, so there a rule that allows a create by the agent's name
/// raises nothing, while the launch mob's entry is `allowed`.
#[tokio::test]
async fn a_rule_by_name_raises_the_entry_in_the_launch_mob_alone() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = policy_of(json!([the_host_creates(
        json!({"identity": ["named-one"]}),
        json!({"kind": "allow"}),
    )]));
    let (host, second_id) = two_mobs(&temp, Some(policy)).await;
    let beside = asked_of_the_family(
        &host,
        Some(&second_id),
        "meta/identity/directory",
        json!({}),
    )
    .await;
    let launch = directory_of(&host).await;
    shut_down(&host, &[&second_id]).await;
    assert_eq!(
        beside.as_ref().map(worker),
        Ok(
            json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "not_allowed", "cause": "no_rule"})
        ),
        "beside the launch mob a rule by name raises nothing"
    );
    assert_eq!(
        launch.as_ref().map(worker),
        Ok(
            json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "allowed"})
        ),
        "in the launch mob the entry is the named agent's answer"
    );
}

/// A rule that selects the agents it governs by a value the authority field
/// does not hold governs no create: a create that sets the field to that
/// value is refused before the rules are asked, so the rule raises nothing.
#[tokio::test]
async fn a_rule_that_selects_a_value_the_authority_field_does_not_hold_raises_nothing() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = policy_with_clearance(json!([the_host_creates(
        json!({"labels": {"clearance": "top"}}),
        a_decision(),
    )]));
    let host = launch_under(&temp, Some(policy)).await;
    let page = directory_of(&host).await;
    let labelled = asked_of_the_family(
        &host,
        None,
        "meta/identity/create",
        json!({
            "request_id": "create-with-a-value-the-field-does-not-hold",
            "agents": [{
                "name": "labelled-one",
                "profile": "worker",
                "labels": {"clearance": "top"},
            }],
        }),
    )
    .await;
    shut_down(&host, &[]).await;
    assert!(
        labelled
            .as_ref()
            .is_err_and(|refusal| refusal.contains("authority_field_invalid")),
        "a create that sets the field to a value it does not hold is refused: {labelled:?}"
    );
    assert_eq!(
        page.as_ref().map(worker),
        Ok(
            json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "not_allowed", "cause": "no_rule"})
        ),
        "no create is such an agent, so the entry stays refused"
    );
}

/// A rule that selects by a reserved label that is no authority field
/// governs no create either: a create carries a label the rules read only
/// as an authority field.
#[tokio::test]
async fn a_rule_that_selects_a_label_that_is_no_authority_field_raises_nothing() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = Arc::new(
        IdentityCreationPolicy::parse(&json!({
            "enabled": true,
            "reserved_keys": {"labels": ["team"]},
            "approval": {"rules": [the_host_creates(
                json!({"labels": {"team": "core"}}),
                a_decision(),
            )]},
        }))
        .expect("the policy parses")
        .expect("the policy is enabled"),
    );
    let host = launch_under(&temp, Some(policy)).await;
    let page = directory_of(&host).await;
    shut_down(&host, &[]).await;
    assert_eq!(
        page.as_ref().map(worker),
        Ok(
            json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "not_allowed", "cause": "no_rule"})
        ),
        "no create is such an agent, so the entry stays refused"
    );
}

/// In a mob beside the launch mob a rule by name only tightens, and for an
/// agent whose create sets an authority field the tighter outcome is the
/// better one: what a rule allows for the label alone is refused for the
/// field, and the rule by name tightens it to the decision the field
/// needs. The rules refuse the name alone and the label alone, and have a
/// person decide the create of the named agent with the label; the entry
/// is that agent's answer.
#[tokio::test]
async fn beside_the_launch_mob_a_rule_by_name_tightens_an_allowed_label_to_a_decision() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = policy_with_clearance(json!([
        the_host_creates(
            json!({"labels": {"clearance": "elevated"}}),
            json!({"kind": "allow"}),
        ),
        the_host_creates(json!({"identity": ["named-one"]}), a_decision()),
    ]));
    let (host, second_id) = two_mobs(&temp, Some(policy)).await;
    let beside = asked_of_the_family(
        &host,
        Some(&second_id),
        "meta/identity/directory",
        json!({}),
    )
    .await;
    let launch = directory_of(&host).await;
    let elevated = || json!({"clearance": "elevated"});
    let planned = (
        planned_create(
            &host,
            &second_id,
            "plan-the-name-alone",
            "named-one",
            json!({}),
        )
        .await,
        planned_create(
            &host,
            &second_id,
            "plan-the-label-alone",
            "another-one",
            elevated(),
        )
        .await,
        planned_create(
            &host,
            &second_id,
            "plan-the-name-with-the-label",
            "named-one",
            elevated(),
        )
        .await,
    );
    shut_down(&host, &[&second_id]).await;
    assert_eq!(
        planned,
        (
            "change_denied".to_string(),
            "authority_field_needs_approval".to_string(),
            "require_approval".to_string(),
        ),
        "beside the launch mob the rules refuse the name alone and the label alone, and have a \
         person decide the create of the named agent with the label"
    );
    assert_eq!(
        launch.as_ref().map(|page| worker(page)["verdict"].clone()),
        Ok(json!("needs_decision")),
        "in the launch mob the named agent alone gets a decision"
    );
    assert_eq!(
        beside.as_ref().map(|page| worker(page)["verdict"].clone()),
        Ok(json!("needs_decision")),
        "beside the launch mob the entry is the answer of the named agent with the label"
    );
}

/// In a mob beside the launch mob the labels two rules select are asked
/// together: a rule that names an agent and selects one authority label
/// tightens, for an agent that also carries the label of a rule that names
/// none, what that rule allows to the decision the labels need. The rules
/// refuse the named agent with either label alone, and have a person
/// decide its create with both; the entry is that agent's answer.
#[tokio::test]
async fn beside_the_launch_mob_the_labels_of_two_rules_are_asked_together() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = Arc::new(
        IdentityCreationPolicy::parse(&json!({
            "enabled": true,
            "reserved_keys": {"labels": ["clearance", "tier"]},
            "authority_fields": {
                "clearance": {"values": ["basic", "elevated"]},
                "tier": {"values": ["gold"]},
            },
            "approval": {"rules": [
                the_host_creates(
                    json!({"labels": {"clearance": "elevated"}}),
                    json!({"kind": "allow"}),
                ),
                the_host_creates(
                    json!({"identity": ["named-one"], "labels": {"tier": "gold"}}),
                    a_decision(),
                ),
            ]},
        }))
        .expect("the policy parses")
        .expect("the policy is enabled"),
    );
    let (host, second_id) = two_mobs(&temp, Some(policy)).await;
    let beside = asked_of_the_family(
        &host,
        Some(&second_id),
        "meta/identity/directory",
        json!({}),
    )
    .await;
    let planned = (
        planned_create(
            &host,
            &second_id,
            "plan-with-the-first-label",
            "named-one",
            json!({"clearance": "elevated"}),
        )
        .await,
        planned_create(
            &host,
            &second_id,
            "plan-with-the-second-label",
            "named-one",
            json!({"tier": "gold"}),
        )
        .await,
        planned_create(
            &host,
            &second_id,
            "plan-with-both-labels",
            "named-one",
            json!({"clearance": "elevated", "tier": "gold"}),
        )
        .await,
    );
    shut_down(&host, &[&second_id]).await;
    assert_eq!(
        planned,
        (
            "authority_field_needs_approval".to_string(),
            "change_denied".to_string(),
            "require_approval".to_string(),
        ),
        "beside the launch mob the rules refuse the named agent with either label alone, and \
         have a person decide its create with both"
    );
    assert_eq!(
        beside.as_ref().map(|page| worker(page)["verdict"].clone()),
        Ok(json!("needs_decision")),
        "beside the launch mob the entry is the answer of the named agent with both labels"
    );
}

/// Two rules that select one authority field by two values tighten nothing
/// together: no agent carries both values. Beside the launch mob the rule
/// that names an agent has no rule to stand on for the agents it selects,
/// so the rules refuse the named agent with either value, and the entry
/// stays refused. In the launch mob the rule by name stands alone, and the
/// entry is its agent's decision.
#[tokio::test]
async fn beside_the_launch_mob_two_rules_that_give_one_field_two_values_raise_nothing_together() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = policy_with_clearance(json!([
        the_host_creates(
            json!({"labels": {"clearance": "elevated"}}),
            json!({"kind": "allow"}),
        ),
        the_host_creates(
            json!({"identity": ["named-one"], "labels": {"clearance": "basic"}}),
            a_decision(),
        ),
    ]));
    let (host, second_id) = two_mobs(&temp, Some(policy)).await;
    let beside = asked_of_the_family(
        &host,
        Some(&second_id),
        "meta/identity/directory",
        json!({}),
    )
    .await;
    let launch = directory_of(&host).await;
    let planned = (
        planned_create(
            &host,
            &second_id,
            "plan-with-the-first-value",
            "named-one",
            json!({"clearance": "elevated"}),
        )
        .await,
        planned_create(
            &host,
            &second_id,
            "plan-with-the-second-value",
            "named-one",
            json!({"clearance": "basic"}),
        )
        .await,
    );
    shut_down(&host, &[&second_id]).await;
    assert_eq!(
        planned,
        (
            "authority_field_needs_approval".to_string(),
            "change_denied".to_string(),
        ),
        "beside the launch mob the rules refuse the named agent with either value"
    );
    assert_eq!(
        beside.as_ref().map(worker),
        Ok(
            json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "not_allowed", "cause": "no_rule"})
        ),
        "beside the launch mob no agent's create gets more, so the entry stays refused"
    );
    assert_eq!(
        launch.as_ref().map(|page| worker(page)["verdict"].clone()),
        Ok(json!("needs_decision")),
        "in the launch mob the rule by name stands alone: its agent gets a decision"
    );
}

/// In a mob beside the launch mob a rule that names the requester and
/// tightens to a denial is a rule that denies, not the default: the entry's
/// cause says so.
#[tokio::test]
async fn beside_the_launch_mob_a_denial_a_rule_by_name_tightens_to_is_a_rules() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = policy_of(json!([
        creates_workers(json!({"kind": "agent"}), json!({"kind": "allow"})),
        creates_workers(
            json!({"kind": "agent", "identity": ["desk"]}),
            json!({"kind": "deny"}),
        ),
    ]));
    let (host, second_id) = two_mobs(&temp, Some(policy)).await;
    let beside = directory_of_mob_as(
        &host,
        Some(&second_id),
        ChangeRequester::agent_recorded("desk"),
    )
    .await;
    shut_down(&host, &[&second_id]).await;
    assert_eq!(
        beside.as_ref().map(worker),
        Ok(
            json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "not_allowed", "cause": "rule_denies"})
        ),
        "the rule by name denies, and the entry says a rule does"
    );
}

/// The stdio host under a policy none of whose rules governs a create by
/// it: the page names it the host on its surface, and the profile's entry
/// says that no rule covers the create.
#[tokio::test]
async fn the_directory_tells_the_stdio_host_that_no_rule_covers_its_create() {
    let temp = tempfile::tempdir().expect("tempdir");
    let host = launch_under(&temp, Some(agents_create_workers())).await;
    let page = directory_of(&host).await;
    shut_down(&host, &[]).await;
    let page = page.expect("the directory is read");
    assert_eq!(
        page["requester"],
        json!({"kind": "host", "surface": "rpc"}),
        "the page names the caller as the rules read it: {page}"
    );
    assert_eq!(
        worker(&page),
        json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "not_allowed", "cause": "no_rule"}),
        "the entry says no rule covers a create by this caller: {page}"
    );
}

/// A Console caller under a sign-in that names shared accounts is the host
/// on the console surface: the page says so, and the entry says that no
/// rule covers the create.
#[tokio::test]
async fn the_directory_tells_a_shared_account_console_caller_that_no_rule_covers_its_create() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (mut host, second_id) = two_mobs(&temp, Some(agents_create_workers())).await;
    let app = console_with_access(&mut host, &second_id);
    let answer = console_rpc(&app, ADMIN, "meta/identity/directory", json!({})).await;
    shut_down(&host, &[&second_id]).await;
    let page = &answer["result"];
    assert_eq!(
        page["requester"],
        json!({"kind": "host", "surface": "console"}),
        "the page names the caller as the rules read it: {answer}"
    );
    assert_eq!(
        worker(page),
        json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "not_allowed", "cause": "no_rule"}),
        "the entry says no rule covers a create by this caller: {answer}"
    );
}

/// A Console caller under a sign-in that names persons is a human: the
/// page says so and names no person, and the entry says that no rule covers
/// the create.
#[tokio::test]
async fn the_directory_tells_a_signed_in_person_that_no_rule_covers_their_create() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (mut host, second_id) = two_mobs(&temp, Some(agents_create_workers())).await;
    let app = console_of_persons_with_access(&mut host, &second_id);
    let answer = console_rpc(&app, ADMIN, "meta/identity/directory", json!({})).await;
    shut_down(&host, &[&second_id]).await;
    let page = &answer["result"];
    assert_eq!(
        page["requester"],
        json!({"kind": "human"}),
        "the page names the caller's kind and no person: {answer}"
    );
    assert_eq!(
        worker(page),
        json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "not_allowed", "cause": "no_rule"}),
        "the entry says no rule covers a create by this caller: {answer}"
    );
}

/// An agent a rule lets create an agent of the profile: the page names it
/// an agent and not which, and the allowed entry carries no cause.
#[tokio::test]
async fn the_directory_gives_an_agent_whose_create_a_rule_allows_no_cause() {
    let temp = tempfile::tempdir().expect("tempdir");
    let host = launch_under(&temp, Some(agents_create_workers())).await;
    let page = directory_as(&host, ChangeRequester::agent_recorded("desk")).await;
    shut_down(&host, &[]).await;
    let page = page.expect("the directory is read");
    assert_eq!(
        page["requester"],
        json!({"kind": "agent"}),
        "the page names the caller's kind and not which agent: {page}"
    );
    assert_eq!(
        worker(&page),
        json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "allowed"}),
        "an allowed entry carries no cause: {page}"
    );
}

/// A rule that governs the create and denies it is told apart from no rule
/// at all.
#[tokio::test]
async fn the_directory_tells_a_rule_that_denies_apart_from_no_rule() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = policy_of(json!([creates_workers(
        json!({"kind": "host", "surface": "rpc"}),
        json!({"kind": "deny"}),
    )]));
    let host = launch_under(&temp, Some(policy)).await;
    let page = directory_of(&host).await;
    shut_down(&host, &[]).await;
    let page = page.expect("the directory is read");
    assert_eq!(
        worker(&page),
        json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "not_allowed", "cause": "rule_denies"}),
        "the entry says a rule denies the create: {page}"
    );
}

/// A rule that governs the create and asks for a decision of an approver
/// nobody is for this caller (the value of an authority label the host
/// does not carry): the entry says that nobody can decide.
#[tokio::test]
async fn the_directory_says_when_a_rule_governs_and_nobody_can_decide() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = policy_of(json!([creates_workers(
        json!({"kind": "host", "surface": "rpc"}),
        json!({"kind": "require_approval", "approver": {"label": "manager"}}),
    )]));
    let host = launch_under(&temp, Some(policy)).await;
    let page = directory_of(&host).await;
    shut_down(&host, &[]).await;
    let page = page.expect("the directory is read");
    assert_eq!(
        worker(&page),
        json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "not_allowed", "cause": "approval_unavailable"}),
        "the entry says a rule governs the create and nobody can decide it: {page}"
    );
}

/// A rule that governs the create and names an approver who can decide:
/// the entry needs a decision and carries no cause.
#[tokio::test]
async fn the_directory_gives_an_entry_that_needs_a_decision_no_cause() {
    let temp = tempfile::tempdir().expect("tempdir");
    let policy = policy_of(json!([creates_workers(
        json!({"kind": "host", "surface": "rpc"}),
        json!({"kind": "require_approval", "approver": {"id": "owner"}}),
    )]));
    let host = launch_under(&temp, Some(policy)).await;
    let page = directory_of(&host).await;
    shut_down(&host, &[]).await;
    let page = page.expect("the directory is read");
    assert_eq!(
        page["requester"],
        json!({"kind": "host", "surface": "rpc"}),
        "the page names the caller as the rules read it: {page}"
    );
    let entry = worker(&page);
    assert_eq!(
        entry["verdict"], "needs_decision",
        "the entry needs a decision: {page}"
    );
    assert!(
        entry.get("cause").is_none(),
        "an entry that needs a decision carries no cause: {page}"
    );
}

/// A launch that attached no identity policy: every profile is refused,
/// and the entry says that the launch has no policy.
#[tokio::test]
async fn the_directory_of_a_launch_without_a_policy_says_so() {
    let temp = tempfile::tempdir().expect("tempdir");
    let host = launch_under(&temp, None).await;
    let page = directory_of(&host).await;
    shut_down(&host, &[]).await;
    let page = page.expect("the directory is read");
    assert_eq!(
        page["requester"],
        json!({"kind": "host", "surface": "rpc"}),
        "the page names the caller as the rules would read it: {page}"
    );
    assert_eq!(
        worker(&page),
        json!({"profile": "worker", "model": "gpt-5.5", "model_choices": [], "verdict": "not_allowed", "cause": "no_policy"}),
        "the entry says the launch has no identity policy: {page}"
    );
}
