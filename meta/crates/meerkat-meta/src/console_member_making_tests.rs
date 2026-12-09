//! What a caller's access rules give it of making members at the Console's
//! door: the `can_spawn_members` flag of the experience and of
//! `meta/capabilities`, the methods `meta/capabilities` lists that make a
//! member, and what the door answers a fork.
//!
//! A spawn names a member that does not exist yet, so the door judges it by
//! the name alone. The two flags say whether the caller may make a member
//! under a name of its own choosing (a side chat's): the door's answer for a
//! name no rule lists. The list names a method that makes a new member
//! where the door would make one under some name: a name no rule lists, or
//! a name an allow rule lists. `meta/ensure_member` also answers a member
//! that already holds the name, judged on that member's record, so the list
//! names it to a caller an allow rule gives the spawn on some agent. The
//! rows sign in as persons, each under rules of its own, and ask the door.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use serde_json::{Value, json};

use super::console_private_side_chat_tests::{
    ROOT, TestResult, bearer, enforced_console, fork_on_console, runtime,
};
use super::console_side_chat_tests::seeded_member;
use super::console_token_lapse_tests::console_rpc_as;
use super::*;
use crate::access::{AccessControlConfig, AccessEffect};

/// The member the rows fork side chats of: a `worker` that carries the
/// label `team = blue`.
const SOURCE: &str = "alpha";
/// A name no member of the rows holds until a row forks a side chat under
/// it.
const KEPT_NAME: &str = "alpha-side-kept";
/// A mob id no mob of the rows' host has.
const ANOTHER_MOB: &str = "member-making-rows-another-mob";

/// Spawns by a rule with no selector.
const BY_NO_SELECTOR: &str = "by-no-selector@example.test";
/// Spawns by a rule whose `agents` lists `"*"`.
const OF_EVERY_NAME: &str = "of-every-name@example.test";
/// Spawns by a rule whose `mobs` lists `"*"`.
const OF_EVERY_MOB: &str = "of-every-mob@example.test";
/// Spawns by a rule that names [`SOURCE`], the member it forks.
const OF_THE_SOURCE: &str = "of-the-source@example.test";
/// Spawns by a rule that names [`KEPT_NAME`].
const OF_ONE_NAME: &str = "of-one-name@example.test";
/// Spawns by a rule for the role [`SOURCE`] has.
const OF_A_ROLE: &str = "of-a-role@example.test";
/// Spawns by a rule for the label [`SOURCE`] carries.
const OF_A_LABEL: &str = "of-a-label@example.test";
/// Spawns by a rule that lists [`ANOTHER_MOB`] alone.
const OF_ANOTHER_MOB: &str = "of-another-mob@example.test";
/// Spawns by a rule with no selector, and is denied the spawn by a rule
/// whose `agents` lists `"*"`.
const KEPT_FROM_EVERY_NAME: &str = "kept-from-every-name@example.test";
/// Spawns by a rule with no selector, and is denied the spawn by a rule
/// whose `mobs` lists `"*"`.
const KEPT_FROM_EVERY_MOB: &str = "kept-from-every-mob@example.test";
/// Spawns by a rule with no selector, and is denied the spawn by a rule
/// with no selector.
const BARRED: &str = "barred@example.test";
/// Holds no spawn.
const DRIVER: &str = "driver@example.test";

/// Every person of the rows, each with whether the door makes a member for
/// them under a name no rule lists, and whether their rules give the spawn
/// under some name. For [`OF_THE_SOURCE`] that name is the seated source's
/// own, so the door makes no member under it in these rows. Each views and
/// sends to [`SOURCE`] by a rule that names it, so a fork of it is refused
/// them for the spawn alone.
const PEOPLE: [(&str, bool, bool); 12] = [
    (BY_NO_SELECTOR, true, true),
    (OF_EVERY_NAME, true, true),
    (OF_EVERY_MOB, true, true),
    (OF_THE_SOURCE, false, true),
    (OF_ONE_NAME, false, true),
    (OF_A_ROLE, false, false),
    (OF_A_LABEL, false, false),
    (OF_ANOTHER_MOB, false, false),
    (KEPT_FROM_EVERY_NAME, false, false),
    (KEPT_FROM_EVERY_MOB, false, false),
    (BARRED, false, false),
    (DRIVER, false, false),
];

/// The persons of the rows who hold the spawn on no agent: one a deny with
/// no selector takes it from, and one no rule gives it.
const HOLD_NO_SPAWN: [&str; 2] = [BARRED, DRIVER];

/// A name no member of the rows holds and no rule lists.
const NEW_NAME: &str = "alpha-new";

/// The methods that make a member under a name their request gives it.
const MAKE_A_MEMBER: [&str; 5] = [
    "meta/ensure_member",
    "meta/spawn_helper",
    "meta/attach_existing_session",
    "meta/fork_member",
    "meta/fork_helper",
];

/// Those of them that answer no member that already holds the name: they
/// make a new member or nothing.
const MAKE_A_NEW_MEMBER: [&str; 4] = [
    "meta/spawn_helper",
    "meta/attach_existing_session",
    "meta/fork_member",
    "meta/fork_helper",
];

/// One rule for `person`: `effect` on `actions`, with no selector.
fn rule(id: &str, person: &str, effect: AccessEffect, actions: &[&str]) -> AccessRule {
    AccessRule {
        id: format!("{person}-{id}"),
        effect,
        subjects: vec![person.to_string()],
        actions: actions.iter().map(ToString::to_string).collect(),
        ..AccessRule::default()
    }
}

/// `rule` for the agents `agents` lists.
fn naming(agents: &[&str], rule: AccessRule) -> AccessRule {
    AccessRule {
        agents: agents.iter().map(ToString::to_string).collect(),
        ..rule
    }
}

/// `rule` for the agents of the mobs `mobs` lists.
fn of_the_mobs(mobs: &[&str], rule: AccessRule) -> AccessRule {
    AccessRule {
        mobs: mobs.iter().map(ToString::to_string).collect(),
        ..rule
    }
}

/// The access rules of the rows: what each person's constant says.
fn rules_of_the_rows() -> Vec<AccessRule> {
    use AccessEffect::{Allow, Deny};
    let spawns = |person: &str| rule("spawns", person, Allow, &[ACTION_AGENT_SPAWN]);
    let is_kept_from_spawning =
        |person: &str| rule("is-kept-from-spawning", person, Deny, &[ACTION_AGENT_SPAWN]);
    let mut rules: Vec<AccessRule> = PEOPLE
        .iter()
        .map(|(person, _, _)| {
            naming(
                &[SOURCE],
                rule(
                    "drives-the-source",
                    person,
                    Allow,
                    &[ACTION_AGENT_VIEW, ACTION_AGENT_SEND],
                ),
            )
        })
        .collect();
    rules.extend([
        spawns(BY_NO_SELECTOR),
        naming(&["*"], spawns(OF_EVERY_NAME)),
        of_the_mobs(&["*"], spawns(OF_EVERY_MOB)),
        naming(&[SOURCE], spawns(OF_THE_SOURCE)),
        naming(&[KEPT_NAME], spawns(OF_ONE_NAME)),
        AccessRule {
            roles: vec!["worker".to_string()],
            ..spawns(OF_A_ROLE)
        },
        AccessRule {
            match_labels: BTreeMap::from([("team".to_string(), "blue".to_string())]),
            ..spawns(OF_A_LABEL)
        },
        of_the_mobs(&[ANOTHER_MOB], spawns(OF_ANOTHER_MOB)),
        spawns(KEPT_FROM_EVERY_NAME),
        naming(&["*"], is_kept_from_spawning(KEPT_FROM_EVERY_NAME)),
        spawns(KEPT_FROM_EVERY_MOB),
        of_the_mobs(&["*"], is_kept_from_spawning(KEPT_FROM_EVERY_MOB)),
        spawns(BARRED),
        is_kept_from_spawning(BARRED),
    ]);
    rules
}

/// The access configuration of the rows: [`rules_of_the_rows`], enforced or
/// not, with [`ROOT`] its administrator.
fn access_of_the_rows(
    enforced: bool,
) -> Result<AccessController, Box<dyn std::error::Error + Send + Sync>> {
    Ok(AccessController::new(AccessControlConfig {
        enabled: enforced,
        admins: vec![ROOT.to_string()],
        rules: rules_of_the_rows(),
        ..AccessControlConfig::default()
    })?)
}

/// A Console with sign-in over a runtime whose sessions persist and whose
/// mob is `mob_id`, with [`SOURCE`] seated and one turn of it committed,
/// under `access` (no access configuration when it is `None`). Every person
/// of the rows may sign in. A row that asks more than one Console gives
/// each a mob id of its own: the mob of the Console before still holds its
/// supervisor's name when the next one starts, and a second mob of that id
/// is refused the name.
async fn console_under(
    mob_id: &str,
    access: Option<AccessController>,
) -> Result<(tempfile::TempDir, MobRuntime, Router), Box<dyn std::error::Error + Send + Sync>> {
    let (temp_dir, runtime) = runtime(mob_id).await?;
    seeded_member(&runtime, "worker", SOURCE, &[("team", "blue")]).await?;
    let mut console = enforced_console(&runtime, access);
    console
        .decisions
        .auth
        .email_allowlist
        .extend(PEOPLE.iter().map(|(person, _, _)| (*person).to_string()));
    Ok((temp_dir, runtime, console_json_router_with_state(console)))
}

/// The Console of the rows ([`console_under`]) under [`rules_of_the_rows`],
/// enforced, with [`ROOT`] its administrator.
async fn console_of_the_rows()
-> Result<(tempfile::TempDir, MobRuntime, Router), Box<dyn std::error::Error + Send + Sync>> {
    console_under("member-making-rows", Some(access_of_the_rows(true)?)).await
}

/// The bearer token `person` signs in with.
fn signed_in(person: &str) -> String {
    bearer(json!({
        "sub": format!("oidc-sub-{person}"),
        "email": person,
        "provider": "google_oauth",
    }))
}

/// `GET /console/experience` on `app` as the holder of `bearer`.
async fn experience_of(app: &Router, bearer: &str) -> Value {
    use tower::ServiceExt;
    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri("/console/experience")
                .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                .body(axum::body::Body::empty())
                .expect("experience request"),
        )
        .await
        .expect("experience response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 1 << 24)
        .await
        .expect("experience body");
    serde_json::from_slice(&body).expect("experience json")
}

/// Whether `answer` is the door's refusal of the spawn itself.
fn refuses_the_spawn(answer: &Value) -> bool {
    answer["error"]["code"] == json!(ACCESS_DENIED_RPC_CODE)
        && answer["error"]["data"]["action"] == json!(ACTION_AGENT_SPAWN)
}

/// The two flags say what the door answers. For every person of the rows
/// and for an administrator, the experience's `can_spawn_members`, the
/// `can_spawn_members` of `meta/capabilities`, and the door's answer to a
/// fork of [`SOURCE`] under a name no rule lists are the same: the fork is
/// made where the flags say yes, and refused as a spawn where they say no.
///
/// So a person whose spawn is given by `agents = ["*"]` or by `mobs` reads
/// yes, as the door forks for them; a person whose spawn is given for the
/// source's own name, for its role or for its label reads no, as a side
/// chat has a new name and neither; and a person a deny keeps from every
/// name reads no, with or without a selector on the deny.
#[tokio::test]
async fn the_spawn_flags_say_what_the_door_answers_a_fork_under_a_new_name() -> TestResult {
    let (_temp_dir, _runtime, app) = console_of_the_rows().await?;
    let mut disagreements = Vec::new();
    for (index, (person, under_a_new_name, _)) in
        PEOPLE.into_iter().chain([(ROOT, true, true)]).enumerate()
    {
        let bearer = signed_in(person);
        let experience = experience_of(&app, &bearer).await;
        let capabilities =
            console_rpc_as(&app, Some(&bearer), "meta/capabilities", json!({})).await;
        let fork = fork_on_console(
            &app,
            Some(&bearer),
            SOURCE,
            &format!("{SOURCE}-side-{index}"),
        )
        .await;
        let forked = fork["error"].is_null();
        assert!(
            forked || refuses_the_spawn(&fork),
            "{person}: the fork is made, or refused as a spawn: {fork:#}"
        );
        let expected = json!(under_a_new_name);
        let of_the_experience = &experience["runtime_capabilities"]["can_spawn_members"];
        let of_the_capabilities =
            &capabilities["result"]["runtime_capabilities"]["can_spawn_members"];
        if *of_the_experience != expected {
            disagreements.push(format!("{person}: the experience says {of_the_experience}"));
        }
        if *of_the_capabilities != expected {
            disagreements.push(format!(
                "{person}: meta/capabilities says {of_the_capabilities}"
            ));
        }
        if forked != under_a_new_name {
            disagreements.push(format!(
                "{person}: the door {} the fork",
                if forked { "made" } else { "refused" }
            ));
        }
    }
    assert_eq!(
        disagreements,
        Vec::<String>::new(),
        "a flag and the door's answer to a fork under a new name differ from what the person's \
         rules give"
    );
    Ok(())
}

/// `meta/capabilities` lists the methods that make a new member to a
/// person the door would make one for under some name, and to no other
/// person of the rows: to one whose rules give the spawn of a name no rule
/// lists, and to one an allow rule gives the spawn of a name it lists; not
/// to one whose spawn is given for a role, for a label or in another mob
/// alone, and not to one a deny keeps from every name, with or without a
/// selector on the deny.
///
/// `meta/ensure_member` also answers a member that already holds the name,
/// so it is listed to every person an allow rule gives the spawn on some
/// agent, whatever the rule selects: not to one a deny with no selector
/// takes the spawn from, and not to one no rule gives it.
#[tokio::test]
async fn a_method_that_makes_a_member_is_listed_where_the_door_would_make_one() -> TestResult {
    let (_temp_dir, _runtime, app) = console_of_the_rows().await?;
    let mut wrong = Vec::new();
    for (person, _, under_some_name) in PEOPLE.into_iter().chain([(ROOT, true, true)]) {
        let capabilities = console_rpc_as(
            &app,
            Some(&signed_in(person)),
            "meta/capabilities",
            json!({}),
        )
        .await;
        let methods = capabilities["result"]["methods"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let listed: Vec<&str> = MAKE_A_NEW_MEMBER
            .into_iter()
            .filter(|method| methods.contains(&json!(method)))
            .collect();
        let expected: &[&str] = if under_some_name {
            &MAKE_A_NEW_MEMBER
        } else {
            &[]
        };
        if listed != expected {
            wrong.push(format!("{person} is listed {listed:?}"));
        }
        let ensure_is_listed = methods.contains(&json!("meta/ensure_member"));
        if ensure_is_listed == HOLD_NO_SPAWN.contains(&person) {
            wrong.push(format!(
                "{person}: meta/ensure_member listed is {ensure_is_listed}"
            ));
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "the methods that make a new member are listed to a person the door would make one \
         for under some name, and meta/ensure_member to a person who holds the spawn on some \
         agent"
    );
    Ok(())
}

/// `meta/ensure_member` answers a member that already holds the name it is
/// given, and makes nothing: the door judges such a request on that
/// member's record, so a rule for the member's role, or for a label it
/// carries, passes it. Such a person is listed `meta/ensure_member` and no
/// method that makes a new member, is answered the member that exists, and
/// is refused a new name as a spawn.
#[tokio::test]
async fn ensure_member_is_listed_and_answers_a_member_that_exists_under_a_rule_for_its_role()
-> TestResult {
    let (_temp_dir, runtime, app) = console_of_the_rows().await?;
    for person in [OF_A_ROLE, OF_A_LABEL] {
        let bearer = signed_in(person);
        let capabilities =
            console_rpc_as(&app, Some(&bearer), "meta/capabilities", json!({})).await;
        let methods = capabilities["result"]["methods"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let ensured = |name: &str| json!({ "role": "worker", "agent_identity": name });
        let of_the_member =
            console_rpc_as(&app, Some(&bearer), "meta/ensure_member", ensured(SOURCE)).await;
        let of_a_new_name =
            console_rpc_as(&app, Some(&bearer), "meta/ensure_member", ensured(NEW_NAME)).await;
        assert!(
            methods.contains(&json!("meta/ensure_member")),
            "{person} is listed meta/ensure_member"
        );
        assert!(
            MAKE_A_NEW_MEMBER
                .into_iter()
                .all(|method| !methods.contains(&json!(method))),
            "{person} is listed no method that makes a new member"
        );
        assert_eq!(
            of_the_member["result"]["agent_identity"],
            json!(SOURCE),
            "{person} is answered the member that exists: {of_the_member:#}"
        );
        assert!(
            refuses_the_spawn(&of_a_new_name),
            "{person} is refused a new name as a spawn: {of_a_new_name:#}"
        );
    }
    assert!(
        runtime
            .handle()
            .get_member(&AgentIdentity::from(NEW_NAME))
            .await?
            .is_none(),
        "no member was made under the new name"
    );
    Ok(())
}

/// The list judges as making a member exactly the five methods that make
/// one: of every method the door lists an administrator, those whose
/// request names, in a field the method records under, a member the door
/// asks `agent.spawn` on. A method added to the door that makes a member is
/// judged like them, or this row names it.
#[tokio::test]
async fn the_methods_that_make_the_member_they_name_are_the_five() -> TestResult {
    let (_temp_dir, _runtime, app) = console_of_the_rows().await?;
    let capabilities =
        console_rpc_as(&app, Some(&signed_in(ROOT)), "meta/capabilities", json!({})).await;
    let listed: BTreeSet<String> = capabilities["result"]["methods"]
        .as_array()
        .map(|methods| {
            methods
                .iter()
                .filter_map(|method| method.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    let making: BTreeSet<&str> = listed
        .iter()
        .map(String::as_str)
        .filter(|method| console_method_makes_the_member_it_names(method))
        .collect();
    assert_eq!(making, BTreeSet::from(MAKE_A_MEMBER), "{listed:?}");
    Ok(())
}

/// A rule that lists a name gives the spawn of that name and of no other:
/// the door forks a side chat under the name the rule lists, and refuses
/// one under another name as a spawn. So that person is listed the methods
/// that make a member, and reads no in the two flags.
#[tokio::test]
async fn a_rule_that_lists_a_name_gives_the_spawn_of_that_name_alone() -> TestResult {
    let (_temp_dir, runtime, app) = console_of_the_rows().await?;
    let bearer = signed_in(OF_ONE_NAME);
    let under_another_name = fork_on_console(&app, Some(&bearer), SOURCE, "alpha-side-other").await;
    let under_the_name = fork_on_console(&app, Some(&bearer), SOURCE, KEPT_NAME).await;
    assert!(
        refuses_the_spawn(&under_another_name),
        "a fork under a name the rule does not list is refused as a spawn: \
         {under_another_name:#}"
    );
    assert!(
        under_the_name["error"].is_null(),
        "a fork under the name the rule lists is made: {under_the_name:#}"
    );
    assert!(
        runtime
            .handle()
            .get_member(&AgentIdentity::from(KEPT_NAME))
            .await?
            .is_some(),
        "the side chat is a member"
    );
    Ok(())
}

/// A Console that enforces no rule tells every caller it may make members,
/// and makes them. On one with no access configuration, and on one under
/// the rows' rules while they are not enforced, a person no rule gives the
/// spawn and a person a deny keeps from every name each read yes in the two
/// flags, are listed the five methods that make a member, and are forked a
/// side chat. The flags and the list follow the rules only where the rules
/// are enforced.
#[tokio::test]
async fn a_console_that_enforces_no_rule_says_yes_and_makes_the_member() -> TestResult {
    for (console, mob_id, access) in [
        (
            "no access configuration",
            "member-making-rows-no-access",
            None,
        ),
        (
            "rules that are not enforced",
            "member-making-rows-not-enforced",
            Some(access_of_the_rows(false)?),
        ),
    ] {
        let (_temp_dir, runtime, app) = console_under(mob_id, access).await?;
        for (index, person) in [DRIVER, KEPT_FROM_EVERY_NAME].into_iter().enumerate() {
            let bearer = signed_in(person);
            let experience = experience_of(&app, &bearer).await;
            let capabilities =
                console_rpc_as(&app, Some(&bearer), "meta/capabilities", json!({})).await;
            let side_chat = format!("{SOURCE}-side-{index}");
            let fork = fork_on_console(&app, Some(&bearer), SOURCE, &side_chat).await;
            assert_eq!(
                experience["runtime_capabilities"]["can_spawn_members"],
                json!(true),
                "{console}, {person}: the experience's flag: {experience:#}"
            );
            assert_eq!(
                capabilities["result"]["runtime_capabilities"]["can_spawn_members"],
                json!(true),
                "{console}, {person}: the flag of meta/capabilities: {capabilities:#}"
            );
            let methods = capabilities["result"]["methods"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let listed: Vec<&str> = MAKE_A_MEMBER
                .into_iter()
                .filter(|method| methods.contains(&json!(method)))
                .collect();
            assert_eq!(
                listed, MAKE_A_MEMBER,
                "{console}, {person}: the five methods that make a member are listed"
            );
            assert!(
                fork["error"].is_null(),
                "{console}, {person}: the fork is made: {fork:#}"
            );
            assert!(
                runtime
                    .handle()
                    .get_member(&AgentIdentity::from(side_chat.as_str()))
                    .await?
                    .is_some(),
                "{console}, {person}: the side chat is a member"
            );
        }
    }
    Ok(())
}
