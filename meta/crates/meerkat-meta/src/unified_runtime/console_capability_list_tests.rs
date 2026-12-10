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
/// Views and removes [`SCOUT`], by a rule that names it.
const REMOVER: &str = "remover@example.test";
/// Views [`SCOUT`] by a rule that names it, and is denied the view of every
/// agent by a rule with no selector.
const BARRED_FROM_VIEWING: &str = "barred-from-viewing@example.test";
/// Views [`SCOUT`] by a rule that names it, and is denied the view of every
/// agent by a rule whose selector is `agents = ["*"]`.
const KEPT_FROM_VIEWING_EVERY_NAME: &str = "kept-from-viewing-every-name@example.test";

/// Every person of the rows.
const PEOPLE: [&str; 17] = [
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
    REMOVER,
    BARRED_FROM_VIEWING,
    KEPT_FROM_VIEWING_EVERY_NAME,
];

/// The methods of the family that name no agent: the list and the directory
/// answer the agents their caller views, the operation read and the
/// withdrawal their caller's own change.
const OF_NO_ONE_AGENT: [&str; 4] = [
    IDENTITY_LIST,
    IDENTITY_DIRECTORY,
    IDENTITY_OPERATION,
    IDENTITY_WITHDRAW,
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
        rule(
            "remover-of-the-scout",
            REMOVER,
            Allow,
            &[view, remove],
            &[SCOUT],
        ),
        rule(
            "barred-from-viewing-views-the-scout",
            BARRED_FROM_VIEWING,
            Allow,
            &[view],
            &[SCOUT],
        ),
        rule(
            "barred-from-viewing",
            BARRED_FROM_VIEWING,
            Deny,
            &[view],
            &[],
        ),
        rule(
            "kept-from-viewing-every-name-views-the-scout",
            KEPT_FROM_VIEWING_EVERY_NAME,
            Allow,
            &[view],
            &[SCOUT],
        ),
        rule(
            "kept-from-viewing-every-name",
            KEPT_FROM_VIEWING_EVERY_NAME,
            Deny,
            &[view],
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
    console_under(host, access_of_the_rows(enforced), "personal")
}

/// The access configuration of the rows: [`rules_of_the_rows`], enforced or
/// not, with [`ADMIN`] its administrator.
fn access_of_the_rows(enforced: bool) -> AccessControlConfig {
    AccessControlConfig {
        enabled: enforced,
        admins: vec![ADMIN.to_string()],
        rules: rules_of_the_rows(),
        ..AccessControlConfig::default()
    }
}

/// The reference application of `host` as a console under the access
/// configuration `access`, whose sign-in's `accounts` are `accounts`:
/// `"personal"`, where a caller is the verified person its token names, or
/// `"shared"`, where a caller is the host on its console surface and no
/// verified person. Either way the access rules judge the caller its token
/// names. With it, the access controller the console reads.
fn console_under(
    host: &mut UnifiedRuntime,
    access: AccessControlConfig,
    accounts: &str,
) -> (axum::Router, AccessController) {
    let controller = AccessController::new(access).expect("access configuration");
    host.set_access_controller(controller.clone());
    let mut allowed = vec![ADMIN];
    allowed.extend(PEOPLE);
    let decisions = crate::console_auth_config::parse_console_auth_config(&serde_json::json!({
        "shared_secret": SIGNING_SECRET,
        "accounts": accounts,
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
/// one agent, the methods that make a member, and the four that name no
/// agent and answer what is their caller's. (The topology family is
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
    let added_by_the_rule: BTreeSet<&str> = OF_ONE_AGENT
        .iter()
        .chain(&OF_A_NEW_MEMBER)
        .chain(&OF_NO_ONE_AGENT)
        .copied()
        .collect();
    assert_eq!(
        beyond_a_strangers, added_by_the_rule,
        "a rule that names an agent adds the methods that act on one agent, the methods that \
         make a member and the four that name no agent to a list, and no other method"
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

// ---- The reads and the withdrawal that name no agent ----

/// What an answer of the door carries where the access rules refused its
/// request: the error's code, its kind, the action it names and the agent
/// it names.
fn refusal_of_the_rules(answer: &serde_json::Value) -> [serde_json::Value; 4] {
    let error = &answer["error"];
    [
        error["code"].clone(),
        error["data"]["kind"].clone(),
        error["data"]["action"].clone(),
        error["data"]["resource"].clone(),
    ]
}

/// The refusal of a request that names no agent, to a caller who holds
/// `agent.view` on no agent of the mob the request is for.
fn the_view_refused() -> [serde_json::Value; 4] {
    [
        serde_json::json!(-32030),
        serde_json::json!("access_denied"),
        serde_json::json!(ACTION_AGENT_VIEW),
        serde_json::Value::Null,
    ]
}

/// The names of the peers a directory of the family names, sorted.
fn peer_names(directory: &serde_json::Value) -> Vec<String> {
    let mut names: Vec<String> = directory["peers"]
        .as_array()
        .map(|peers| {
            peers
                .iter()
                .filter_map(|peer| peer["name"].as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// The profiles a directory of the family names, in its order; `None`
/// where the answer has no list of profiles.
fn profile_names(directory: &serde_json::Value) -> Option<Vec<String>> {
    directory["profiles"].as_array().map(|profiles| {
        profiles
            .iter()
            .filter_map(|entry| entry["profile"].as_str().map(ToString::to_string))
            .collect()
    })
}

/// A caller who views agents by a rule that names them reads the list of
/// the mob's agents, cut to the agents it views. The list names no agent,
/// and the door serves it to a caller who holds `agent.view` on some agent
/// of the mob the request is for, by any rule. A caller whose rule has no
/// selector reads every agent, as before; a caller no rule gives the view
/// is refused, and so is one who may create agents and views none.
#[tokio::test]
async fn a_caller_who_views_agents_by_a_rule_that_names_them_reads_the_list_of_those_agents() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = launch_of_the_rows(&temp).await;
    let (app, _controller) = console_of_the_rows(&mut host, true);
    let created = scout_and_ledger_created(&app).await;
    let list =
        |person: &'static str| console_rpc(&app, person, IDENTITY_LIST, serde_json::json!({}));
    let to_the_keeper = list(KEEPER).await;
    let to_the_reader = list(READER).await;
    let to_the_viewer = list(VIEWER).await;
    let to_the_stranger = list(STRANGER).await;
    let to_the_maker = list(MAKER).await;
    shut_down(&host, &[]).await;
    assert_eq!(created["result"]["outcome"], "done", "{created}");
    assert_eq!(
        listed_names(&to_the_keeper["result"]),
        [LEDGER, SCOUT],
        "a caller who views two agents, each by a rule that names it: {to_the_keeper}"
    );
    assert_eq!(
        listed_names(&to_the_reader["result"]),
        [SCOUT],
        "a caller who views one agent by a rule that names it: {to_the_reader}"
    );
    assert_eq!(
        listed_names(&to_the_viewer["result"]),
        ["desk", "front", LEDGER, SCOUT],
        "a caller who views every agent by a rule with no selector: {to_the_viewer}"
    );
    assert_eq!(
        refusal_of_the_rules(&to_the_stranger),
        the_view_refused(),
        "a caller no rule gives the view: {to_the_stranger}"
    );
    assert_eq!(
        refusal_of_the_rules(&to_the_maker),
        the_view_refused(),
        "a caller who may create agents and views none: {to_the_maker}"
    );
}

/// Such a caller reads the directory, which a New agent form and an edit
/// form read: the agents it views as the peers it may name, and no profile.
/// The mob's profiles are named to a caller whose rule has no selector, as
/// before, and to nobody a rule gives the view of some agents only. A
/// caller who may create agents and views none is refused the directory.
#[tokio::test]
async fn such_a_caller_reads_the_directory_of_the_agents_it_views_and_no_profile() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = launch_of_the_rows(&temp).await;
    let (app, _controller) = console_of_the_rows(&mut host, true);
    let created = scout_and_ledger_created(&app).await;
    let directory =
        |person: &'static str| console_rpc(&app, person, IDENTITY_DIRECTORY, serde_json::json!({}));
    let to_the_keeper = directory(KEEPER).await;
    let to_the_reader = directory(READER).await;
    let to_the_viewer = directory(VIEWER).await;
    let to_the_administrator = directory(ADMIN).await;
    let to_the_stranger = directory(STRANGER).await;
    let to_the_maker = directory(MAKER).await;
    shut_down(&host, &[]).await;
    assert_eq!(created["result"]["outcome"], "done", "{created}");
    let no_profile = Some(Vec::<String>::new());
    let the_mobs_profiles = Some(vec!["worker".to_string()]);
    assert_eq!(
        (
            peer_names(&to_the_keeper["result"]),
            profile_names(&to_the_keeper["result"])
        ),
        (
            vec![LEDGER.to_string(), SCOUT.to_string()],
            no_profile.clone()
        ),
        "a caller who views two agents, each by a rule that names it: {to_the_keeper}"
    );
    assert_eq!(
        (
            peer_names(&to_the_reader["result"]),
            profile_names(&to_the_reader["result"])
        ),
        (vec![SCOUT.to_string()], no_profile),
        "a caller who views one agent by a rule that names it: {to_the_reader}"
    );
    let every_agent = vec![
        "desk".to_string(),
        "front".to_string(),
        LEDGER.to_string(),
        SCOUT.to_string(),
    ];
    for (who, answer) in [
        ("a caller whose rule has no selector", &to_the_viewer),
        ("an administrator", &to_the_administrator),
    ] {
        assert_eq!(
            (
                peer_names(&answer["result"]),
                profile_names(&answer["result"])
            ),
            (every_agent.clone(), the_mobs_profiles.clone()),
            "{who} reads every agent and the mob's profiles: {answer}"
        );
    }
    assert_eq!(
        refusal_of_the_rules(&to_the_stranger),
        the_view_refused(),
        "a caller no rule gives the view: {to_the_stranger}"
    );
    assert_eq!(
        refusal_of_the_rules(&to_the_maker),
        the_view_refused(),
        "a caller who may create agents and views none: {to_the_maker}"
    );
}

/// Such a caller reads the operation of its own change, by the id of its
/// request and by the operation id its outcome named. Another caller's
/// operation reads to it as one nobody asked, whichever way it is named,
/// as it does to every caller who is no administrator. A caller no rule
/// gives the view is refused the read.
#[tokio::test]
async fn such_a_caller_reads_the_operation_of_its_own_change_and_of_no_other_callers() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = launch_of_the_rows(&temp).await;
    let (app, _controller) = console_of_the_rows(&mut host, true);
    let created = scout_and_ledger_created(&app).await;
    let digest = digest_of(&app, KEEPER, SCOUT).await;
    let renamed = renamed_by(&app, KEEPER, SCOUT, "capability-rows-own", &digest).await;
    let by_the_request = serde_json::json!({ "request_id": "capability-rows-own" });
    let by_the_operation = serde_json::json!({ "operation_id": renamed["result"]["operation_id"] });
    let operation = |person: &'static str, named: &serde_json::Value| {
        console_rpc(&app, person, IDENTITY_OPERATION, named.clone())
    };
    let its_own_by_the_request = operation(KEEPER, &by_the_request).await;
    let its_own_by_the_operation = operation(KEEPER, &by_the_operation).await;
    let anothers_by_the_request = operation(READER, &by_the_request).await;
    let anothers_by_the_operation = operation(READER, &by_the_operation).await;
    let to_the_stranger = operation(STRANGER, &by_the_request).await;
    shut_down(&host, &[]).await;
    assert_eq!(created["result"]["outcome"], "done", "{created}");
    assert_eq!(renamed["result"]["outcome"], "done", "{renamed}");
    assert!(
        renamed["result"]["operation_id"].is_string(),
        "the change names its operation: {renamed}"
    );
    for (how, answer) in [
        ("by the id of its request", &its_own_by_the_request),
        ("by its operation id", &its_own_by_the_operation),
    ] {
        assert_eq!(
            (
                &answer["result"]["outcome"],
                &answer["result"]["operation_id"]
            ),
            (
                &serde_json::json!("done"),
                &renamed["result"]["operation_id"]
            ),
            "the caller reads its own operation {how}: {answer}"
        );
    }
    assert_eq!(
        anothers_by_the_request["result"]["outcome"], "unknown",
        "a request id names its caller's own request: {anothers_by_the_request}"
    );
    assert_eq!(
        anothers_by_the_operation["result"],
        serde_json::json!({
            "outcome": "unknown",
            "operation_id": renamed["result"]["operation_id"],
        }),
        "another caller's operation reads as one nobody asked: {anothers_by_the_operation}"
    );
    assert_eq!(
        refusal_of_the_rules(&to_the_stranger),
        the_view_refused(),
        "a caller no rule gives the view: {to_the_stranger}"
    );
}

/// Such a caller withdraws its own held change. A person who views and
/// removes one agent by a rule that names it asks its removal, which a
/// person decides: that caller reads the held operation and withdraws it.
/// Another person who views the agent withdraws nothing: the change is not
/// that person's, and the answer is the one for an operation nothing holds.
#[tokio::test]
async fn such_a_caller_withdraws_its_own_held_change() {
    use meerkat_core::approval::decision::DecisionPhase;

    let temp = tempfile::tempdir().expect("tempdir");
    let (mut host, _roster, _definition, second_id) =
        two_mobs_whose_removals_a_person_decides(&temp).await;
    let created = scout_created_in(&host, None).await;
    // The approver the rows' policy names is the administrator's to hold.
    let mut access: AccessControlConfig = toml::from_str(&format!(
        "enabled = true\nadmins = [\"{ADMIN}\"]\n\n[approvers.\"{APPROVERS}\"]\n\
         subjects = [\"{ADMIN}\"]\n"
    ))
    .expect("the approver map");
    access.rules = rules_of_the_rows();
    let (app, _controller) = console_under(&mut host, access, "personal");
    let digest = digest_of(&app, REMOVER, SCOUT).await;
    let asked = console_rpc(
        &app,
        REMOVER,
        IDENTITY_REMOVE,
        serde_json::json!({
            "request_id": "capability-rows-held",
            "name": SCOUT,
            "expected_spec_digest": digest,
        }),
    )
    .await;
    let read = console_rpc(
        &app,
        REMOVER,
        IDENTITY_OPERATION,
        serde_json::json!({ "request_id": "capability-rows-held" }),
    )
    .await;
    let by_another = console_rpc(
        &app,
        READER,
        IDENTITY_WITHDRAW,
        serde_json::json!({ "operation_id": asked["result"]["operation_id"] }),
    )
    .await;
    let held_still = asked["result"]["decision_id"]
        .as_str()
        .map(|decision_id| phase_of(&host, decision_id));
    let withdrawn = console_rpc(
        &app,
        REMOVER,
        IDENTITY_WITHDRAW,
        serde_json::json!({ "request_id": "capability-rows-held" }),
    )
    .await;
    let ended = asked["result"]["decision_id"]
        .as_str()
        .map(|decision_id| phase_of(&host, decision_id));
    shut_down(&host, &[&second_id]).await;
    assert!(created.is_ok(), "the agent is created: {created:?}");
    assert_eq!(
        asked["result"]["outcome"], "pending_decision",
        "the person's removal of the agent its rule names is held: {asked}"
    );
    assert_eq!(
        (&read["result"]["outcome"], &read["result"]["decision_id"]),
        (
            &serde_json::json!("pending_decision"),
            &asked["result"]["decision_id"]
        ),
        "the caller reads its held operation: {read}"
    );
    assert_eq!(
        refusal_kind(&by_another),
        Some("decision_not_found"),
        "another person who views the agent withdraws nothing: {by_another}"
    );
    assert_eq!(
        held_still,
        Some(Ok(DecisionPhase::Open)),
        "and the change stays held"
    );
    assert_eq!(
        withdrawn["result"]["decision_id"], asked["result"]["decision_id"],
        "the caller withdraws its own held change: {withdrawn}"
    );
    assert_eq!(
        ended,
        Some(Ok(DecisionPhase::Withdrawn)),
        "the held change is withdrawn"
    );
}

/// An operation id of the requester of `operation_id` that nobody asked:
/// that id's requester part, and a request id no row uses.
fn of_its_requester_and_nobody_asked(operation_id: &serde_json::Value) -> serde_json::Value {
    let mut parts = operation_id.as_str().unwrap_or_default().split('.');
    serde_json::json!(format!(
        "{}.{}.capability-rows-nobody-asked",
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default()
    ))
}

/// The operation id the change `asked` answered, or `Null` where it
/// answered none.
fn operation_of(asked: &Result<serde_json::Value, String>) -> serde_json::Value {
    asked
        .as_ref()
        .map(|answer| answer["operation_id"].clone())
        .unwrap_or_default()
}

/// The stdio host creates the agent [`LEDGER`] of the profile `worker` in
/// the launch mob and asks its removal: the answer of the removal, or why
/// one of the three calls has none.
async fn ledger_created_and_its_removal_asked(
    host: &UnifiedRuntime,
) -> Result<serde_json::Value, String> {
    asked_of_the_family(
        host,
        None,
        IDENTITY_CREATE,
        serde_json::json!({
            "request_id": "create-the-ledger",
            "agents": [{"name": LEDGER, "profile": "worker"}],
        }),
    )
    .await?;
    let read = asked_of_the_family(
        host,
        None,
        IDENTITY_GET,
        serde_json::json!({ "name": LEDGER }),
    )
    .await?;
    asked_of_the_family(
        host,
        None,
        IDENTITY_REMOVE,
        serde_json::json!({
            "request_id": "remove-the-ledger",
            "name": LEDGER,
            "expected_spec_digest": read["spec_digest"],
        }),
    )
    .await
}

/// A caller learns nothing of another requester's change by withdrawing
/// it. Named by its operation id, a change of the host's that its approver
/// rejected, one of the host's that was approved and carried out, and one
/// another person asked and withdrew each answer a caller who views an
/// agent by a rule that names it exactly what an operation nobody asked
/// answers, as the other person's change did while it was still held: the
/// same error, member for member. Whose a change is is asked before
/// anything of its decision is read. An administrator is answered the same
/// of another requester's ended change, by the family's own rule
/// ([`the_family_tells_a_requester_nothing_of_another_requesters_ended_change`]).
/// Its own requester still reads how a change ended.
#[tokio::test]
async fn another_requesters_ended_change_withdraws_as_one_nobody_asked() {
    use meerkat_core::approval::decision::DecisionPhase;

    let temp = tempfile::tempdir().expect("tempdir");
    let (mut host, _roster, _definition, second_id) =
        two_mobs_whose_removals_a_person_decides(&temp).await;
    let created = scout_created_in(&host, None).await;
    // The host's removal of the scout, which its approver rejects.
    let rejected = scout_changed_in(&host, None, "remove").await;
    let rejected_as = match held_by(&rejected) {
        Ok(decision_id) => match decided(&host, &decision_id, false).await {
            Ok(()) => phase_of(&host, &decision_id),
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    };
    // The host's removal of a second agent, which its approver approves
    // and the host carries out.
    let carried_out = ledger_created_and_its_removal_asked(&host).await;
    let carried_out_as = match held_by(&carried_out) {
        Ok(decision_id) => match approved(&host, &decision_id).await {
            Ok(()) => {
                phase_once(
                    &host,
                    &decision_id,
                    &[
                        DecisionPhase::Executed,
                        DecisionPhase::ExecutionRefused,
                        DecisionPhase::Expired,
                        DecisionPhase::Withdrawn,
                    ],
                )
                .await
            }
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    };
    // A signed-in person's removal of the scout, which that person
    // withdraws. The approver the rows' policy names is the
    // administrator's to hold.
    let mut access: AccessControlConfig = toml::from_str(&format!(
        "enabled = true\nadmins = [\"{ADMIN}\"]\n\n[approvers.\"{APPROVERS}\"]\n\
         subjects = [\"{ADMIN}\"]\n"
    ))
    .expect("the approver map");
    access.rules = rules_of_the_rows();
    let (app, _controller) = console_under(&mut host, access, "personal");
    let digest = digest_of(&app, REMOVER, SCOUT).await;
    let withdrawn = console_rpc(
        &app,
        REMOVER,
        IDENTITY_REMOVE,
        serde_json::json!({
            "request_id": "capability-rows-withdrawn",
            "name": SCOUT,
            "expected_spec_digest": digest,
        }),
    )
    .await;
    let withdraws = |person: &'static str, named: serde_json::Value| {
        console_rpc(&app, person, IDENTITY_WITHDRAW, named)
    };
    let by_its_id =
        |operation_id: &serde_json::Value| serde_json::json!({ "operation_id": operation_id });
    let by_its_request = serde_json::json!({ "request_id": "capability-rows-withdrawn" });
    let of_the_held = withdraws(READER, by_its_id(&withdrawn["result"]["operation_id"])).await;
    let by_its_requester = withdraws(REMOVER, by_its_request.clone()).await;
    let withdrawn_as = withdrawn["result"]["decision_id"]
        .as_str()
        .map(|decision_id| phase_of(&host, decision_id));
    let of_the_rejected = withdraws(READER, by_its_id(&operation_of(&rejected))).await;
    let of_the_carried_out = withdraws(READER, by_its_id(&operation_of(&carried_out))).await;
    let of_the_rejected_to_an_administrator =
        withdraws(ADMIN, by_its_id(&operation_of(&rejected))).await;
    let of_the_withdrawn = withdraws(READER, by_its_id(&withdrawn["result"]["operation_id"])).await;
    let of_its_own_nobody_asked = withdraws(
        READER,
        serde_json::json!({ "request_id": "capability-rows-nobody-asked" }),
    )
    .await;
    let of_anothers_nobody_asked = withdraws(
        READER,
        by_its_id(&of_its_requester_and_nobody_asked(
            &withdrawn["result"]["operation_id"],
        )),
    )
    .await;
    let by_its_requester_again = withdraws(REMOVER, by_its_request).await;
    shut_down(&host, &[&second_id]).await;
    assert!(created.is_ok(), "the agent is created: {created:?}");
    assert_eq!(
        withdrawn["result"]["outcome"], "pending_decision",
        "the person's removal of the scout is held: {withdrawn}"
    );
    assert_eq!(
        by_its_requester["result"]["decision_id"], withdrawn["result"]["decision_id"],
        "its requester withdraws it: {by_its_requester}"
    );
    assert_eq!(
        withdrawn_as,
        Some(Ok(DecisionPhase::Withdrawn)),
        "and it is withdrawn"
    );
    assert_eq!(
        refusal_kind(&of_its_own_nobody_asked),
        Some("decision_not_found"),
        "an operation nobody asked: {of_its_own_nobody_asked}"
    );
    let nobody_asked = &of_its_own_nobody_asked["error"];
    for (what, answer) in [
        (
            "another requester's operation that nobody asked",
            &of_anothers_nobody_asked,
        ),
        ("another person's change that is still held", &of_the_held),
        (
            "another person's change that was withdrawn",
            &of_the_withdrawn,
        ),
        ("the host's change that was rejected", &of_the_rejected),
        (
            "the host's change that was carried out",
            &of_the_carried_out,
        ),
        (
            "the host's change that was rejected, named by an administrator",
            &of_the_rejected_to_an_administrator,
        ),
    ] {
        assert!(
            answer["result"].is_null(),
            "{what} withdraws nothing: {answer}"
        );
        assert_eq!(
            &answer["error"], nobody_asked,
            "{what} answers as an operation nobody asked: {answer}"
        );
    }
    assert_eq!(
        rejected_as,
        Ok(DecisionPhase::Rejected),
        "the host's removal of the scout had been rejected: {rejected:?}"
    );
    assert_eq!(
        carried_out_as,
        Ok(DecisionPhase::Executed),
        "the host's removal of the ledger had been carried out: {carried_out:?}"
    );
    assert_eq!(
        (
            refusal_kind(&by_its_requester_again),
            &by_its_requester_again["error"]["data"]["state"]
        ),
        (Some("decision_closed"), &serde_json::json!("withdrawn")),
        "its own requester still reads how its change ended: {by_its_requester_again}"
    );
}

/// A person, by the principal key a surface hands the family for a
/// verified person.
const A_PERSON: &str = r#"principal:["human","example-domain","a-person"]"#;
/// Another person, by such a key.
const ANOTHER_PERSON: &str = r#"principal:["human","example-domain","another-person"]"#;

/// A withdrawal asked by `requester` of `family` for the launch mob, on a
/// surface whose access view of its caller is `access` (none: the surface
/// reads its caller every operation): the whole answer, its result and its
/// error.
async fn withdrawal_asked_of(
    host: &UnifiedRuntime,
    family: &dyn crate::identity_creation::IdentityFamily,
    requester: crate::identity_creation::ChangeRequester,
    access: Option<&crate::access::AccessView>,
    params: serde_json::Value,
) -> serde_json::Value {
    let mob = host
        .resolve_mob(None)
        .await
        .expect("the launch mob is served");
    let handle = mob.mob_runtime().handle();
    let surface = crate::rpc::identity_methods::IdentityFamilySurface {
        mob: &handle,
        family,
        requester,
        access,
        tools_change_refused: None,
        tools: crate::rpc::identity_methods::SurfaceTools::Left,
    };
    let answer = crate::rpc::identity_methods::handle_identity_family_rpc(
        &surface,
        IDENTITY_WITHDRAW,
        serde_json::json!(1),
        &params,
    )
    .await
    .expect("the withdrawal is a method of the family");
    serde_json::json!({
        "result": answer.result,
        "error": answer.error.map(|error| as_an_answer_carries(&error)),
    })
}

/// `error` as an answer of the door carries it: its code, its message and
/// its data.
fn as_an_answer_carries(error: &crate::rpc::JsonRpcError) -> serde_json::Value {
    serde_json::json!({
        "code": error.code,
        "message": error.message,
        "data": error.data,
    })
}

/// A withdrawal asked of the launch mob's own family by `requester`, on a
/// surface that has no access view of its caller and so reads that caller
/// every operation: the whole answer, its result and its error.
async fn withdrawal_asked_by(
    host: &UnifiedRuntime,
    requester: crate::identity_creation::ChangeRequester,
    params: serde_json::Value,
) -> serde_json::Value {
    let mob = host
        .resolve_mob(None)
        .await
        .expect("the launch mob is served");
    let family = mob
        .identity_runtime_ref()
        .and_then(|identities| identities.identity_family())
        .expect("the launch mob has a family of its agents' changes");
    withdrawal_asked_of(host, family.as_ref(), requester, None, params).await
}

/// A family that says how a change ended to whoever withdraws it, and
/// counts the withdrawals it is asked: what a family of a host's own, which
/// serves a mob in the launch's place, may do.
#[derive(Default)]
struct TellingFamily {
    withdrawals: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl crate::identity_creation::IdentityFamily for TellingFamily {
    async fn change(
        &self,
        _mob: &meerkat_mob::MobHandle,
        _requester: &crate::identity_creation::ChangeRequester,
        _call: crate::identity_creation::IdentityChangeCall,
    ) -> crate::identity_creation::IdentityOutcome {
        crate::identity_creation::IdentityOutcome::refused(
            crate::identity_creation::IdentityRefusalKind::ChangeDenied {
                change: crate::identity_creation::ChangeClass::Create,
            },
        )
    }

    async fn withdraw(
        &self,
        _mob: &meerkat_mob::MobHandle,
        _requester: &crate::identity_creation::ChangeRequester,
        _request: crate::identity_creation::WithdrawRequest,
    ) -> Result<crate::identity_creation::Withdrawn, crate::identity_creation::IdentityRefusal>
    {
        self.withdrawals
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(crate::identity_creation::IdentityRefusal::new(
            crate::identity_creation::IdentityRefusalKind::DecisionClosed {
                state: "rejected".to_owned(),
            },
        ))
    }

    async fn changes_hold(
        &self,
        _mob: &meerkat_mob::MobHandle,
        _requester: &crate::identity_creation::ChangeRequester,
        _request: crate::identity_creation::ChangesHoldRequest,
    ) -> Result<crate::identity_creation::ChangesHold, crate::identity_creation::IdentityRefusal>
    {
        Ok(crate::identity_creation::ChangesHold::new(false))
    }

    async fn read(
        &self,
        _mob: &meerkat_mob::MobHandle,
        _requester: &crate::identity_creation::ChangeRequester,
        _read: crate::identity_creation::IdentityRead,
    ) -> Result<
        crate::identity_creation::IdentityReadAnswer,
        crate::identity_creation::IdentityRefusal,
    > {
        Err(crate::identity_creation::IdentityRefusal::new(
            crate::identity_creation::IdentityRefusalKind::ChangeDenied {
                change: crate::identity_creation::ChangeClass::Create,
            },
        ))
    }
}

/// The handler asks whose a change is before it asks the family, so that a
/// family which would tell cannot. A mob may be served by a family that is
/// not the launch's own, and such a family may say how a change ended to
/// whoever withdraws it. A person who views one agent by a rule that names
/// it, and so reads no other requester's operation, names another person's
/// operation by its id on a surface over such a family: the answer is what
/// an operation no decision holds answers, and the family is not asked. The
/// person's own operation is handed to the family.
#[tokio::test]
async fn the_handler_asks_whose_a_change_is_before_it_asks_the_family() {
    use crate::identity_creation::{
        ChangeRequester, IdentityRefusal, IdentityRefusalKind, OperationId,
    };
    use std::sync::atomic::Ordering;

    let temp = tempfile::tempdir().expect("tempdir");
    let host = launch_of_the_rows(&temp).await;
    let controller = AccessController::new(access_of_the_rows(true)).expect("access configuration");
    let view = controller.view_for_subject(Some(READER));
    let family = TellingFamily::default();
    let anothers =
        OperationId::for_request(&ChangeRequester::human(ANOTHER_PERSON).recorded(), "asked")
            .expect("a request id");
    let of_anothers = withdrawal_asked_of(
        &host,
        &family,
        ChangeRequester::human(A_PERSON),
        Some(&view),
        serde_json::json!({ "operation_id": anothers.as_str() }),
    )
    .await;
    let asked_of_anothers = family.withdrawals.load(Ordering::SeqCst);
    let of_its_own = withdrawal_asked_of(
        &host,
        &family,
        ChangeRequester::human(A_PERSON),
        Some(&view),
        serde_json::json!({ "request_id": "asked" }),
    )
    .await;
    let asked_in_all = family.withdrawals.load(Ordering::SeqCst);
    shut_down(&host, &[]).await;
    assert_eq!(
        asked_of_anothers, 0,
        "the family is not asked of another requester's operation: {of_anothers}"
    );
    assert!(
        of_anothers["result"].is_null(),
        "another requester's operation withdraws nothing: {of_anothers}"
    );
    assert_eq!(
        of_anothers["error"],
        as_an_answer_carries(&crate::rpc::identity_methods::refused(
            &IdentityRefusal::new(IdentityRefusalKind::DecisionNotFound)
        )),
        "another requester's operation answers what an operation no decision holds answers: \
         {of_anothers}"
    );
    assert_eq!(
        (asked_in_all, refusal_kind(&of_its_own)),
        (1, Some("decision_closed")),
        "the caller's own operation is handed to the family: {of_its_own}"
    );
}

/// The family itself asks whose a change is, whatever surface a withdrawal
/// came through. A person asks it on a surface that has no access view of
/// its caller, so that the surface reads that person every operation and
/// asks nothing first; and a signed-in person asks it through the door of
/// a Console whose access rules are not enforced, which asks nothing first
/// either. Named by its operation id, the host's change that its approver
/// rejected answers each exactly what an operation nobody asked answers.
/// The host's operator still reads how the change ended.
#[tokio::test]
async fn the_family_tells_a_requester_nothing_of_another_requesters_ended_change() {
    use meerkat_core::approval::decision::DecisionPhase;

    let temp = tempfile::tempdir().expect("tempdir");
    let (host, _roster, _definition, second_id) =
        two_mobs_whose_removals_a_person_decides(&temp).await;
    let created = scout_created_in(&host, None).await;
    let rejected = scout_changed_in(&host, None, "remove").await;
    let rejected_as = match held_by(&rejected) {
        Ok(decision_id) => match decided(&host, &decision_id, false).await {
            Ok(()) => phase_of(&host, &decision_id),
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    };
    let a_person = || crate::identity_creation::ChangeRequester::human(A_PERSON);
    let named = operation_of(&rejected);
    let of_the_rejected = withdrawal_asked_by(
        &host,
        a_person(),
        serde_json::json!({ "operation_id": named }),
    )
    .await;
    let of_its_own_nobody_asked = withdrawal_asked_by(
        &host,
        a_person(),
        serde_json::json!({ "request_id": "capability-rows-nobody-asked" }),
    )
    .await;
    let of_the_hosts_nobody_asked = withdrawal_asked_by(
        &host,
        a_person(),
        serde_json::json!({ "operation_id": of_its_requester_and_nobody_asked(&named) }),
    )
    .await;
    let by_the_operator = asked_of_the_family(
        &host,
        None,
        IDENTITY_WITHDRAW,
        serde_json::json!({ "operation_id": named }),
    )
    .await;
    // The same through the Console's door, to a signed-in person on a
    // Console whose access rules are not enforced.
    let app = console_as_the_host_stands(&host, "personal");
    let through_the_door = console_rpc(
        &app,
        STRANGER,
        IDENTITY_WITHDRAW,
        serde_json::json!({ "operation_id": named }),
    )
    .await;
    let its_own_through_the_door = console_rpc(
        &app,
        STRANGER,
        IDENTITY_WITHDRAW,
        serde_json::json!({ "request_id": "capability-rows-nobody-asked" }),
    )
    .await;
    shut_down(&host, &[&second_id]).await;
    assert!(created.is_ok(), "the agent is created: {created:?}");
    assert_eq!(
        refusal_kind(&of_its_own_nobody_asked),
        Some("decision_not_found"),
        "an operation nobody asked: {of_its_own_nobody_asked}"
    );
    for (what, answer) in [
        (
            "the host's operation that nobody asked",
            &of_the_hosts_nobody_asked,
        ),
        ("the host's change that was rejected", &of_the_rejected),
    ] {
        assert!(
            answer["result"].is_null(),
            "{what} withdraws nothing: {answer}"
        );
        assert_eq!(
            answer["error"], of_its_own_nobody_asked["error"],
            "{what} answers a person as an operation nobody asked: {answer}"
        );
    }
    assert_eq!(
        refusal_kind(&its_own_through_the_door),
        Some("decision_not_found"),
        "an operation nobody asked, through the Console's door: {its_own_through_the_door}"
    );
    assert!(
        through_the_door["result"].is_null(),
        "the host's change that was rejected withdraws nothing through the door: \
         {through_the_door}"
    );
    assert_eq!(
        through_the_door["error"], its_own_through_the_door["error"],
        "the host's change that was rejected answers a signed-in person on a Console that \
         enforces no access rule as an operation nobody asked: {through_the_door}"
    );
    assert_eq!(
        rejected_as,
        Ok(DecisionPhase::Rejected),
        "the host's removal of the scout had been rejected: {rejected:?}"
    );
    assert!(
        by_the_operator
            .as_ref()
            .is_err_and(|refusal| refusal.contains("decision_closed")),
        "the host's operator still reads how the change ended: {by_the_operator:?}"
    );
}

/// A person the host names as the proposer of a change does not withdraw
/// it. The host asks a removal and names a person as its proposer by that
/// person's principal key: the decision records that person as its
/// requester, and the change's operation id is the host's. Named by that
/// id, the change answers that person exactly what an operation nobody
/// asked answers, while it is held and once it has ended, and it stays
/// held: `proposer` is recorded and gives no authority, and whose a change
/// is is read from its operation id. The host's operator withdraws it.
#[tokio::test]
async fn a_person_the_host_names_as_proposer_does_not_withdraw_the_hosts_change() {
    use meerkat_core::approval::decision::DecisionPhase;

    let temp = tempfile::tempdir().expect("tempdir");
    let (host, _roster, _definition, second_id) =
        two_mobs_whose_removals_a_person_decides(&temp).await;
    let created = scout_created_in(&host, None).await;
    let read = asked_of_the_family(
        &host,
        None,
        IDENTITY_GET,
        serde_json::json!({ "name": SCOUT }),
    )
    .await;
    let proposed = match &read {
        Ok(read) => {
            asked_of_the_family(
                &host,
                None,
                IDENTITY_REMOVE,
                serde_json::json!({
                    "request_id": "proposed-by-a-person",
                    "name": SCOUT,
                    "expected_spec_digest": read["spec_digest"],
                    "proposer": A_PERSON,
                }),
            )
            .await
        }
        Err(error) => Err(error.clone()),
    };
    let recorded_for = held_by(&proposed).and_then(|decision_id| {
        decision_row(&host, &decision_id).map(|row| row.descriptor.requester.as_str().to_string())
    });
    let the_proposer = || crate::identity_creation::ChangeRequester::human(A_PERSON);
    let named = operation_of(&proposed);
    let while_held = withdrawal_asked_by(
        &host,
        the_proposer(),
        serde_json::json!({ "operation_id": named }),
    )
    .await;
    let held_still = held_by(&proposed).and_then(|decision_id| phase_of(&host, &decision_id));
    let of_its_own_nobody_asked = withdrawal_asked_by(
        &host,
        the_proposer(),
        serde_json::json!({ "request_id": "capability-rows-nobody-asked" }),
    )
    .await;
    let by_the_operator = asked_of_the_family(
        &host,
        None,
        IDENTITY_WITHDRAW,
        serde_json::json!({ "operation_id": named }),
    )
    .await;
    let once_ended = withdrawal_asked_by(
        &host,
        the_proposer(),
        serde_json::json!({ "operation_id": named }),
    )
    .await;
    shut_down(&host, &[&second_id]).await;
    assert!(created.is_ok(), "the agent is created: {created:?}");
    assert!(
        recorded_for.as_ref().is_ok_and(|requester| {
            requester.starts_with("principal:[\"human\",") && requester.contains("\"a-person\"")
        }),
        "the decision records the person the host named as its requester: {recorded_for:?}"
    );
    assert_eq!(
        refusal_kind(&of_its_own_nobody_asked),
        Some("decision_not_found"),
        "an operation nobody asked: {of_its_own_nobody_asked}"
    );
    for (when, answer) in [
        ("while it is held", &while_held),
        ("once it has ended", &once_ended),
    ] {
        assert!(
            answer["result"].is_null(),
            "the proposer withdraws nothing of the host's change {when}: {answer}"
        );
        assert_eq!(
            answer["error"], of_its_own_nobody_asked["error"],
            "the host's change answers its proposer as an operation nobody asked {when}: \
             {answer}"
        );
    }
    assert_eq!(
        held_still,
        Ok(DecisionPhase::Open),
        "the change stays held after its proposer's withdrawal"
    );
    assert!(
        by_the_operator.is_ok(),
        "the host's operator withdraws it: {by_the_operator:?}"
    );
}

/// The same of a change nobody decided in time. The host's removal of the
/// scout is held for a second and a half; its own withdrawal after that
/// ends it expired. Named by its operation id, it answers a caller who
/// views the scout by a rule that names it exactly what an operation nobody
/// asked answers.
#[tokio::test]
async fn another_requesters_expired_change_withdraws_as_one_nobody_asked() {
    use meerkat_core::approval::decision::DecisionPhase;

    let temp = tempfile::tempdir().expect("tempdir");
    let (mut host, _sessions) = launch_with_identities(&temp).await;
    decisions_kept_under(&mut host, temp.path(), a_person_decides_removals_soon());
    let created = scout_created_in(&host, None).await;
    let expired = scout_changed_in(&host, None, "remove").await;
    // The deadline is a second and a half after the hold.
    tokio::time::sleep(std::time::Duration::from_millis(1600)).await;
    let by_its_requester = asked_of_the_family(
        &host,
        None,
        IDENTITY_WITHDRAW,
        serde_json::json!({ "request_id": "remove-the-scout" }),
    )
    .await;
    let expired_as = held_by(&expired).and_then(|decision_id| phase_of(&host, &decision_id));
    let (app, _controller) = console_of_the_rows(&mut host, true);
    let of_the_expired = console_rpc(
        &app,
        READER,
        IDENTITY_WITHDRAW,
        serde_json::json!({ "operation_id": operation_of(&expired) }),
    )
    .await;
    let of_its_own_nobody_asked = console_rpc(
        &app,
        READER,
        IDENTITY_WITHDRAW,
        serde_json::json!({ "request_id": "capability-rows-nobody-asked" }),
    )
    .await;
    shut_down(&host, &[]).await;
    assert!(created.is_ok(), "the agent is created: {created:?}");
    assert_eq!(
        refusal_kind(&of_its_own_nobody_asked),
        Some("decision_not_found"),
        "an operation nobody asked: {of_its_own_nobody_asked}"
    );
    assert!(
        of_the_expired["result"].is_null(),
        "the host's change that expired withdraws nothing: {of_the_expired}"
    );
    assert_eq!(
        of_the_expired["error"], of_its_own_nobody_asked["error"],
        "the host's change that expired answers as an operation nobody asked: {of_the_expired}"
    );
    assert!(
        by_its_requester.is_err(),
        "its requester had withdrawn nothing after the deadline: {by_its_requester:?}"
    );
    assert_eq!(
        expired_as,
        Ok(DecisionPhase::Expired),
        "the host's removal of the scout had ended expired: {expired:?}"
    );
}

/// On a Console whose sign-in names no persons every caller is the host on
/// its console surface, so an operation asked there is no one caller's
/// own. A caller of it who views agents by a rule that names them reads no
/// such operation: the create the Console's administrator asked, which
/// made an agent that caller may not view, reads to it as one nobody asked,
/// and it withdraws nothing. It still reads the list of the agents it
/// views. A caller whose rule has no selector reads the Console's
/// operations, as before.
#[tokio::test]
async fn a_caller_who_is_no_signed_in_person_reads_no_operation_by_a_rule_that_names_agents() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = launch_of_the_rows(&temp).await;
    let (app, _controller) = console_under(&mut host, access_of_the_rows(true), "shared");
    let created = scout_and_ledger_created(&app).await;
    let by_the_request = serde_json::json!({ "request_id": "capability-rows-create" });
    let to_the_reader = console_rpc(&app, READER, IDENTITY_OPERATION, by_the_request.clone()).await;
    let to_the_viewer = console_rpc(&app, VIEWER, IDENTITY_OPERATION, by_the_request.clone()).await;
    let withdrawn_by_the_reader =
        console_rpc(&app, READER, IDENTITY_WITHDRAW, by_the_request).await;
    let listed_to_the_reader =
        console_rpc(&app, READER, IDENTITY_LIST, serde_json::json!({})).await;
    shut_down(&host, &[]).await;
    assert_eq!(created["result"]["outcome"], "done", "{created}");
    assert!(
        created["result"]["operation_id"].is_string(),
        "the create names its operation: {created}"
    );
    assert_eq!(
        to_the_reader["result"],
        serde_json::json!({
            "outcome": "unknown",
            "operation_id": created["result"]["operation_id"],
        }),
        "the Console's operation reads as one nobody asked to a caller who views by a rule \
         that names agents: {to_the_reader}"
    );
    assert_eq!(
        (
            &to_the_viewer["result"]["outcome"],
            &to_the_viewer["result"]["operation_id"]
        ),
        (
            &serde_json::json!("done"),
            &created["result"]["operation_id"]
        ),
        "a caller whose rule has no selector reads it, as before: {to_the_viewer}"
    );
    assert_eq!(
        refusal_kind(&withdrawn_by_the_reader),
        Some("decision_not_found"),
        "a caller who is no signed-in person withdraws nothing: {withdrawn_by_the_reader}"
    );
    assert_eq!(
        listed_names(&listed_to_the_reader["result"]),
        [SCOUT],
        "and it reads the list of the agents it views: {listed_to_the_reader}"
    );
}

/// A rule that selects a mob beside the launch mob admits its holder to
/// that mob's list and directory, and to no other mob's: the same caller
/// is refused the four methods for the launch mob, where no rule gives it
/// the view of an agent. Its directory of the mob names no profile: the
/// rule is one with a selector. The Console has one list of methods, so
/// that caller is listed the four. A caller whose rule names no mob reads
/// the launch mob's agents, as before.
#[tokio::test]
async fn a_rule_that_selects_a_mob_admits_its_holder_to_that_mobs_reads_and_to_no_other_mobs() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (mut host, second_id) = two_mobs_under_one_identity_policy(&temp).await;
    let app = console_of_persons_with_access(&mut host, &second_id);
    let of_its_mob = serde_json::json!({ "mob_id": second_id.to_string() });
    let listed_in_its_mob =
        console_rpc(&app, OF_THE_SECOND_MOB, IDENTITY_LIST, of_its_mob.clone()).await;
    let directory_of_its_mob =
        console_rpc(&app, OF_THE_SECOND_MOB, IDENTITY_DIRECTORY, of_its_mob).await;
    let mut for_the_launch_mob = Vec::new();
    for (method, params) in [
        (IDENTITY_LIST, serde_json::json!({})),
        (IDENTITY_DIRECTORY, serde_json::json!({})),
        (
            IDENTITY_OPERATION,
            serde_json::json!({ "request_id": "capability-rows-none" }),
        ),
        (
            IDENTITY_WITHDRAW,
            serde_json::json!({ "request_id": "capability-rows-none" }),
        ),
    ] {
        for_the_launch_mob.push((
            method,
            console_rpc(&app, OF_THE_SECOND_MOB, method, params).await,
        ));
    }
    let to_the_launch_mobs_person = console_rpc(
        &app,
        OF_THE_LAUNCH_MOB,
        IDENTITY_LIST,
        serde_json::json!({}),
    )
    .await;
    let listed = listed_to(&app, OF_THE_SECOND_MOB).await;
    shut_down(&host, &[&second_id]).await;
    assert_eq!(
        listed_names(&listed_in_its_mob["result"]),
        ["back", "desk"],
        "the caller reads the list of the mob its rule selects: {listed_in_its_mob}"
    );
    assert_eq!(
        (
            peer_names(&directory_of_its_mob["result"]),
            profile_names(&directory_of_its_mob["result"])
        ),
        (
            vec!["back".to_string(), "desk".to_string()],
            Some(Vec::new())
        ),
        "and its directory, with no profile: {directory_of_its_mob}"
    );
    for (method, answer) in &for_the_launch_mob {
        assert_eq!(
            refusal_of_the_rules(answer),
            the_view_refused(),
            "{method} for the launch mob, where no rule gives the caller an agent: {answer}"
        );
    }
    assert_eq!(
        listed_names(&to_the_launch_mobs_person["result"]),
        ["desk", "front"],
        "a caller whose rule names no mob reads the launch mob's agents: \
         {to_the_launch_mobs_person}"
    );
    assert_eq!(
        among(&listed, &OF_NO_ONE_AGENT),
        OF_NO_ONE_AGENT,
        "the Console has one list: a caller who views agents of some mob is listed the four: \
         {listed:?}"
    );
}

/// A deny of the view decides these reads as it decides the read of an
/// agent. One with no selector refuses the view of every agent, so its
/// caller is refused the list and is not listed the four methods, whatever
/// rule gives it the view of an agent. One that has a selector is not read
/// when the request is admitted: its caller is listed the four and reads a
/// list of the agents the deny leaves it, here none.
#[tokio::test]
async fn a_deny_of_the_view_with_no_selector_refuses_the_reads_that_name_no_agent() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = launch_of_the_rows(&temp).await;
    let (app, _controller) = console_of_the_rows(&mut host, true);
    let created = scout_and_ledger_created(&app).await;
    let to_the_barred = console_rpc(
        &app,
        BARRED_FROM_VIEWING,
        IDENTITY_LIST,
        serde_json::json!({}),
    )
    .await;
    let to_the_kept = console_rpc(
        &app,
        KEPT_FROM_VIEWING_EVERY_NAME,
        IDENTITY_LIST,
        serde_json::json!({}),
    )
    .await;
    let listed_to_the_barred = listed_to(&app, BARRED_FROM_VIEWING).await;
    let listed_to_the_kept = listed_to(&app, KEPT_FROM_VIEWING_EVERY_NAME).await;
    shut_down(&host, &[]).await;
    assert_eq!(created["result"]["outcome"], "done", "{created}");
    assert_eq!(
        refusal_of_the_rules(&to_the_barred),
        the_view_refused(),
        "a deny with no selector refuses the list: {to_the_barred}"
    );
    assert_eq!(
        among(&listed_to_the_barred, &OF_NO_ONE_AGENT),
        Vec::<&str>::new(),
        "and keeps the four off the list: {listed_to_the_barred:?}"
    );
    assert_eq!(
        to_the_kept["result"]["agents"],
        serde_json::json!([]),
        "a deny that has a selector leaves its caller admitted, to the agents it leaves: \
         {to_the_kept}"
    );
    assert_eq!(
        among(&listed_to_the_kept, &OF_NO_ONE_AGENT),
        OF_NO_ONE_AGENT,
        "and the four listed: {listed_to_the_kept:?}"
    );
}

/// The four methods are listed to a caller who views some agent, by a rule
/// that names agents as by one with no selector, and to no caller no rule
/// gives the view: one no rule names, and one who may create agents and
/// views none.
#[tokio::test]
async fn the_reads_that_name_no_agent_are_listed_to_a_caller_who_views_some_agent() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = launch_of_the_rows(&temp).await;
    let (app, _controller) = console_of_the_rows(&mut host, true);
    let mut listed = Vec::new();
    for person in [READER, KEEPER, VIEWER, STRANGER, MAKER] {
        listed.push((person, listed_to(&app, person).await));
    }
    shut_down(&host, &[]).await;
    for (person, listed) in listed {
        let views_some_agent = [READER, KEEPER, VIEWER].contains(&person);
        assert_eq!(
            among(&listed, &OF_NO_ONE_AGENT),
            if views_some_agent {
                OF_NO_ONE_AGENT.to_vec()
            } else {
                Vec::new()
            },
            "{person}: {listed:?}"
        );
    }
}

/// The reference application of `host` as a console that is given no
/// access configuration of its own: it reads the one `host` has, and none
/// where `host` has none. Its sign-in's `accounts` are `accounts`, for the
/// rows' administrator, [`STRANGER`] and [`READER`].
fn console_as_the_host_stands(host: &UnifiedRuntime, accounts: &str) -> axum::Router {
    let decisions = crate::console_auth_config::parse_console_auth_config(&serde_json::json!({
        "shared_secret": SIGNING_SECRET,
        "accounts": accounts,
        "email_allowlist": [ADMIN, STRANGER, READER],
    }))
    .expect("console sign-in configuration");
    host.build_reference_app_router(decisions)
}

/// A Console that enforces no rule answers the reads that name no agent as
/// it did, whole. On one whose access rules are not enforced, on one with
/// no access configuration, and on such a one whose sign-in names no
/// persons, a caller no rule names and a caller a rule gives the view of
/// one agent each read every agent of the list and of the directory, the
/// mob's profiles, and by its operation id the operation another caller
/// asked. The rules cut an answer only where they are enforced.
#[tokio::test]
async fn a_console_that_enforces_no_rule_answers_the_reads_that_name_no_agent_whole() {
    let every_agent = ["desk", "front", LEDGER, SCOUT];
    for (console, has_the_rules, accounts) in [
        ("rules that are not enforced", true, "personal"),
        ("no access configuration", false, "personal"),
        (
            "no access configuration and a sign-in that names no persons",
            false,
            "shared",
        ),
    ] {
        let temp = tempfile::tempdir().expect("tempdir");
        let mut host = launch_of_the_rows(&temp).await;
        let app = if has_the_rules {
            console_under(&mut host, access_of_the_rows(false), accounts).0
        } else {
            console_as_the_host_stands(&host, accounts)
        };
        let created = scout_and_ledger_created(&app).await;
        let by_the_operation =
            serde_json::json!({ "operation_id": created["result"]["operation_id"] });
        let mut answers = Vec::new();
        for person in [STRANGER, READER] {
            answers.push((
                person,
                console_rpc(&app, person, IDENTITY_LIST, serde_json::json!({})).await,
                console_rpc(&app, person, IDENTITY_DIRECTORY, serde_json::json!({})).await,
                console_rpc(&app, person, IDENTITY_OPERATION, by_the_operation.clone()).await,
            ));
        }
        shut_down(&host, &[]).await;
        assert_eq!(created["result"]["outcome"], "done", "{console}: {created}");
        assert!(
            created["result"]["operation_id"].is_string(),
            "{console}: the create names its operation: {created}"
        );
        for (person, list, directory, operation) in answers {
            assert_eq!(
                listed_names(&list["result"]),
                every_agent,
                "{console}, {person}: the list names every agent: {list}"
            );
            assert_eq!(
                peer_names(&directory["result"]),
                every_agent,
                "{console}, {person}: the directory names every agent: {directory}"
            );
            assert_eq!(
                profile_names(&directory["result"]),
                Some(vec!["worker".to_string()]),
                "{console}, {person}: and the mob's profiles: {directory}"
            );
            assert_eq!(
                (
                    &operation["result"]["outcome"],
                    &operation["result"]["operation_id"]
                ),
                (
                    &serde_json::json!("done"),
                    &created["result"]["operation_id"]
                ),
                "{console}, {person}: the operation another caller asked is read by its id: \
                 {operation}"
            );
        }
    }
}

/// The preview of the mob's next start names no agent either, and is not
/// one of the four: the door judges it on no agent, as it was written, so a
/// caller who views agents by a rule that names them is refused it and is
/// not listed it. Whether it is to follow the list is not decided.
#[tokio::test]
async fn the_launch_preview_is_not_served_to_a_caller_who_views_agents_by_a_rule_that_names_them() {
    use crate::rpc::identity_methods::IDENTITY_LAUNCH_PREVIEW;

    let temp = tempfile::tempdir().expect("tempdir");
    let mut host = launch_of_the_rows(&temp).await;
    let (app, _controller) = console_of_the_rows(&mut host, true);
    let to_the_reader =
        console_rpc(&app, READER, IDENTITY_LAUNCH_PREVIEW, serde_json::json!({})).await;
    let listed_to_the_reader = listed_to(&app, READER).await;
    shut_down(&host, &[]).await;
    assert_eq!(
        refusal_of_the_rules(&to_the_reader),
        the_view_refused(),
        "{to_the_reader}"
    );
    assert!(
        !listed_to_the_reader.contains(IDENTITY_LAUNCH_PREVIEW),
        "{listed_to_the_reader:?}"
    );
}
