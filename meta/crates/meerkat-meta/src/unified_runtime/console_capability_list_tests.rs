//! What `meta/capabilities` lists a caller of the Console's door whose
//! access rules give an action on some agents, and what that caller's calls
//! are answered.
//!
//! A method that acts on one agent is judged, when it is called, on the
//! agent its request names. The list is asked before any agent is named: it
//! lists such a method to a caller whose rules give its action on some
//! agent, and a call is still judged on the agent it names. The rows ask
//! the Console's door as signed-in persons, each under rules of its own.

use std::collections::BTreeSet;

use super::*;
use crate::access::{
    ACTION_AGENT_IDENTITY_CREATE, ACTION_AGENT_IDENTITY_MANAGE, ACTION_AGENT_IDENTITY_REMOVE,
    ACTION_AGENT_VIEW, AccessControlConfig, AccessController, AccessEffect, AccessRule,
};
use crate::rpc::identity_methods::{
    IDENTITY_ADOPT, IDENTITY_ARCHIVE, IDENTITY_CREATE, IDENTITY_DIRECTORY, IDENTITY_FAMILY_METHODS,
    IDENTITY_GET, IDENTITY_LIST, IDENTITY_OPERATION, IDENTITY_PLAN, IDENTITY_REMOVE,
    IDENTITY_SETTLE_PREPARATION, IDENTITY_TOOLS_READ, IDENTITY_UNARCHIVE, IDENTITY_UPDATE,
    IDENTITY_WITHDRAW,
};

/// The second agent the rows' administrator creates beside [`SCOUT`].
const LEDGER: &str = "ledger";
/// A name no agent of the rows holds.
const NO_AGENT: &str = "no-such-agent";
/// A mob id no mob of the rows' host has.
const ANOTHER_MOB: &str = "capability-rows-another-mob";

/// Views, changes and removes [`SCOUT`] and views [`LEDGER`]: each by a
/// rule that names the agent.
const KEEPER: &str = "keeper@example.test";
/// Views [`SCOUT`], by a rule that names it, and holds nothing else.
const READER: &str = "reader@example.test";
/// No rule names this person.
const STRANGER: &str = "stranger@example.test";
/// Creates agents, by a rule with no selector, and views none.
const MAKER: &str = "maker@example.test";
/// Views, creates, changes and removes every agent: one rule, no selector.
const OF_EVERY_AGENT: &str = "every-agent@example.test";
/// As [`OF_EVERY_AGENT`], and denied the change and the removal of
/// [`LEDGER`] by a rule that names it.
const ALL_BUT_THE_LEDGER: &str = "all-but-the-ledger@example.test";
/// Views every agent, by a rule with no selector, and holds nothing else.
const VIEWER: &str = "viewer@example.test";
/// Views and changes every agent by a rule with no selector, and is denied
/// the change by a rule with no selector.
const ALLOWED_AND_DENIED: &str = "allowed-and-denied@example.test";
/// Views and changes [`SCOUT`] by a rule that names it, and is denied the
/// change of every agent by a rule with no selector.
const BARRED: &str = "barred@example.test";
/// Views and changes [`SCOUT`] by a rule that names it, and is denied the
/// change of [`LEDGER`] by a rule that names it.
const KEPT_FROM_THE_LEDGER: &str = "kept-from-the-ledger@example.test";
/// Views and changes [`SCOUT`] by a rule that names it, and is denied the
/// change of the agents of [`ANOTHER_MOB`] by a rule that lists that mob.
const KEPT_FROM_ANOTHER_MOB: &str = "kept-from-another-mob@example.test";
/// Holds every action on [`SCOUT`], by one rule that names it.
const ALL_OF_THE_SCOUT: &str = "all-of-the-scout@example.test";
/// Views and changes [`SCOUT`] by a rule that names it, and is denied the
/// change of [`SCOUT`] by a rule that names it.
const KEPT_FROM_THE_SCOUT: &str = "kept-from-the-scout@example.test";
/// Views and changes [`SCOUT`] by a rule that names it, and is denied the
/// change of every agent by a rule whose selector is `agents = ["*"]`.
const KEPT_FROM_EVERY_NAME: &str = "kept-from-every-name@example.test";

/// Every person of the rows.
const PEOPLE: [&str; 14] = [
    KEEPER,
    READER,
    STRANGER,
    MAKER,
    OF_EVERY_AGENT,
    ALL_BUT_THE_LEDGER,
    VIEWER,
    ALLOWED_AND_DENIED,
    BARRED,
    KEPT_FROM_THE_LEDGER,
    KEPT_FROM_ANOTHER_MOB,
    ALL_OF_THE_SCOUT,
    KEPT_FROM_THE_SCOUT,
    KEPT_FROM_EVERY_NAME,
];

/// The methods of the family that act on one agent.
const OF_ONE_AGENT: [&str; 8] = [
    IDENTITY_UPDATE,
    IDENTITY_ARCHIVE,
    IDENTITY_UNARCHIVE,
    IDENTITY_ADOPT,
    IDENTITY_REMOVE,
    IDENTITY_GET,
    IDENTITY_TOOLS_READ,
    IDENTITY_PLAN,
];

/// The changes of one agent that need `agent.identity.manage` on it.
const CHANGES_OF_ONE_AGENT: [&str; 4] = [
    IDENTITY_UPDATE,
    IDENTITY_ARCHIVE,
    IDENTITY_UNARCHIVE,
    IDENTITY_ADOPT,
];

/// The methods that make a member under a name their request gives it.
const OF_A_NEW_MEMBER: [&str; 5] = [
    "meta/ensure_member",
    "meta/spawn_helper",
    "meta/attach_existing_session",
    "meta/fork_member",
    "meta/fork_helper",
];

/// One rule for `person`: `effect` on `actions`, for the agents `agents`
/// names (every agent, with no selector, when it names none).
fn rule(
    id: &str,
    person: &str,
    effect: AccessEffect,
    actions: &[&str],
    agents: &[&str],
) -> AccessRule {
    AccessRule {
        id: id.to_string(),
        effect,
        subjects: vec![person.to_string()],
        actions: actions.iter().map(ToString::to_string).collect(),
        agents: agents.iter().map(ToString::to_string).collect(),
        ..AccessRule::default()
    }
}

/// The access rules of the rows: what each person's constant says.
fn rules_of_the_rows() -> Vec<AccessRule> {
    use AccessEffect::{Allow, Deny};
    let view = ACTION_AGENT_VIEW;
    let create = ACTION_AGENT_IDENTITY_CREATE;
    let manage = ACTION_AGENT_IDENTITY_MANAGE;
    let remove = ACTION_AGENT_IDENTITY_REMOVE;
    vec![
        rule(
            "keeper-of-the-scout",
            KEEPER,
            Allow,
            &[view, manage, remove],
            &[SCOUT],
        ),
        rule("keeper-views-the-ledger", KEEPER, Allow, &[view], &[LEDGER]),
        rule("reader-of-the-scout", READER, Allow, &[view], &[SCOUT]),
        rule("maker-creates", MAKER, Allow, &[create], &[]),
        rule(
            "every-agent",
            OF_EVERY_AGENT,
            Allow,
            &[view, create, manage, remove],
            &[],
        ),
        rule(
            "all-agents",
            ALL_BUT_THE_LEDGER,
            Allow,
            &[view, create, manage, remove],
            &[],
        ),
        rule(
            "but-the-ledger",
            ALL_BUT_THE_LEDGER,
            Deny,
            &[manage, remove],
            &[LEDGER],
        ),
        rule("viewer-views", VIEWER, Allow, &[view], &[]),
        rule("allowed", ALLOWED_AND_DENIED, Allow, &[view, manage], &[]),
        rule("and-denied", ALLOWED_AND_DENIED, Deny, &[manage], &[]),
        rule(
            "barred-keeps-the-scout",
            BARRED,
            Allow,
            &[view, manage],
            &[SCOUT],
        ),
        rule("barred-from-every-agent", BARRED, Deny, &[manage], &[]),
        rule(
            "kept-from-the-ledger-keeps-the-scout",
            KEPT_FROM_THE_LEDGER,
            Allow,
            &[view, manage],
            &[SCOUT],
        ),
        rule(
            "kept-from-the-ledger",
            KEPT_FROM_THE_LEDGER,
            Deny,
            &[manage],
            &[LEDGER],
        ),
        rule(
            "kept-from-another-mob-keeps-the-scout",
            KEPT_FROM_ANOTHER_MOB,
            Allow,
            &[view, manage],
            &[SCOUT],
        ),
        AccessRule {
            mobs: vec![ANOTHER_MOB.to_string()],
            ..rule(
                "kept-from-another-mob",
                KEPT_FROM_ANOTHER_MOB,
                Deny,
                &[manage],
                &[],
            )
        },
        rule(
            "all-of-the-scout",
            ALL_OF_THE_SCOUT,
            Allow,
            &["*"],
            &[SCOUT],
        ),
        rule(
            "kept-from-the-scout-keeps-the-scout",
            KEPT_FROM_THE_SCOUT,
            Allow,
            &[view, manage],
            &[SCOUT],
        ),
        rule(
            "kept-from-the-scout",
            KEPT_FROM_THE_SCOUT,
            Deny,
            &[manage],
            &[SCOUT],
        ),
        rule(
            "kept-from-every-name-keeps-the-scout",
            KEPT_FROM_EVERY_NAME,
            Allow,
            &[view, manage],
            &[SCOUT],
        ),
        rule(
            "kept-from-every-name",
            KEPT_FROM_EVERY_NAME,
            Deny,
            &[manage],
            &["*"],
        ),
    ]
}

/// A launch whose launch mob holds the configured agents `desk` and
/// `front`, under the policy of the family's rows: a signed-in person makes
/// every change of an agent of the profile `worker` at once.
async fn launch_of_the_rows(temp: &tempfile::TempDir) -> UnifiedRuntime {
    let (host, _sessions) = launch_with_identities(temp).await;
    assert!(
        host.attach_identity_policy(
            the_host_changes_workers(),
            crate::identity_creation::IdentityFamilyOptions::new()
        ),
        "the launch attaches its identity policy"
    );
    host
}

/// The reference application of `host` as a console whose sign-in names
/// persons, under [`rules_of_the_rows`], enforced or not, with [`ADMIN`]
/// its administrator. With it, the access controller the console reads.
fn console_of_the_rows(
    host: &mut UnifiedRuntime,
    enforced: bool,
) -> (axum::Router, AccessController) {
    let controller = AccessController::new(AccessControlConfig {
        enabled: enforced,
        admins: vec![ADMIN.to_string()],
        rules: rules_of_the_rows(),
        ..AccessControlConfig::default()
    })
    .expect("access configuration");
    host.set_access_controller(controller.clone());
    let mut allowed = vec![ADMIN];
    allowed.extend(PEOPLE);
    let decisions = crate::console_auth_config::parse_console_auth_config(&serde_json::json!({
        "shared_secret": SIGNING_SECRET,
        "accounts": "personal",
        "email_allowlist": allowed,
    }))
    .expect("console sign-in configuration");
    (host.build_reference_app_router(decisions), controller)
}

/// The administrator creates the agents [`SCOUT`] and [`LEDGER`] of the
/// profile `worker`: the answer of the create.
async fn scout_and_ledger_created(app: &axum::Router) -> serde_json::Value {
    console_rpc(
        app,
        ADMIN,
        IDENTITY_CREATE,
        serde_json::json!({
            "request_id": "capability-rows-create",
            "agents": [
                {"name": SCOUT, "profile": "worker"},
                {"name": LEDGER, "profile": "worker"},
            ],
        }),
    )
    .await
}

/// The methods `meta/capabilities` lists `email` on the Console's door.
async fn listed_to(app: &axum::Router, email: &str) -> BTreeSet<String> {
    let capabilities = console_rpc(app, email, "meta/capabilities", serde_json::json!({})).await;
    capabilities["result"]["methods"]
        .as_array()
        .map(|methods| {
            methods
                .iter()
                .filter_map(|method| method.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The methods of `asked` that `listed` holds, in the order asked.
fn among<'a>(listed: &BTreeSet<String>, asked: &[&'a str]) -> Vec<&'a str> {
    asked
        .iter()
        .copied()
        .filter(|method| listed.contains(*method))
        .collect()
}

/// The methods of the family `listed` holds, in the registry's order.
fn of_the_family(listed: &BTreeSet<String>) -> Vec<&'static str> {
    among(listed, IDENTITY_FAMILY_METHODS)
}

/// The record's digest a get of the agent `name` answers `email`.
async fn digest_of(app: &axum::Router, email: &str, name: &str) -> serde_json::Value {
    console_rpc(
        app,
        email,
        IDENTITY_GET,
        serde_json::json!({ "name": name }),
    )
    .await["result"]["spec_digest"]
        .clone()
}

/// An update of the agent `name` that gives it a display name, asked by
/// `email` under the request id `request_id` against the record `digest`.
async fn renamed_by(
    app: &axum::Router,
    email: &str,
    name: &str,
    request_id: &str,
    digest: &serde_json::Value,
) -> serde_json::Value {
    console_rpc(
        app,
        email,
        IDENTITY_UPDATE,
        serde_json::json!({
            "request_id": request_id,
            "name": name,
            "expected_spec_digest": digest,
            "set": {"display_name": "Renamed"},
        }),
    )
    .await
}

/// `request` with `name` written where a member field at `path` names a
/// member: `*` is one entry of a list.
fn named_at(request: &mut serde_json::Value, path: &[&str], name: &str) {
    let Some((head, rest)) = path.split_first() else {
        *request = serde_json::Value::String(name.to_string());
        return;
    };
    if *head == "*" {
        if !request.is_array() {
            *request = serde_json::json!([null]);
        }
        if let Some(entry) = request.get_mut(0) {
            named_at(entry, rest, name);
        }
    } else {
        if !request.is_object() {
            *request = serde_json::json!({});
        }
        if let Some(members) = request.as_object_mut() {
            named_at(
                members
                    .entry((*head).to_string())
                    .or_insert(serde_json::Value::Null),
                rest,
                name,
            );
        }
    }
}

/// A caller whose rules give the family's actions on one agent, by a rule
/// that names the agent, is listed the methods that act on one agent: the
/// changes and the removal with `agent.identity.manage` and
/// `agent.identity.remove` on it, the reads with `agent.view` on it, and the
/// plan of a change it is listed. A caller who views one agent by such a
/// rule is listed the two reads of one agent.
#[tokio::test]
async fn a_rule_that_names_an_agent_lists_its_holder_the_methods_that_act_on_one_agent() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = launch_of_the_rows(&temp).await;
    let (app, _controller) = console_of_the_rows(&mut host, true);
    let created = scout_and_ledger_created(&app).await;
    let to_the_keeper = listed_to(&app, KEEPER).await;
    let to_the_reader = listed_to(&app, READER).await;
    shut_down(&host, &[]).await;
    assert_eq!(created["result"]["outcome"], "done", "{created}");
    assert_eq!(
        among(&to_the_keeper, &OF_ONE_AGENT),
        OF_ONE_AGENT,
        "a caller whose rule names the agent is listed every method that acts on one agent: \
         {to_the_keeper:?}"
    );
    assert_eq!(
        among(&to_the_reader, &OF_ONE_AGENT),
        [IDENTITY_GET, IDENTITY_TOOLS_READ],
        "a caller who views one agent is listed the reads of one agent: {to_the_reader:?}"
    );
}

/// What such a caller's calls are answered, each judged on the agent it
/// names: a read, a plan and a change of the agent the rule names are
/// served; a change of an agent the caller views and may not change is
/// refused as access denied, naming the action and the agent; a change of an
/// agent the caller may not view is answered as a change of a name no agent
/// holds.
#[tokio::test]
async fn a_call_of_such_a_caller_is_judged_on_the_agent_it_names() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = launch_of_the_rows(&temp).await;
    let (app, _controller) = console_of_the_rows(&mut host, true);
    let created = scout_and_ledger_created(&app).await;
    let digest = digest_of(&app, KEEPER, SCOUT).await;
    let read = console_rpc(
        &app,
        KEEPER,
        IDENTITY_GET,
        serde_json::json!({ "name": SCOUT }),
    )
    .await;
    let tools = console_rpc(
        &app,
        KEEPER,
        IDENTITY_TOOLS_READ,
        serde_json::json!({ "name": SCOUT }),
    )
    .await;
    let planned = console_rpc(
        &app,
        KEEPER,
        IDENTITY_PLAN,
        serde_json::json!({
            "change": "archive",
            "request_id": "capability-rows-plan",
            "name": SCOUT,
            "expected_spec_digest": digest,
        }),
    )
    .await;
    let of_an_agent_viewed_only =
        renamed_by(&app, KEEPER, LEDGER, "capability-rows-ledger", &digest).await;
    let of_an_agent_not_viewed =
        renamed_by(&app, KEEPER, "front", "capability-rows-front", &digest).await;
    let of_no_agent = renamed_by(&app, KEEPER, NO_AGENT, "capability-rows-none", &digest).await;
    let of_its_own = renamed_by(&app, KEEPER, SCOUT, "capability-rows-scout", &digest).await;
    shut_down(&host, &[]).await;
    assert_eq!(created["result"]["outcome"], "done", "{created}");
    assert_eq!(read["result"]["name"], SCOUT, "{read}");
    assert!(
        tools["error"].is_null() && !tools["result"].is_null(),
        "the read of the agent's tools is served: {tools}"
    );
    assert!(
        planned["error"].is_null() && !planned["result"].is_null(),
        "the plan of the agent's archive is served: {planned}"
    );
    assert_eq!(
        of_its_own["result"]["outcome"], "done",
        "the change of the agent the rule names is made: {of_its_own}"
    );
    assert_eq!(
        (
            &of_an_agent_viewed_only["error"]["code"],
            &of_an_agent_viewed_only["error"]["data"]["kind"],
            &of_an_agent_viewed_only["error"]["data"]["action"],
            &of_an_agent_viewed_only["error"]["data"]["resource"],
        ),
        (
            &serde_json::json!(-32030),
            &serde_json::json!("access_denied"),
            &serde_json::json!(ACTION_AGENT_IDENTITY_MANAGE),
            &serde_json::json!(LEDGER),
        ),
        "a change of an agent the caller views and may not change: {of_an_agent_viewed_only}"
    );
    assert_eq!(
        refusal_kind(&of_no_agent),
        Some("identity_unknown"),
        "{of_no_agent}"
    );
    assert_eq!(
        of_an_agent_not_viewed["error"], of_no_agent["error"],
        "a change of an agent the caller may not view answers as a name no agent holds"
    );
}

/// A caller who creates agents by a rule with no selector, and views none,
/// is listed the plan: the plan of a create needs what the create needs,
/// and that caller's plan of a create is served.
#[tokio::test]
async fn a_caller_who_may_create_is_listed_the_plan_and_plans_a_create() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = launch_of_the_rows(&temp).await;
    let (app, _controller) = console_of_the_rows(&mut host, true);
    let planned = console_rpc(
        &app,
        MAKER,
        IDENTITY_PLAN,
        serde_json::json!({
            "change": "create",
            "request_id": "capability-rows-plan-create",
            "agents": [{"name": "runner", "profile": "worker"}],
        }),
    )
    .await;
    let to_the_maker = listed_to(&app, MAKER).await;
    shut_down(&host, &[]).await;
    assert!(
        planned["error"].is_null() && !planned["result"].is_null(),
        "the plan of a create is served to a caller who may create: {planned}"
    );
    assert_eq!(
        among(&to_the_maker, &[IDENTITY_CREATE, IDENTITY_PLAN]),
        [IDENTITY_CREATE, IDENTITY_PLAN],
        "a caller who may create is listed the create and its plan: {to_the_maker:?}"
    );
    assert_eq!(
        among(
            &to_the_maker,
            &[
                IDENTITY_GET,
                IDENTITY_TOOLS_READ,
                IDENTITY_LIST,
                IDENTITY_DIRECTORY,
                IDENTITY_UPDATE,
                IDENTITY_REMOVE
            ]
        ),
        Vec::<&str>::new(),
        "and none of the reads and changes it holds no action of: {to_the_maker:?}"
    );
}

/// A caller whose rule gives its actions in a mob beside the launch mob, by
/// listing that mob, is listed the reads of one agent: the Console has one
/// list, and that caller's read of an agent of that mob is served.
#[tokio::test]
async fn a_rule_that_lists_a_mob_lists_its_holder_the_reads_of_one_agent() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (mut host, second_id) = two_mobs_under_one_identity_policy(&temp).await;
    let app = console_of_persons_with_access(&mut host, &second_id);
    let read = console_rpc(
        &app,
        OF_THE_SECOND_MOB,
        IDENTITY_GET,
        serde_json::json!({"mob_id": second_id.to_string(), "name": "back"}),
    )
    .await;
    let listed = listed_to(&app, OF_THE_SECOND_MOB).await;
    shut_down(&host, &[&second_id]).await;
    assert_eq!(
        read["result"]["name"], "back",
        "the caller reads an agent of the mob its rule lists: {read}"
    );
    assert_eq!(
        among(&listed, &OF_ONE_AGENT),
        [IDENTITY_GET, IDENTITY_TOOLS_READ],
        "a caller whose rule lists a mob is listed the reads of one agent, and no change it \
         holds no action of: {listed:?}"
    );
}

/// No method the door serves a caller for an agent is missing from that
/// caller's list. For every method an administrator is listed that names a
/// member, a request is built that names the agent [`SCOUT`] in every field
/// the Console's member field table reads for the method; where the door's
/// access check lets a caller pass whose every action is given by a rule
/// that names that agent, the caller is listed the method. (A plan names
/// its change beside its agent: the family's rows ask it.)
///
/// And the rule adds nothing else to a list: beyond what a caller no rule
/// names is listed, that caller is listed exactly the methods that act on
/// one agent and the methods that make a member. (The topology family is
/// left out of the comparison: it lists its three reads by a rule of its
/// own, which this caller's rule passes with or without this one, and the
/// door serves them to that caller, each cut to the ends the caller's rules
/// give it.)
#[tokio::test]
async fn a_method_the_door_serves_a_caller_for_an_agent_is_listed_to_that_caller() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = launch_of_the_rows(&temp).await;
    let (app, controller) = console_of_the_rows(&mut host, true);
    let created = scout_and_ledger_created(&app).await;
    let to_the_administrator = listed_to(&app, ADMIN).await;
    let to_the_caller = listed_to(&app, ALL_OF_THE_SCOUT).await;
    let to_the_stranger = listed_to(&app, STRANGER).await;
    let view = controller.view_for_subject(Some(ALL_OF_THE_SCOUT));
    let mut served = Vec::new();
    let mut not_listed = Vec::new();
    for method in &to_the_administrator {
        let Some(fields) = crate::http_console::console_method_member_fields(method)
            .filter(|fields| !fields.is_empty())
        else {
            continue;
        };
        let mut request = serde_json::json!({});
        for field in fields {
            named_at(&mut request, field.path, SCOUT);
        }
        if crate::http_console::console_rpc_access_violation(Some(&view), method, &request)
            .is_some()
        {
            continue;
        }
        served.push(method.clone());
        if !to_the_caller.contains(method) {
            not_listed.push(method.clone());
        }
    }
    shut_down(&host, &[]).await;
    assert_eq!(created["result"]["outcome"], "done", "{created}");
    for method in OF_ONE_AGENT
        .iter()
        .filter(|method| **method != IDENTITY_PLAN)
        .chain(&["meta/ensure_member", "meta/console/send", "meta/retire"])
    {
        assert!(
            served.iter().any(|asked| asked.as_str() == *method),
            "the row asks {method}: the door's access check serves it to the caller for the \
             agent: {served:?}"
        );
    }
    assert_eq!(
        not_listed,
        Vec::<String>::new(),
        "a method the door serves the caller for an agent is not in the caller's list"
    );
    let beyond_a_strangers: BTreeSet<&str> = to_the_caller
        .difference(&to_the_stranger)
        .map(String::as_str)
        .filter(|method| !method.starts_with("meta/topology/"))
        .collect();
    let of_one_agent_or_a_new_member: BTreeSet<&str> = OF_ONE_AGENT
        .iter()
        .chain(&OF_A_NEW_MEMBER)
        .copied()
        .collect();
    assert_eq!(
        beyond_a_strangers, of_one_agent_or_a_new_member,
        "a rule that names an agent adds the methods that act on one agent and the methods \
         that make a member to a list, and no other method"
    );
    assert!(
        to_the_stranger.is_subset(&to_the_caller),
        "and takes no method from one: {to_the_stranger:?}"
    );
}

/// A caller who holds no action of a method on any agent is not listed it:
/// one who views a single agent is listed no change, no removal and no plan,
/// and one no rule names is listed none of the methods that act on one
/// agent and none that makes a member.
#[tokio::test]
async fn a_caller_with_no_rule_for_an_action_is_not_listed_its_methods() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = launch_of_the_rows(&temp).await;
    let (app, _controller) = console_of_the_rows(&mut host, true);
    let to_the_reader = listed_to(&app, READER).await;
    let to_the_stranger = listed_to(&app, STRANGER).await;
    let to_the_administrator = listed_to(&app, ADMIN).await;
    shut_down(&host, &[]).await;
    assert_eq!(
        among(
            &to_the_reader,
            &[
                IDENTITY_UPDATE,
                IDENTITY_ARCHIVE,
                IDENTITY_UNARCHIVE,
                IDENTITY_ADOPT,
                IDENTITY_REMOVE,
                IDENTITY_PLAN
            ]
        ),
        Vec::<&str>::new(),
        "a caller who views one agent is listed no change of one: {to_the_reader:?}"
    );
    assert_eq!(
        among(&to_the_stranger, &OF_ONE_AGENT),
        Vec::<&str>::new(),
        "a caller no rule names is listed no method that acts on one agent: {to_the_stranger:?}"
    );
    assert_eq!(
        among(&to_the_stranger, &OF_A_NEW_MEMBER),
        Vec::<&str>::new(),
        "nor one that makes a member: {to_the_stranger:?}"
    );
    assert_eq!(
        among(&to_the_administrator, &OF_ONE_AGENT),
        OF_ONE_AGENT,
        "the door lists them to an administrator: {to_the_administrator:?}"
    );
    assert_eq!(
        among(
            &to_the_administrator,
            &[
                "meta/ensure_member",
                "meta/spawn_helper",
                "meta/fork_helper"
            ]
        ),
        [
            "meta/ensure_member",
            "meta/spawn_helper",
            "meta/fork_helper"
        ],
        "{to_the_administrator:?}"
    );
}

/// A caller whose rules have no selector is listed the family as before:
/// every method but the hold of the mob's changes for a caller who views,
/// creates, changes and removes every agent, with or without a deny that
/// names one agent; the reads, the plan and the withdrawal for a caller who
/// only views; and the same for a caller who is allowed and denied the
/// change, both by rules with no selector.
#[tokio::test]
async fn rules_with_no_selector_list_the_family_as_before() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = launch_of_the_rows(&temp).await;
    let (app, _controller) = console_of_the_rows(&mut host, true);
    let to_every_agents = listed_to(&app, OF_EVERY_AGENT).await;
    let to_all_but_the_ledgers = listed_to(&app, ALL_BUT_THE_LEDGER).await;
    let to_the_viewer = listed_to(&app, VIEWER).await;
    let to_the_allowed_and_denied = listed_to(&app, ALLOWED_AND_DENIED).await;
    shut_down(&host, &[]).await;
    let all_but_the_hold = [
        IDENTITY_ADOPT,
        IDENTITY_GET,
        IDENTITY_LIST,
        IDENTITY_OPERATION,
        IDENTITY_CREATE,
        IDENTITY_UPDATE,
        IDENTITY_ARCHIVE,
        IDENTITY_UNARCHIVE,
        IDENTITY_REMOVE,
        IDENTITY_WITHDRAW,
        IDENTITY_DIRECTORY,
        IDENTITY_PLAN,
        IDENTITY_TOOLS_READ,
    ];
    let of_a_viewer = [
        IDENTITY_GET,
        IDENTITY_LIST,
        IDENTITY_OPERATION,
        IDENTITY_WITHDRAW,
        IDENTITY_DIRECTORY,
        IDENTITY_PLAN,
        IDENTITY_TOOLS_READ,
    ];
    assert_eq!(of_the_family(&to_every_agents), all_but_the_hold);
    assert_eq!(of_the_family(&to_all_but_the_ledgers), all_but_the_hold);
    assert_eq!(of_the_family(&to_the_viewer), of_a_viewer);
    assert_eq!(
        of_the_family(&to_the_allowed_and_denied),
        of_a_viewer,
        "a deny with no selector refuses the change of every agent"
    );
}

/// A deny with no selector refuses its action on every agent, so a caller
/// it names is not listed that action's methods, whatever rule gives the
/// action on an agent: the list says what a call is answered.
#[tokio::test]
async fn a_deny_with_no_selector_keeps_the_methods_of_its_action_off_the_list() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = launch_of_the_rows(&temp).await;
    let (app, _controller) = console_of_the_rows(&mut host, true);
    let created = scout_and_ledger_created(&app).await;
    let digest = digest_of(&app, ADMIN, SCOUT).await;
    let refused = renamed_by(&app, BARRED, SCOUT, "capability-rows-barred", &digest).await;
    let listed = listed_to(&app, BARRED).await;
    shut_down(&host, &[]).await;
    assert_eq!(created["result"]["outcome"], "done", "{created}");
    assert_eq!(
        (
            &refused["error"]["code"],
            &refused["error"]["data"]["action"],
            &refused["error"]["data"]["resource"],
        ),
        (
            &serde_json::json!(-32030),
            &serde_json::json!(ACTION_AGENT_IDENTITY_MANAGE),
            &serde_json::json!(SCOUT),
        ),
        "the change of the agent the allow names is refused by the deny: {refused}"
    );
    assert_eq!(
        among(&listed, &CHANGES_OF_ONE_AGENT),
        Vec::<&str>::new(),
        "and no method of the denied action is listed: {listed:?}"
    );
}

/// A deny that has a selector leaves the methods of its action listed: it
/// refuses the agents it selects and no other. A caller denied the change
/// of another agent by name, or of the agents of another mob, is listed the
/// changes of one agent, and the change of the agent its allow names is
/// made.
#[tokio::test]
async fn a_deny_with_a_selector_leaves_the_methods_of_its_action_listed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = launch_of_the_rows(&temp).await;
    let (app, _controller) = console_of_the_rows(&mut host, true);
    let created = scout_and_ledger_created(&app).await;
    let digest = digest_of(&app, ADMIN, SCOUT).await;
    let made = renamed_by(
        &app,
        KEPT_FROM_ANOTHER_MOB,
        SCOUT,
        "capability-rows-kept-from-another-mob",
        &digest,
    )
    .await;
    let to_the_one_kept_from_a_mob = listed_to(&app, KEPT_FROM_ANOTHER_MOB).await;
    let to_the_one_kept_from_an_agent = listed_to(&app, KEPT_FROM_THE_LEDGER).await;
    shut_down(&host, &[]).await;
    assert_eq!(created["result"]["outcome"], "done", "{created}");
    assert_eq!(
        made["result"]["outcome"], "done",
        "the change of the agent the deny does not select is made: {made}"
    );
    assert_eq!(
        among(&to_the_one_kept_from_a_mob, &CHANGES_OF_ONE_AGENT),
        CHANGES_OF_ONE_AGENT,
        "a deny that lists another mob leaves the changes listed: {to_the_one_kept_from_a_mob:?}"
    );
    assert_eq!(
        among(&to_the_one_kept_from_an_agent, &CHANGES_OF_ONE_AGENT),
        CHANGES_OF_ONE_AGENT,
        "a deny that names another agent leaves the changes listed: \
         {to_the_one_kept_from_an_agent:?}"
    );
}

/// A deny whose selector covers the very agent the caller's allow names
/// leaves the methods of its action listed, and the call is refused: the
/// list reads no deny that has a selector, so it lists such a caller a
/// method the door serves it for no agent. The deny names the agent the
/// allow names, or every agent (`agents = ["*"]`).
#[tokio::test]
async fn a_deny_whose_selector_covers_the_allowed_agent_leaves_its_methods_listed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = launch_of_the_rows(&temp).await;
    let (app, _controller) = console_of_the_rows(&mut host, true);
    let created = scout_and_ledger_created(&app).await;
    let digest = digest_of(&app, ADMIN, SCOUT).await;
    let mut answered = Vec::new();
    for (person, request_id) in [
        (KEPT_FROM_THE_SCOUT, "capability-rows-kept-from-the-scout"),
        (KEPT_FROM_EVERY_NAME, "capability-rows-kept-from-every-name"),
    ] {
        let refused = renamed_by(&app, person, SCOUT, request_id, &digest).await;
        let listed = listed_to(&app, person).await;
        answered.push((person, refused, listed));
    }
    shut_down(&host, &[]).await;
    assert_eq!(created["result"]["outcome"], "done", "{created}");
    for (person, refused, listed) in answered {
        assert_eq!(
            (
                &refused["error"]["code"],
                &refused["error"]["data"]["action"],
                &refused["error"]["data"]["resource"],
            ),
            (
                &serde_json::json!(-32030),
                &serde_json::json!(ACTION_AGENT_IDENTITY_MANAGE),
                &serde_json::json!(SCOUT),
            ),
            "{person}: the change of the agent the allow names is refused by the deny: {refused}"
        );
        assert_eq!(
            among(&listed, &CHANGES_OF_ONE_AGENT),
            CHANGES_OF_ONE_AGENT,
            "{person}: and the methods of the denied action stay listed: {listed:?}"
        );
    }
}

/// A Console whose access rules are not enforced lists every caller the
/// whole family, whatever the rules say: the list is not narrowed by a rule
/// nobody enforces.
#[tokio::test]
async fn rules_that_are_not_enforced_narrow_no_callers_list() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = launch_of_the_rows(&temp).await;
    let (app, _controller) = console_of_the_rows(&mut host, false);
    let mut listed = Vec::new();
    for person in [STRANGER, READER, KEEPER, BARRED] {
        listed.push((person, listed_to(&app, person).await));
    }
    shut_down(&host, &[]).await;
    let whole: Vec<&str> = IDENTITY_FAMILY_METHODS
        .iter()
        .copied()
        .filter(|method| *method != IDENTITY_SETTLE_PREPARATION)
        .collect();
    for (person, listed) in listed {
        assert_eq!(of_the_family(&listed), whole, "{person}: {listed:?}");
    }
}

/// A Console with no access configuration lists every caller the same
/// methods, the whole family and the methods that make a member among
/// them: where nothing is configured there is no rule to cut a list by.
#[tokio::test]
async fn a_console_with_no_access_configuration_lists_every_caller_the_same_methods() {
    let temp = tempfile::tempdir().expect("tempdir");
    let host = launch_of_the_rows(&temp).await;
    let decisions = crate::console_auth_config::parse_console_auth_config(&serde_json::json!({
        "shared_secret": SIGNING_SECRET,
        "accounts": "personal",
        "email_allowlist": [STRANGER, READER],
    }))
    .expect("console sign-in configuration");
    let app = host.build_reference_app_router(decisions);
    let to_the_stranger = listed_to(&app, STRANGER).await;
    let to_the_reader = listed_to(&app, READER).await;
    shut_down(&host, &[]).await;
    assert_eq!(to_the_stranger, to_the_reader);
    let whole: Vec<&str> = IDENTITY_FAMILY_METHODS
        .iter()
        .copied()
        .filter(|method| *method != IDENTITY_SETTLE_PREPARATION)
        .collect();
    assert_eq!(
        of_the_family(&to_the_stranger),
        whole,
        "{to_the_stranger:?}"
    );
    assert_eq!(
        among(&to_the_stranger, &OF_A_NEW_MEMBER),
        OF_A_NEW_MEMBER,
        "{to_the_stranger:?}"
    );
}
