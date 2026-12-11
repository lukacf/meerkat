//! The callers a console keeps apart from other people. A console that can
//! identify a person keeps every caller who is not an administrator apart
//! from the others, and only a console that says it identifies nobody has
//! one operator who is not kept apart. Each route that takes a view for a
//! caller it did not identify states its console's own answer, and a view
//! taken with no console to ask is kept apart.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use serde_json::json;

use super::console_private_side_chat_tests::{
    ALICE, ROOT, TestResult, alice_claims, bearer as person_bearer, bob_claims, enforced_console,
    everyone_drives_every_agent, fork_on_console, root_claims,
};
use super::console_side_chat_tests::{persistent_gateway_runtime_in, seeded_member};
use super::console_token_lapse_tests::console_rpc_as;
use super::console_viewer_resolver_tests::{BOB, CAROL, bearer, decisions, rules_off, with_no_key};
use super::*;
use crate::access::{
    ACTION_AGENT_SEND, ACTION_GATING_VIEW, AccessControlConfig, AccessEffect, AccessRule,
    AgentResourceAttributes, CapturedLineageLink, PRIVATE_TO_LABEL,
};
use crate::auth::session_fence::ConsoleSessionFences;
use crate::console_aggregator::{
    AllowAllConsoleVisibilityPolicy, ConsoleFrameSource, ConsoleFrameSourceKind,
    ConsoleFrameStatus, ConsoleTimelineQuery, MetaConsoleAggregator, NewConsoleFrame,
    timeline_frame_visible_to,
};

/// A console where sign-in is optional, and whether it can identify a
/// person: it can with an access controller and a key a token verifies
/// against, and with nothing less.
struct OpenConsole {
    name: &'static str,
    decisions: RuntimeDecisionState,
    access: Option<AccessController>,
    identifies_people: bool,
}

/// The consoles where sign-in is optional. Carol is the one administrator of
/// each access controller, and its rules are off.
fn open_consoles() -> Vec<OpenConsole> {
    let open = decisions(false);
    let controller = || Some(AccessController::new(rules_off()).expect("access controller"));
    vec![
        OpenConsole {
            name: "an access controller and a key that verifies a token",
            decisions: open.clone(),
            access: controller(),
            identifies_people: true,
        },
        OpenConsole {
            name: "an access controller and no key",
            decisions: with_no_key(open.clone()),
            access: controller(),
            identifies_people: false,
        },
        OpenConsole {
            name: "a key and no access controller",
            decisions: open.clone(),
            access: None,
            identifies_people: false,
        },
        OpenConsole {
            name: "no key and no access controller",
            decisions: with_no_key(open),
            access: None,
            identifies_people: false,
        },
    ]
}

/// The audience a stream route takes for a request with `headers`.
fn stream_audience(
    decisions: Option<&RuntimeDecisionState>,
    access: Option<&AccessController>,
    headers: &HeaderMap,
) -> AccessView {
    let Ok(caller) = crate::http_sse::sse_access_context(
        decisions,
        &ConsoleSessionFences::detached(),
        access,
        headers,
        &Uri::from_static("/console/gating/stream"),
    ) else {
        panic!("the stream route admits the request");
    };
    caller.audience
}

/// The audience the console's own routes take for a request with `headers`.
fn request_audience(console: &OpenConsole, headers: &HeaderMap) -> AccessView {
    console_request_auth_context_for(
        &console.decisions,
        &ConsoleSessionFences::detached(),
        console.access.as_ref(),
        headers,
        &Uri::from_static("/console/timeline"),
    )
    .expect("the console admits the request")
    .audience
}

/// What the three rules for a kept-apart caller answer `view`: whether it is
/// kept apart, whether it reads a record with no captured member attributes,
/// and whether a member the console does not know is withheld from it.
fn kept_apart_rules(view: &AccessView) -> (bool, bool, bool) {
    (
        view.kept_apart_from_other_people(),
        view.can_view_uncaptured_member("ghost"),
        view.withholds_unknown_member("ghost"),
    )
}

/// Every route that takes a view for a caller it did not identify states
/// what its own console is: on a console that can identify a person the
/// caller who sent no token is kept apart like every person who is not an
/// administrator, and on a console that can identify nobody it is the one
/// operator. The console's routes, the event streams and the view a stream
/// takes again after a policy change all give the same answer, and a stream
/// route with no console configuration, which has nothing to state, keeps
/// its caller apart.
#[test]
fn every_route_tells_the_caller_it_did_not_identify_by_its_console() {
    let no_token = HeaderMap::new();
    for console in open_consoles() {
        let name = console.name;
        let request = request_audience(&console, &no_token);
        let stream = stream_audience(Some(&console.decisions), console.access.as_ref(), &no_token);
        let expected = if console.identifies_people {
            (true, false, true)
        } else {
            (false, true, false)
        };
        for (route, view) in [
            ("the console's routes", &request),
            ("the stream routes", &stream),
            ("a stream's view taken again", &stream.refreshed()),
        ] {
            assert!(view.subject().is_none(), "{name}, {route}");
            assert_eq!(
                kept_apart_rules(view),
                expected,
                "{name}: the caller with no token on {route} (kept apart, reads a record with \
                 no captured attributes, is withheld an unknown member)"
            );
        }
        if !console.identifies_people {
            continue;
        }
        // The people such a console identifies, on every route: a person is
        // kept apart, the administrator is not.
        for (route, person, admin) in [
            (
                "the console's routes",
                request_audience(&console, &bearer(BOB)),
                request_audience(&console, &bearer(CAROL)),
            ),
            (
                "the stream routes",
                stream_audience(
                    Some(&console.decisions),
                    console.access.as_ref(),
                    &bearer(BOB),
                ),
                stream_audience(
                    Some(&console.decisions),
                    console.access.as_ref(),
                    &bearer(CAROL),
                ),
            ),
        ] {
            assert_eq!(person.subject(), Some(BOB), "{name}, {route}");
            assert_eq!(
                kept_apart_rules(&person),
                (true, false, true),
                "{name}, {route}"
            );
            assert!(admin.is_admin(), "{name}, {route}");
            assert_eq!(
                kept_apart_rules(&admin),
                (false, true, false),
                "{name}, {route}"
            );
        }
    }

    // A stream route with no console configuration cannot say what its
    // console is: its caller is kept apart, with a controller or without.
    for access in [
        None,
        Some(AccessController::new(rules_off()).expect("access controller")),
    ] {
        let view = stream_audience(None, access.as_ref(), &no_token);
        assert_eq!(
            kept_apart_rules(&view),
            (true, false, true),
            "a stream route with no console configuration (controller: {})",
            access.is_some()
        );
    }
}

/// A route that takes no audience from the Console (an embedder's own REST
/// route for the experience) tells the caller it did not identify by the
/// same answer as the Console's routes, and identifies the person a
/// volunteered token names only on a console that can identify a person.
/// The console the stock console gateway serves when it is launched with no
/// auth configuration trusts no key, so it identifies nobody, with an
/// access controller too; one that requires sign-in identifies its people.
#[test]
fn a_route_with_no_console_audience_asks_the_same_console() {
    let fences = ConsoleSessionFences::detached();
    let experience = |query: &str| crate::runtime::ConsoleRestJsonRequest {
        method: "GET".to_string(),
        path: format!("/console/experience{query}"),
        auth: None,
    };
    for console in open_consoles() {
        let name = console.name;
        let view = crate::runtime::console_rest_route_view(
            &console.decisions,
            &fences,
            &experience(""),
            None,
            console.access.as_ref(),
        );
        assert!(view.subject().is_none(), "{name}");
        assert_eq!(
            kept_apart_rules(&view),
            if console.identifies_people {
                (true, false, true)
            } else {
                (false, true, false)
            },
            "{name}: the caller with no token on a route with no console audience"
        );
        // The same request with a person's token in its query.
        let token = bearer(BOB)
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .expect("a bearer token")
            .to_string();
        let volunteered = crate::runtime::console_rest_route_view(
            &console.decisions,
            &fences,
            &experience(&format!("?auth_token={token}")),
            None,
            console.access.as_ref(),
        );
        if console.identifies_people {
            assert_eq!(volunteered.subject(), Some(BOB), "{name}");
            assert_eq!(
                kept_apart_rules(&volunteered),
                (true, false, true),
                "{name}"
            );
        } else {
            assert!(
                volunteered.subject().is_none(),
                "{name}: a console that identifies nobody resolves no token"
            );
            assert_eq!(
                kept_apart_rules(&volunteered),
                (false, true, false),
                "{name}"
            );
        }
    }

    // The stock console gateway's console with no auth configuration.
    let local = RuntimeDecisionState::local_console(
        crate::ConsolePolicy {
            require_app_auth: false,
            ..crate::ConsolePolicy::default()
        },
        None,
    );
    let controller = AccessController::new(rules_off()).expect("access controller");
    for access in [None, Some(&controller)] {
        assert!(
            !crate::runtime::console_identifies_people(&local, access),
            "a local console identifies nobody (controller: {})",
            access.is_some()
        );
        let operator = console_request_auth_context_for(
            &local,
            &fences,
            access,
            &HeaderMap::new(),
            &Uri::from_static("/console/timeline"),
        )
        .expect("the console admits its operator")
        .audience;
        assert_eq!(kept_apart_rules(&operator), (false, true, false));
    }
    let mut signed_in = local;
    signed_in.console.require_app_auth = true;
    assert!(crate::runtime::console_identifies_people(&signed_in, None));
}

/// An access configuration that grants every caller every agent action and
/// `gating.view`, with a deny on agents labelled `tier = restricted` when
/// `with_deny`.
fn grants_every_caller(with_deny: bool) -> AccessControlConfig {
    let mut rules = vec![AccessRule {
        id: "every-caller".to_string(),
        actions: vec!["agent.*".to_string(), ACTION_GATING_VIEW.to_string()],
        agents: vec!["*".to_string()],
        ..AccessRule::default()
    }];
    if with_deny {
        rules.push(AccessRule {
            id: "deny-restricted".to_string(),
            effect: AccessEffect::Deny,
            actions: vec!["agent.*".to_string()],
            match_labels: BTreeMap::from([("tier".to_string(), "restricted".to_string())]),
            ..AccessRule::default()
        });
    }
    AccessControlConfig {
        enabled: true,
        admins: vec![CAROL.to_string()],
        rules,
        ..AccessControlConfig::default()
    }
}

fn member(identity: &str, labels: &[(&str, &str)]) -> AgentResourceAttributes {
    AgentResourceAttributes {
        identity: identity.to_string(),
        agent_id: None,
        role: Some("worker".to_string()),
        labels: labels
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect(),
    }
}

/// Only the three rules for a kept-apart caller read what a view says of its
/// console. Every other decision a view gives (whether rules are enforced,
/// an action, an action on an agent, whether an agent is hidden or known, a
/// record with captured member attributes, administration) is the same for a
/// caller with no token whether its console is said to identify people or
/// nobody. So the places that take a view with no console to ask (the stock
/// send gate for a host's viewer, a scheduled send, the access status and
/// administration reads, a topology plan, a held decision) decide exactly
/// what they decided before such a view was kept apart.
#[tokio::test]
async fn only_the_kept_apart_rules_read_what_a_view_says_of_its_console() -> TestResult {
    for (rules, config) in [
        ("rules off", rules_off()),
        ("every caller granted", grants_every_caller(false)),
        (
            "every caller granted, one deny by label",
            grants_every_caller(true),
        ),
    ] {
        let controller = AccessController::new(config).expect("access controller");
        controller.record_agent_attributes(member("alpha", &[]));
        controller.record_agent_attributes(member("vault", &[("tier", "restricted")]));
        controller.record_agent_attributes(member("side", &[(PRIVATE_TO_LABEL, "someone-else")]));
        let unstated = controller.view_for_caller(None, None);
        let identifying = controller.view_for_caller(None, None).on_console(true);
        let operator = controller.view_for_caller(None, None).on_console(false);

        let decisions_of = |view: &AccessView| {
            let mut answers = vec![
                ("enforced".to_string(), view.enforced()),
                ("gating.view".to_string(), view.allows(ACTION_GATING_VIEW)),
                (
                    "agent.send anywhere".to_string(),
                    view.may_perform_anywhere(ACTION_AGENT_SEND),
                ),
                ("can administer".to_string(), view.can_administer()),
                ("is admin".to_string(), view.is_admin()),
            ];
            for agent in ["alpha", "vault", "side", "ghost"] {
                answers.push((format!("view {agent}"), view.can_view_agent(agent)));
                answers.push((
                    format!("send {agent}"),
                    view.allows_agent(ACTION_AGENT_SEND, agent),
                ));
                answers.push((format!("hides {agent}"), view.hides_agent(agent)));
                answers.push((format!("knows {agent}"), view.knows_agent(agent)));
                let labels: &[(&str, &str)] = match agent {
                    "vault" => &[("tier", "restricted")],
                    "side" => &[(PRIVATE_TO_LABEL, "someone-else")],
                    _ => &[],
                };
                answers.push((
                    format!("captured record of {agent}"),
                    view.can_view_captured_member(&[CapturedLineageLink {
                        identity: agent.to_string(),
                        attributes: Some(member(agent, labels)),
                    }]),
                ));
            }
            answers
        };
        let answers = decisions_of(&unstated);
        assert_eq!(
            answers,
            decisions_of(&identifying),
            "{rules}: no other decision reads the console"
        );
        assert_eq!(
            answers,
            decisions_of(&operator),
            "{rules}: no other decision reads the console"
        );
        // Sanity of the fixture: the decisions above do tell agents apart.
        assert!(
            answers.contains(&("view alpha".to_string(), true))
                && answers.contains(&("hides side".to_string(), true))
                && answers.contains(&("view side".to_string(), false))
                && answers.contains(&("knows ghost".to_string(), false)),
            "{rules}: {answers:?}"
        );

        // The three rules that do read it.
        assert_eq!(kept_apart_rules(&unstated), (true, false, true), "{rules}");
        assert_eq!(
            kept_apart_rules(&identifying),
            (true, false, true),
            "{rules}"
        );
        assert_eq!(
            kept_apart_rules(&operator),
            (
                false,
                !operator.has_deny_undecidable_by_identity("agent.view", "ghost"),
                false
            ),
            "{rules}"
        );

        // The access status and administration reads take the caller's view
        // again with no console to ask: their answers hold none of the three.
        let status = access_status_result(Some(&controller), Some(&operator));
        assert_eq!(
            status,
            access_status_result(Some(&controller), Some(&identifying)),
            "{rules}"
        );
        assert_eq!(status["is_admin"], json!(false), "{rules}");
        assert_eq!(status["can_administer"], json!(false), "{rules}");
        assert!(controller.admin_config(None).is_err(), "{rules}");
        let held = controller.decision_fence(None, None);
        assert_eq!(held.enforced(), unstated.enforced(), "{rules}");
        assert_eq!(
            held.can_view_agent_in(None, "alpha"),
            unstated.can_view_agent("alpha"),
            "{rules}"
        );
        assert!(!held.can_view_agent_in(None, "side"), "{rules}");
    }

    // The stock send gate for a host's viewer the console did not identify,
    // on a console with no access controller: the gate takes the viewer's
    // audience with no console to ask, and a target the console does not
    // know is not withheld by it.
    let precheck = ConsoleSendPrecheck::new(decisions(false), None, None);
    let viewer = ConsoleViewerContext {
        principal: None,
        service_identity: false,
        access_view: None,
        human: None,
    };
    assert!(
        precheck.check(&viewer, "ghost").await.is_ok(),
        "the send gate decides a viewer with no stated console as before"
    );
    Ok(())
}

/// A member status read names a member under the console's rule for a
/// member its records do not hold. A signed-in person, who is kept apart
/// from other people, is answered for such a name as for a name no member
/// holds, in a read of one member's status, in a read of one member's row
/// and in a mob status read that names members. A named administrator and
/// the one operator of a console that identifies nobody are kept from
/// nothing. A member the records hold is read by all three.
#[test]
fn a_member_status_read_keeps_a_member_the_records_do_not_hold_from_a_caller_kept_apart() {
    /// Whether a status read of `member` by `method` reaches that member
    /// for `view`, or is answered as a read of a name no member holds.
    fn reaches(view: &AccessView, method: &str, member: &str) -> bool {
        let asked = if method == "meta/mob_status" {
            json!({ "members": [member] })
        } else {
            json!({ "member_id": member })
        };
        let mut params = asked.clone();
        console_rpc_resolve_members(Some(view), method, &mut params)
            .expect("a member a method reads is never refused");
        params == asked
    }
    let controller = AccessController::new(grants_every_caller(false)).expect("access controller");
    controller.record_agent_attributes(member("alpha", &[]));
    let person = controller
        .view_for_caller(Some(BOB), Some("bob-key"))
        .on_console(true);
    let administrator = controller
        .view_for_caller(Some(CAROL), None)
        .on_console(true);
    let operator = controller.view_for_caller(None, None).on_console(false);
    assert!(
        person.withholds_unknown_member("ghost")
            && !administrator.withholds_unknown_member("ghost")
            && !operator.withholds_unknown_member("ghost"),
        "control: the rule for a member the records do not hold keeps the person apart and \
         neither the administrator nor the operator"
    );
    let mut wrong = Vec::new();
    let mut compared = 0usize;
    for method in ["meta/member_status", "meta/mob_status", "meta/get_member"] {
        for (who, view, held_apart) in [
            ("a signed-in person", &person, true),
            ("a named administrator", &administrator, false),
            (
                "the operator of a console that identifies nobody",
                &operator,
                false,
            ),
        ] {
            compared += 2;
            if reaches(view, method, "ghost") == held_apart {
                wrong.push(format!(
                    "{method}: {who} reaches a member the records do not hold: {held_apart}"
                ));
            }
            if !reaches(view, method, "alpha") {
                wrong.push(format!(
                    "control, {method}: {who} does not reach a member the records hold"
                ));
            }
        }
    }
    println!("ROW: {compared} reads compared, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Every read of one member or one identity by its name names it under the
/// console's rule for a member its records do not hold, as the status reads
/// do. A signed-in person, who is kept apart from other people, is answered
/// for such a name as for a name no member holds: by the reads of a member's
/// health, its send status, its completion cursor and its wait for a
/// completion; by the reads of an identity's status, its inspection, its
/// registered specification, its resolved tools and its routing status; and
/// by the console's own inspection of an identity. A named administrator
/// and the one operator of a console that identifies nobody are kept from
/// nothing. A member the records hold is read by all three. The row asks
/// the member resolution, under the field each kind of read names its
/// subject by.
#[test]
fn a_by_name_member_read_keeps_a_member_the_records_do_not_hold_from_a_caller_kept_apart() {
    /// Whether a read of `member` by `method`, named under `field`, reaches
    /// that member for `view`, or is answered as a read of a name no member
    /// holds.
    fn reaches(view: &AccessView, method: &str, field: &str, member: &str) -> bool {
        let asked = json!({ field: member });
        let mut params = asked.clone();
        console_rpc_resolve_members(Some(view), method, &mut params)
            .expect("a member a method reads is never refused");
        params == asked
    }
    let controller = AccessController::new(grants_every_caller(false)).expect("access controller");
    controller.record_agent_attributes(member("alpha", &[]));
    let person = controller
        .view_for_caller(Some(BOB), Some("bob-key"))
        .on_console(true);
    let administrator = controller
        .view_for_caller(Some(CAROL), None)
        .on_console(true);
    let operator = controller.view_for_caller(None, None).on_console(false);
    let kinds = [
        (
            "a read of a member",
            "member_id",
            &[
                "meta/member_health",
                "meta/send_status",
                "meta/completion_cursor",
                "meta/wait_for_completion",
            ][..],
        ),
        (
            "a read of an identity",
            "identity",
            &[
                "meta/status_identity",
                "meta/inspect_identity",
                "meta/registered_spec",
                "meta/identity/resolved_tools",
                "meta/identity/routing_status",
            ][..],
        ),
        (
            "the console's inspection of an identity",
            "identity",
            &["meta/console/inspect_identity"][..],
        ),
    ];
    let mut wrong = Vec::new();
    let mut compared = 0usize;
    for (kind, field, methods) in kinds {
        let mut wrong_of_kind = 0usize;
        for method in methods {
            for (who, view, held_apart) in [
                ("a signed-in person", &person, true),
                ("a named administrator", &administrator, false),
                (
                    "the operator of a console that identifies nobody",
                    &operator,
                    false,
                ),
            ] {
                compared += 2;
                if reaches(view, method, field, "ghost") == held_apart {
                    wrong_of_kind += 1;
                    wrong.push(format!(
                        "{method}: {who} reaches a member the records do not hold: {held_apart}"
                    ));
                }
                if !reaches(view, method, field, "alpha") {
                    wrong_of_kind += 1;
                    wrong.push(format!(
                        "control, {method}: {who} does not reach a member the records hold"
                    ));
                }
            }
        }
        println!(
            "ROW: {kind}: {} methods, {wrong_of_kind} wrong",
            methods.len()
        );
    }
    println!("ROW: {compared} reads compared, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Four more kinds of read name one member or one identity by its name, and
/// they name it under the same rule: the read of what a member was sent
/// (its inbox), the reads of an identity's tool grants and of their audit,
/// the read of a member's tool declaration, and the read of a member's peer
/// info. A signed-in person, who is kept apart from other people, is
/// answered for a name the console's records do not hold as for a name no
/// member holds. A named administrator and the one operator of a console
/// that identifies nobody are kept from nothing. A member the records hold
/// is read by all three. The row asks the member resolution, under the
/// field each kind of read names its subject by.
#[test]
fn a_further_by_name_read_keeps_a_member_the_records_do_not_hold_from_a_caller_kept_apart() {
    /// Whether a read of `member` by `method`, named under `field`, reaches
    /// that member for `view`, or is answered as a read of a name no member
    /// holds.
    fn reaches(view: &AccessView, method: &str, field: &str, member: &str) -> bool {
        let asked = json!({ field: member });
        let mut params = asked.clone();
        console_rpc_resolve_members(Some(view), method, &mut params)
            .expect("a member a method reads is never refused");
        params == asked
    }
    let controller = AccessController::new(grants_every_caller(false)).expect("access controller");
    controller.record_agent_attributes(member("alpha", &[]));
    let person = controller
        .view_for_caller(Some(BOB), Some("bob-key"))
        .on_console(true);
    let administrator = controller
        .view_for_caller(Some(CAROL), None)
        .on_console(true);
    let operator = controller.view_for_caller(None, None).on_console(false);
    let kinds = [
        (
            "a read of a member's inbox",
            "identity",
            &["meta/member_inbox"][..],
        ),
        (
            "a read of an identity's tool grants",
            "identity",
            &[
                crate::rpc::tool_grant_methods::TOOL_GRANTS_LIST,
                crate::rpc::tool_grant_methods::TOOL_GRANTS_AUDIT,
            ][..],
        ),
        (
            "a read of a member's tool declaration",
            "agent_identity",
            &[crate::rpc::mob_methods::MEMBER_TOOL_DECLARATION][..],
        ),
        (
            "a read of a member's peer info",
            "member_id",
            &["meta/cross_mob/peer_info"][..],
        ),
    ];
    let mut wrong = Vec::new();
    let mut compared = 0usize;
    for (kind, field, methods) in kinds {
        let mut wrong_of_kind = 0usize;
        for method in methods {
            for (who, view, held_apart) in [
                ("a signed-in person", &person, true),
                ("a named administrator", &administrator, false),
                (
                    "the operator of a console that identifies nobody",
                    &operator,
                    false,
                ),
            ] {
                compared += 2;
                if reaches(view, method, field, "ghost") == held_apart {
                    wrong_of_kind += 1;
                    wrong.push(format!(
                        "{method}: {who} reaches a member the records do not hold: {held_apart}"
                    ));
                }
                if !reaches(view, method, field, "alpha") {
                    wrong_of_kind += 1;
                    wrong.push(format!(
                        "control, {method}: {who} does not reach a member the records hold"
                    ));
                }
            }
        }
        println!(
            "ROW: {kind}: {} methods, {wrong_of_kind} wrong",
            methods.len()
        );
    }
    println!("ROW: {compared} reads compared, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A stored frame under `identity` that holds `canary` and carries no
/// member witness.
fn no_witness_frame(identity: &str, canary: &str) -> NewConsoleFrame {
    NewConsoleFrame {
        mob_id: None,
        id: None,
        dedupe_key: format!("kept-apart-row:{identity}:{canary}"),
        timestamp_ms: 2_000,
        runtime_key: "kept-apart".to_string(),
        identity: identity.to_string(),
        conversation_id: Some(identity.to_string()),
        session_id: None,
        kind: "user_input".to_string(),
        status: ConsoleFrameStatus::Completed,
        payload: json!({ "content": canary }),
        source: ConsoleFrameSource {
            member_provenance: None,
            kind: ConsoleFrameSourceKind::ConsoleEvent,
            source_cursor: None,
        },
        source_event_id: Some(format!("kept-apart-row:{identity}:{canary}")),
        interaction_id: None,
        turn_id: None,
        run_id: None,
        parent_frame_id: None,
        caused_by_frame_id: None,
    }
}

/// Retire `member` and wait until it has left the roster.
async fn leaves(runtime: &MobRuntime, member: &str) -> TestResult {
    let identity = AgentIdentity::from(member);
    runtime.handle().retire(identity.clone()).await?;
    for _ in 0..100 {
        if runtime.handle().get_member(&identity).await?.is_none() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("{member} is still on the roster").into())
}

/// Whether the console knows `identity` for `view`, and whether `view` reads
/// a frame stored under it with no witness.
async fn knows_and_reads(view: &AccessView, identity: &str) -> (bool, bool) {
    let frame = MetaConsoleAggregator::in_memory()
        .store()
        .append_if_absent(no_witness_frame(identity, "no-witness-record"))
        .await
        .expect("the frame is stored")
        .frame;
    (
        view.knows_agent(identity),
        timeline_frame_visible_to(view, &frame),
    )
}

/// What a console with sign-in left behind: the state directory of its mob,
/// which holds the shared member `alpha` and held `alpha-side`, a side chat
/// private to the person who forked it, and `beta`, an ordinary member, with
/// the session each of the two ran on. Both ended before the console
/// stopped.
struct LeftBehind {
    state: tempfile::TempDir,
    side_chat_session: meerkat_core::types::SessionId,
    beta_session: meerkat_core::types::SessionId,
}

/// The session `member` runs on.
async fn session_of(
    runtime: &MobRuntime,
    member: &str,
) -> Result<meerkat_core::types::SessionId, Box<dyn std::error::Error + Send + Sync>> {
    runtime
        .handle()
        .get_member(&AgentIdentity::from(member))
        .await?
        .and_then(|entry| entry.bridge_session_id().cloned())
        .ok_or_else(|| format!("{member} has a session").into())
}

async fn state_after_a_console_with_sign_in(
    mob: &str,
) -> Result<LeftBehind, Box<dyn std::error::Error + Send + Sync>> {
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), mob, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    seeded_member(&runtime, "worker", "beta", &[]).await?;
    let app = console_json_router_with_state(enforced_console(
        &runtime,
        Some(everyone_drives_every_agent()),
    ));
    let forked = fork_on_console(
        &app,
        Some(&person_bearer(alice_claims())),
        "alpha",
        "alpha-side",
    )
    .await;
    assert!(forked["error"].is_null(), "{forked:#}");
    drop(app);
    let side_chat_session = session_of(&runtime, "alpha-side").await?;
    let beta_session = session_of(&runtime, "beta").await?;
    leaves(&runtime, "alpha-side").await?;
    leaves(&runtime, "beta").await?;
    runtime.handle().shutdown().await?;
    let _ = runtime
        .stand_down_child_mobs(std::time::Instant::now() + Duration::from_secs(90))
        .await;
    drop(runtime);
    Ok(LeftBehind {
        state,
        side_chat_session,
        beta_session,
    })
}

/// The console of `runtime` started with an access controller whose rules
/// are off and no key to verify a token with: it identifies nobody, and its
/// one operator sends no token.
fn console_that_identifies_nobody(runtime: &MobRuntime) -> ConsoleJsonState {
    let mut console = enforced_console(
        runtime,
        Some(
            AccessController::new(AccessControlConfig {
                enabled: false,
                admins: vec![ROOT.to_string()],
                ..AccessControlConfig::default()
            })
            .expect("access controller"),
        ),
    );
    console.decisions.console.require_app_auth = false;
    console.decisions.trusted_oidc.jwks_json = r#"{"keys":[]}"#.to_string();
    console
}

/// A console that had sign-in is started again as one that identifies
/// nobody. A member that was private to a person stays hidden from its one
/// operator once the console has read who its members are private to: a
/// frame under the private member's name with no witness is refused like a
/// frame that carries its witness, while an ordinary ended member's frame
/// with no witness and one under a name no member ever held are read. A
/// frame with no witness cannot tell two holders of one name apart: once a
/// shared member holds the private member's name, it is decided by that
/// member.
#[tokio::test]
async fn a_console_restarted_as_one_that_identifies_nobody_keeps_a_known_private_member_hidden()
-> TestResult {
    const MOB: &str = "kept-apart-restart";
    let left = state_after_a_console_with_sign_in(MOB).await?;
    let runtime = persistent_gateway_runtime_in(left.state.path(), MOB, "", "").await?;
    let console = console_that_identifies_nobody(&runtime);
    let operator = console_request_auth_context(
        &console,
        &HeaderMap::new(),
        &Uri::from_static("/console/timeline"),
    )
    .expect("the console admits its operator")
    .audience;
    assert!(operator.subject().is_none() && !operator.kept_apart_from_other_people());

    // The record of who each member is private to is read, and the
    // operator's audience primed from it as every route primes it.
    let handle = runtime.handle();
    assert!(runtime.private_owners().seeded(&handle).await.landed());
    let known = runtime.private_owners().memory_members();
    assert!(
        known.get("alpha-side").is_some_and(Option::is_some)
            && known.get("beta").is_some_and(Option::is_none),
        "the record names the side chat's owner and knows beta as shared: {known:?}"
    );
    prime_access_cache_from_runtime(&runtime, &operator.controller()).await;
    for (name, expected, what) in [
        (
            "alpha-side",
            (true, false),
            "the ended private member: known, refused",
        ),
        (
            "beta",
            (true, true),
            "an ordinary ended member: known, read",
        ),
        (
            "ghost",
            (false, true),
            "a name no member ever held: not known, read",
        ),
    ] {
        assert_eq!(knows_and_reads(&operator, name).await, expected, "{what}");
    }
    assert!(
        !operator.can_view_captured_member(&[CapturedLineageLink {
            identity: "alpha-side".to_string(),
            attributes: Some(member(
                "alpha-side",
                &[(PRIVATE_TO_LABEL, "the-key-of-the-person-it-was-private-to")],
            )),
        }]),
        "a frame that carries the private member's witness is refused as well"
    );

    // A shared member takes the ended private member's name: the console
    // now knows the name as that member's, and a frame with no witness
    // under it is decided by the member that holds the name.
    seeded_member(&runtime, "worker", "alpha-side", &[]).await?;
    prime_access_cache_from_runtime(&runtime, &operator.controller()).await;
    assert_eq!(
        knows_and_reads(&operator, "alpha-side").await,
        (true, true),
        "a later shared holder of the name"
    );
    Ok(())
}

/// The record of who a runtime's members are private to, unreadable: every
/// read of it fails.
struct UnreadableRecord;

#[async_trait::async_trait]
impl crate::private_owners::MemberSpawnLog for UnreadableRecord {
    async fn spawns_after(
        &self,
        _cursor: u64,
        _limit: usize,
    ) -> Result<Option<crate::private_owners::MemberSpawnPage>, String> {
        Err("the mob's event log cannot be read".to_string())
    }
}

/// The frames a console's timeline routes serve a caller with no token: the
/// RPC page and the REST window, each as the text of its answer.
async fn timeline_routes(app: &Router) -> Vec<(&'static str, String)> {
    use tower::ServiceExt;
    let page = console_rpc_as(
        app,
        None,
        "meta/console/query_timeline",
        json!({ "limit": 500 }),
    )
    .await;
    assert!(page["error"].is_null(), "{page:#}");
    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri("/console/timeline?limit=500")
                .body(axum::body::Body::empty())
                .expect("window request"),
        )
        .await
        .expect("window response");
    assert_eq!(response.status(), StatusCode::OK);
    let window = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .expect("window body");
    vec![
        ("the RPC page", page["result"]["frames"].to_string()),
        (
            "the REST window",
            String::from_utf8_lossy(&window).into_owned(),
        ),
    ]
}

/// Until a console has read who its runtime's members are private to, it
/// cannot tell an ended private member from any other name: right after a
/// restart, and for as long as that read fails, a frame with no witness is
/// served to nobody but an administrator, on a console that identifies
/// nobody too. Once the read has succeeded the same routes serve the
/// ordinary ended member's frame and keep the private member's hidden.
#[tokio::test]
async fn a_frame_with_no_witness_waits_for_the_first_read_of_who_members_are_private_to()
-> TestResult {
    const MOB: &str = "kept-apart-first-read";
    let left = state_after_a_console_with_sign_in(MOB).await?;
    let restarted = persistent_gateway_runtime_in(left.state.path(), MOB, "", "").await?;
    let runtime = runtime_whose_first_read_failed(&restarted).await;
    let aggregator = MetaConsoleAggregator::in_memory();
    for (name, canary) in [
        ("alpha-side", "record-of-the-private-member"),
        ("beta", "record-of-the-ordinary-member"),
    ] {
        aggregator
            .store()
            .append_if_absent(no_witness_frame(name, canary))
            .await?;
    }
    let mut console = console_that_identifies_nobody(&runtime);
    console.console_aggregator = Some(aggregator);
    let app = console_json_router_with_state(console);

    for (route, served) in timeline_routes(&app).await {
        for canary in [
            "record-of-the-private-member",
            "record-of-the-ordinary-member",
        ] {
            assert!(
                !served.contains(canary),
                "before the first read succeeds {route} serves no frame with no witness: \
                 {canary}"
            );
        }
    }

    // The read succeeds.
    let handle = runtime.handle();
    assert!(runtime.private_owners().seeded(&handle).await.landed());
    for (route, served) in timeline_routes(&app).await {
        assert!(
            served.contains("record-of-the-ordinary-member"),
            "once the record is read {route} serves the ordinary ended member's frame"
        );
        assert!(
            !served.contains("record-of-the-private-member"),
            "and {route} keeps the private member's frame hidden"
        );
    }
    Ok(())
}

/// The console's runtime over the mob of `restarted`, with the first read of
/// who its members are private to held open: the read was tried and failed.
async fn runtime_whose_first_read_failed(restarted: &MobRuntime) -> MobRuntime {
    let runtime = MobRuntime::from_handle(restarted.handle());
    assert!(
        !runtime
            .private_owners()
            .seeded(&UnreadableRecord)
            .await
            .landed(),
        "the first read has not succeeded"
    );
    runtime
}

/// The audience of the one operator of the console of `runtime` (a console
/// that identifies nobody), primed from the runtime as every route primes
/// it before it decides.
async fn primed_operator(runtime: &MobRuntime) -> AccessView {
    let operator = console_request_auth_context(
        &console_that_identifies_nobody(runtime),
        &HeaderMap::new(),
        &Uri::from_static("/console/rpc"),
    )
    .expect("the console admits its operator")
    .audience;
    prime_access_cache_from_runtime(runtime, &operator.controller()).await;
    operator
}

/// Until the first read of who members are private to has succeeded, the
/// memory scope of a member that ended is shown to nobody but an
/// administrator, on a console that identifies nobody too: a read of it is
/// answered as a read of a member that does not exist. A member on the
/// roster is withheld from nobody. Once the read has succeeded the ordinary
/// ended member's scope is read and the private member's stays withheld.
#[tokio::test]
async fn an_ended_members_memory_scope_waits_for_the_first_read_of_who_members_are_private_to()
-> TestResult {
    /// Whether a read of `member`'s memory scope reaches that member for
    /// `view`, or is answered as a read of a member that does not exist.
    fn reads_memory_scope_of(view: &AccessView, member: &str) -> bool {
        let mut params = json!({ "identity": member });
        console_rpc_resolve_members(Some(view), "meta/agent_memory/manifest", &mut params)
            .expect("a member a method reads is never refused");
        params["identity"] == json!(member)
    }
    const MOB: &str = "kept-apart-first-read-scope";
    let left = state_after_a_console_with_sign_in(MOB).await?;
    let restarted = persistent_gateway_runtime_in(left.state.path(), MOB, "", "").await?;
    let runtime = runtime_whose_first_read_failed(&restarted).await;

    let operator = primed_operator(&runtime).await;
    for ended in ["alpha-side", "beta"] {
        assert!(
            !reads_memory_scope_of(&operator, ended),
            "before the first read succeeds the memory scope of {ended} is shown to nobody"
        );
    }
    assert!(
        reads_memory_scope_of(&operator, "alpha"),
        "a member on the roster is withheld from nobody"
    );

    // The read succeeds.
    let handle = runtime.handle();
    assert!(runtime.private_owners().seeded(&handle).await.landed());
    let operator = primed_operator(&runtime).await;
    assert!(
        reads_memory_scope_of(&operator, "beta"),
        "once the record is read the ordinary ended member's scope is read"
    );
    assert!(
        !reads_memory_scope_of(&operator, "alpha-side"),
        "and the private member's stays withheld"
    );
    Ok(())
}

/// The console schedule methods that read or change a schedule of the member
/// they name.
const MEMBER_SCHEDULE_METHODS: [&str; 5] = [
    "meta/schedule/list",
    "meta/schedule/update",
    "meta/schedule/resume",
    "meta/schedule/pause",
    "meta/schedule/delete",
];

/// What `method` answers the holder of `bearer` for the schedule
/// `schedule_id` of `member`, with the member's name written as `MEMBER`.
async fn schedule_answer(
    app: &Router,
    bearer: &str,
    method: &str,
    member: &str,
    schedule_id: &str,
) -> String {
    let mut params = json!({ "identity": member });
    if method != "meta/schedule/list" {
        params["schedule_id"] = json!(schedule_id);
    }
    if method == "meta/schedule/update" {
        params["content"] = json!("Changed.");
    }
    let answer = console_rpc_as(app, Some(bearer), method, params).await;
    json!({ "result": answer["result"], "error": answer["error"] })
        .to_string()
        .replace(member, "MEMBER")
}

/// Until the first read of who members are private to has succeeded, the
/// console schedules of a member that ended are read and changed by nobody
/// but an administrator: the schedule methods that name the member answer
/// every other caller as they answer for a member that does not exist. A
/// member on the roster is withheld from nobody. Once the read has succeeded
/// the ordinary ended member's schedules are read again, the private
/// member's are read and changed by the person it was private to, and
/// another person is still answered as for a member that does not exist.
#[tokio::test]
async fn an_ended_members_console_schedules_wait_for_the_first_read_of_who_members_are_private_to()
-> TestResult {
    const MOB: &str = "kept-apart-first-read-schedules";
    const ISSUER: &str = "https://issuer.example.test";
    let left = state_after_a_console_with_sign_in(MOB).await?;
    let restarted = persistent_gateway_runtime_in(left.state.path(), MOB, "", "").await?;
    let runtime = runtime_whose_first_read_failed(&restarted).await;

    // The schedules the console's schedule store holds: one for the member
    // on the roster and one for each member that ended, each defined while
    // its member took the console's sends.
    let service = meerkat::ScheduleService::new(Arc::new(meerkat::MemoryScheduleStore::default()));
    runtime.console_schedules().attach(
        service.clone(),
        crate::schedule_wiring::ScheduleFiringHostBinding::external_driver(),
    );
    let mut schedule_of = BTreeMap::new();
    let default_mob = crate::member_key::DefaultMob::new(runtime.handle().mob_id().clone());
    for member in ["alpha", "alpha-side", "beta"] {
        let send = crate::console_schedules::ConsoleScheduledSend::new(
            &default_mob,
            default_mob.mob_id(),
            member.to_string(),
            format!("scheduled-for-{member}"),
            crate::console_schedules::ConsoleScheduleSender::Human {
                principal: ALICE.to_string(),
                provider: "google_oauth".to_string(),
                issuer: ISSUER.to_string(),
                subject: "oidc-sub-alice".to_string(),
            },
            1,
        );
        let schedule = service
            .create(meerkat::CreateScheduleRequest {
                name: None,
                description: None,
                trigger: serde_json::from_value(json!({
                    "type": "interval",
                    "start_at_utc": (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
                    "every_seconds": 3600,
                }))?,
                target: send.target()?,
                misfire_policy: meerkat::MisfirePolicy::default(),
                overlap_policy: meerkat::OverlapPolicy::default(),
                missing_target_policy: meerkat::MissingTargetPolicy::default(),
                labels: BTreeMap::new(),
                planning_horizon_days: None,
                planning_horizon_occurrences: None,
            })
            .await?;
        schedule_of.insert(member, schedule.schedule_id.to_string());
    }

    let aggregator = MetaConsoleAggregator::in_memory();
    aggregator.register_runtime_handles_with_policy(
        "default",
        "",
        runtime.clone(),
        None,
        crate::unified_runtime::ConsoleEventStore::new(),
        Arc::new(AllowAllConsoleVisibilityPolicy),
    );
    let mut console = enforced_console(&runtime, Some(everyone_drives_every_agent()));
    console.console_aggregator = Some(aggregator);
    let app = console_json_router_with_state(console);
    let alice = person_bearer(alice_claims());
    let bob = person_bearer(bob_claims());
    let root = person_bearer(root_claims());
    // A listing that holds its member's schedule (the member's name is
    // written as `MEMBER` in an answer).
    let lists = |answer: &str| answer.contains("scheduled-for-MEMBER");

    // Before the read succeeds: each ended member's schedule is answered to
    // each person as the same call is answered for a name no member holds.
    let mut answered = Vec::new();
    for method in MEMBER_SCHEDULE_METHODS {
        for (who, bearer) in [
            ("another person", &bob),
            ("the person it was private to", &alice),
        ] {
            for ended in ["alpha-side", "beta"] {
                let schedule_id = &schedule_of[ended];
                let answer = schedule_answer(&app, bearer, method, ended, schedule_id).await;
                let absent = schedule_answer(&app, bearer, method, "ghost", schedule_id).await;
                if answer != absent {
                    answered.push(format!("{method} for {ended} as {who}: {answer}"));
                }
            }
        }
    }
    assert!(
        answered.is_empty(),
        "before the first read succeeds a console schedule of a member that ended is answered \
         to nobody but an administrator, and to everyone else as for a member that does not \
         exist:\n{}",
        answered.join("\n")
    );
    for ended in ["alpha-side", "beta"] {
        let listed = schedule_answer(
            &app,
            &root,
            "meta/schedule/list",
            ended,
            &schedule_of[ended],
        )
        .await;
        assert!(
            lists(&listed),
            "an administrator is withheld nothing of {ended}: {listed}"
        );
    }
    let listed = schedule_answer(
        &app,
        &bob,
        "meta/schedule/list",
        "alpha",
        &schedule_of["alpha"],
    )
    .await;
    assert!(
        lists(&listed),
        "a member on the roster is withheld from nobody: {listed}"
    );

    // The read succeeds.
    let handle = runtime.handle();
    assert!(runtime.private_owners().seeded(&handle).await.landed());
    for method in MEMBER_SCHEDULE_METHODS {
        let schedule_id = &schedule_of["alpha-side"];
        assert_eq!(
            schedule_answer(&app, &bob, method, "alpha-side", schedule_id).await,
            schedule_answer(&app, &bob, method, "ghost", schedule_id).await,
            "once the record is read {method} still answers another person for the private \
             member as for a member that does not exist"
        );
    }
    let listed = schedule_answer(
        &app,
        &bob,
        "meta/schedule/list",
        "beta",
        &schedule_of["beta"],
    )
    .await;
    assert!(
        lists(&listed),
        "once the record is read the ordinary ended member's schedules are read: {listed}"
    );
    let own = json!({ "identity": "alpha-side", "schedule_id": schedule_of["alpha-side"] });
    let listed = schedule_answer(
        &app,
        &alice,
        "meta/schedule/list",
        "alpha-side",
        &schedule_of["alpha-side"],
    )
    .await;
    assert!(
        lists(&listed),
        "and the person the private member was private to reads its schedules: {listed}"
    );
    let paused = console_rpc_as(&app, Some(&alice), "meta/schedule/pause", own.clone()).await;
    assert_eq!(paused["result"]["phase"], json!("paused"), "{paused:#}");
    let deleted = console_rpc_as(&app, Some(&alice), "meta/schedule/delete", own).await;
    assert_eq!(deleted["result"]["deleted"], json!(true), "{deleted:#}");
    Ok(())
}

/// Until the first read of who members are private to has succeeded, the
/// session of a member that ended, like a session no member ever ran on,
/// is answered to everyone but an administrator as a session that does not
/// exist, on a console that identifies nobody too. A runtime with no session
/// service to read a stored session through keeps answering so after the
/// read: it cannot say whether such a session was private. The restarted
/// console itself reads the labels each session was created with: once its read has
/// succeeded its operator attaches the ordinary ended member's session and
/// a session nobody ran on as before, and the private member's session is
/// answered as one that does not exist.
#[tokio::test]
async fn an_ended_members_session_waits_for_the_first_read_of_who_members_are_private_to()
-> TestResult {
    async fn attach(
        view: &AccessView,
        runtime: &MobRuntime,
        session: &meerkat_core::types::SessionId,
    ) -> &'static str {
        match attached_session_decision(Some(view), runtime, None, session).await {
            SessionAttachDecision::Allowed => "allowed",
            SessionAttachDecision::Absent => "absent",
            SessionAttachDecision::Denied(_) => "denied",
        }
    }
    const MOB: &str = "kept-apart-first-read-attach";
    let left = state_after_a_console_with_sign_in(MOB).await?;
    let restarted = persistent_gateway_runtime_in(left.state.path(), MOB, "", "").await?;
    let runtime = runtime_whose_first_read_failed(&restarted).await;
    let never_owned = meerkat_core::types::SessionId::new();

    let operator = primed_operator(&runtime).await;
    for (session, whose) in [
        (&left.beta_session, "the ordinary ended member's session"),
        (&never_owned, "a session no member ran on"),
    ] {
        assert_eq!(
            attach(&operator, &runtime, session).await,
            "absent",
            "before the first read succeeds: {whose}"
        );
    }

    // The read succeeds. This runtime was taken from a bare handle and has no
    // session service to read a stored session through, so it still cannot
    // say whether a session no member holds was private to a person.
    let handle = runtime.handle();
    assert!(runtime.private_owners().seeded(&handle).await.landed());
    let operator = primed_operator(&runtime).await;
    for (session, whose) in [
        (&left.beta_session, "the ordinary ended member's session"),
        (&never_owned, "a session no member ran on"),
    ] {
        assert_eq!(
            attach(&operator, &runtime, session).await,
            "absent",
            "a runtime with no session service, once the record is read: {whose}"
        );
    }

    // The restarted console itself reads the labels each session was
    // created with, whatever the record holds.
    let handle = restarted.handle();
    assert!(restarted.private_owners().seeded(&handle).await.landed());
    let restarted_operator = primed_operator(&restarted).await;
    for (session, whose, answer) in [
        (
            &left.side_chat_session,
            "the private member's session",
            "absent",
        ),
        (
            &left.beta_session,
            "the ordinary ended member's session",
            "allowed",
        ),
        (&never_owned, "a session no member ran on", "allowed"),
    ] {
        assert_eq!(
            attach(&restarted_operator, &restarted, session).await,
            answer,
            "on the restarted console: {whose}"
        );
    }
    Ok(())
}

/// The session an ended private side chat ran on is answered to the one
/// operator of a console that can identify nobody exactly as a session
/// nobody ever ran on is answered, by both attach methods: the labels the
/// session was created with still name its owner, so the attach is refused
/// before the runtime is asked, and the answer says nothing of the member
/// the session belonged to. Nobody is seated.
#[tokio::test]
async fn an_ended_private_members_session_is_answered_as_a_session_that_does_not_exist()
-> TestResult {
    const MOB: &str = "kept-apart-attach-answer";
    const MEMBER: &str = "attach-answer";
    let left = state_after_a_console_with_sign_in(MOB).await?;
    let restarted = persistent_gateway_runtime_in(left.state.path(), MOB, "", "").await?;
    let handle = restarted.handle();
    assert!(restarted.private_owners().seeded(&handle).await.landed());
    let app = console_json_router_with_state(console_that_identifies_nobody(&restarted));
    let never_ran = meerkat_core::types::SessionId::new();
    for (method, session_field) in [
        ("meta/attach_existing_session", "session_id"),
        ("meta/ensure_member", "resume_session_id"),
    ] {
        let mut answers = Vec::new();
        for session in [&left.side_chat_session, &never_ran] {
            let mut params = json!({ "role": "worker", "agent_identity": MEMBER });
            params[session_field] = json!(session.to_string());
            let answer = console_rpc_as(&app, None, method, params).await;
            assert!(
                !answer["error"].is_null(),
                "{method} attaches neither session: {answer:#}"
            );
            answers.push(
                answer
                    .to_string()
                    .replace(&session.to_string(), "<session>"),
            );
        }
        assert!(
            !answers[0].contains("alpha-side"),
            "{method}: the answer names no member the session belonged to: {}",
            answers[0]
        );
        assert_eq!(
            answers[0], answers[1],
            "{method}: the private member's session and a session nobody ran on get one answer"
        );
    }
    assert!(
        handle
            .get_member(&AgentIdentity::from(MEMBER))
            .await?
            .is_none(),
        "nobody is seated"
    );
    Ok(())
}

/// When Core's member history cannot say which member a session belongs
/// to, nothing establishes whose it is: the session is attached by an
/// administrator only, and the one operator of a console that can identify
/// nobody is answered as for a session that does not exist. While the
/// history answers, that operator attaches the session of a member it may
/// view.
#[tokio::test]
async fn a_session_whose_owner_cannot_be_read_is_attached_by_an_administrator_only() -> TestResult {
    use crate::identity_first::core_test_bridge::CoreReadsBridge;

    async fn attach(
        view: &AccessView,
        runtime: &MobRuntime,
        identity_runtime: &Arc<crate::identity_first::IdentityRuntime>,
        session: &meerkat_core::types::SessionId,
    ) -> &'static str {
        match attached_session_decision(Some(view), runtime, Some(identity_runtime), session).await
        {
            SessionAttachDecision::Allowed => "allowed",
            SessionAttachDecision::Absent => "absent",
            SessionAttachDecision::Denied(_) => "denied",
        }
    }
    const MOB: &str = "kept-apart-owner-unreadable";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let session = session_of(&runtime, "alpha").await?;
    let handle = runtime.handle();
    assert!(runtime.private_owners().seeded(&handle).await.landed());
    let bridge = Arc::new(CoreReadsBridge::default());
    let identity_runtime = Arc::new(crate::identity_first::IdentityRuntime::new(
        crate::identity_first::IdentityRuntimeConfig {
            continuity_store: Arc::new(crate::identity_first::LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(crate::identity_first::LocalLeaseProvider::new()),
            runtime_instance_id: MOB.to_string(),
            has_runtime_store: true,
            durability_policy: crate::identity_first::DurabilityPolicy::SyncWriteThrough,
            bridge: Some(bridge.clone()),
            default_timeout: None,
        },
    ));
    let operator = primed_operator(&runtime).await;
    let administrator = AccessController::new(AccessControlConfig {
        enabled: false,
        admins: vec![ROOT.to_string()],
        ..AccessControlConfig::default()
    })
    .expect("access controller")
    .view_for_caller(Some(ROOT), None);
    assert_eq!(
        attach(&operator, &runtime, &identity_runtime, &session).await,
        "allowed",
        "while Core's member history answers, the operator attaches a member's session"
    );

    // Every read of Core's member history fails from here on.
    bridge.fail_history_reads(0, u64::MAX);
    assert_eq!(
        attach(&operator, &runtime, &identity_runtime, &session).await,
        "absent",
        "a session whose owner cannot be read, for the operator of a console that identifies \
         nobody"
    );
    assert_eq!(
        attach(&administrator, &runtime, &identity_runtime, &session).await,
        "allowed",
        "the administrator"
    );
    Ok(())
}

/// A spawn log that holds no event: a console that reads it knows no member
/// as private to anybody.
struct NoSpawns;

#[async_trait::async_trait]
impl crate::private_owners::MemberSpawnLog for NoSpawns {
    async fn spawns_after(
        &self,
        _cursor: u64,
        _limit: usize,
    ) -> Result<Option<crate::private_owners::MemberSpawnPage>, String> {
        Ok(None)
    }
}

/// A console whose record of who is private to whom does not know an ended
/// private member does not hide that member's name. The session the member
/// ran on is answered to its one operator as a session that does not exist
/// all the same, also when the attach names the member the session belonged
/// to: the answer equals the answer for a session nobody ran on, and nobody
/// is seated.
#[tokio::test]
async fn an_ended_private_members_session_is_not_attached_again_under_its_name() -> TestResult {
    const MOB: &str = "kept-apart-attach-name";
    let left = state_after_a_console_with_sign_in(MOB).await?;
    let restarted = persistent_gateway_runtime_in(left.state.path(), MOB, "", "").await?;
    let never_ran = meerkat_core::types::SessionId::new();
    // Consoles over the same mob whose record knows nobody.
    let consoles = [
        (
            "a runtime with no session service to read a stored session through",
            MobRuntime::from_handle(restarted.handle()),
        ),
        (
            "a runtime that reads the stored session through its session service",
            MobRuntime::from_handle(restarted.handle()).with_session_service_for_test(
                restarted
                    .session_service()
                    .cloned()
                    .ok_or("the restarted runtime keeps its session service")?,
            ),
        ),
    ];
    for (console, runtime) in consoles {
        assert!(runtime.private_owners().seeded(&NoSpawns).await.landed());
        let app = console_json_router_with_state(console_that_identifies_nobody(&runtime));
        let mut answers = Vec::new();
        for session in [&left.side_chat_session, &never_ran] {
            let answer = console_rpc_as(
                &app,
                None,
                "meta/attach_existing_session",
                json!({
                    "role": "worker",
                    "agent_identity": "alpha-side",
                    "session_id": session.to_string(),
                }),
            )
            .await;
            answers.push(
                answer
                    .to_string()
                    .replace(&session.to_string(), "<session>"),
            );
        }
        assert_eq!(
            answers[0], answers[1],
            "{console}: the private member's session, under its name, and a session nobody ran on \
             get one answer"
        );
        assert!(
            restarted
                .handle()
                .get_member(&AgentIdentity::from("alpha-side"))
                .await?
                .is_none(),
            "{console}: nobody is seated"
        );
    }
    Ok(())
}

/// What the console answers a caller who attaches `session`: the decision
/// alone, with no member history to ask.
async fn attach_decision(
    view: &AccessView,
    runtime: &MobRuntime,
    session: &meerkat_core::types::SessionId,
) -> &'static str {
    match attached_session_decision(Some(view), runtime, None, session).await {
        SessionAttachDecision::Allowed => "allowed",
        SessionAttachDecision::Absent => "absent",
        SessionAttachDecision::Denied(_) => "denied",
    }
}

/// The answer of `meta/attach_existing_session` to a caller with no token
/// who attaches `session` under the name `member`, with the session's id
/// replaced by a placeholder.
async fn attach_answer(
    app: &Router,
    member: &str,
    session: &meerkat_core::types::SessionId,
) -> String {
    console_rpc_as(
        app,
        None,
        "meta/attach_existing_session",
        json!({
            "role": "worker",
            "agent_identity": member,
            "session_id": session.to_string(),
        }),
    )
    .await
    .to_string()
    .replace(&session.to_string(), "<session>")
}

/// A session service whose read of a stored session fails says nothing of
/// whose the session was. The session of an ended member, private or not,
/// is then answered to the one operator of a console that can identify
/// nobody exactly as a console that reads its sessions answers a session
/// nobody ever ran on, and nobody is seated. An administrator attaches it.
#[tokio::test]
async fn a_session_whose_stored_document_cannot_be_read_is_answered_as_one_that_does_not_exist()
-> TestResult {
    const MOB: &str = "kept-apart-attach-unreadable";
    const MEMBER: &str = "attach-unreadable";
    let left = state_after_a_console_with_sign_in(MOB).await?;
    let restarted = persistent_gateway_runtime_in(left.state.path(), MOB, "", "").await?;
    let handle = restarted.handle();
    assert!(restarted.private_owners().seeded(&handle).await.landed());
    let never_ran = meerkat_core::types::SessionId::new();

    // The same mob behind a session service whose read of a stored session
    // fails.
    let service = crate::console_aggregator::tests::DelayedHistorySessionService::new(
        restarted
            .session_service()
            .cloned()
            .ok_or("the restarted runtime keeps its session service")?,
        Duration::ZERO,
    );
    service.refuse_resume_loads();
    let unreadable = MobRuntime::from_handle(restarted.handle())
        .with_session_service_for_test(Arc::new(service));
    assert!(unreadable.private_owners().seeded(&handle).await.landed());

    let readable_app = console_json_router_with_state(console_that_identifies_nobody(&restarted));
    let unknown = attach_answer(&readable_app, MEMBER, &never_ran).await;
    assert!(
        unknown.contains("\"error\":{"),
        "a console that reads its sessions attaches no session nobody ran on: {unknown}"
    );
    let unreadable_app =
        console_json_router_with_state(console_that_identifies_nobody(&unreadable));
    for (session, whose) in [
        (&left.beta_session, "an ordinary ended member's session"),
        (&left.side_chat_session, "an ended private member's session"),
        (&never_ran, "a session nobody ran on"),
    ] {
        assert_eq!(
            attach_answer(&unreadable_app, MEMBER, session).await,
            unknown,
            "a session whose stored document cannot be read is answered as a session nobody ran \
             on: {whose}"
        );
    }
    assert!(
        handle
            .get_member(&AgentIdentity::from(MEMBER))
            .await?
            .is_none(),
        "nobody is seated"
    );

    let operator = primed_operator(&unreadable).await;
    let administrator = AccessController::new(AccessControlConfig {
        enabled: false,
        admins: vec![ROOT.to_string()],
        ..AccessControlConfig::default()
    })
    .expect("access controller")
    .view_for_caller(Some(ROOT), None);
    assert_eq!(
        attach_decision(&operator, &unreadable, &left.beta_session).await,
        "absent",
        "the operator of a console that identifies nobody"
    );
    assert_eq!(
        attach_decision(&administrator, &unreadable, &left.beta_session).await,
        "allowed",
        "the administrator"
    );
    Ok(())
}

/// A runtime composed with its host's own session service, and no durable
/// session store of the runtime's own, reads who an ended session was
/// private to through that service: the one an attach loads the session
/// through. Its console, as one that can identify nobody, answers the
/// session of an ended private side chat as a session that does not exist
/// and seats nobody, and attaches the session of an ordinary ended member
/// again under that member's name.
#[tokio::test]
async fn a_runtime_with_no_durable_session_store_reads_an_ended_sessions_owner_through_its_session_service()
-> TestResult {
    const MOB: &str = "kept-apart-attach-host-service";
    const MEMBER: &str = "attach-host-service";
    let (_state, spec) = super::console_side_chat_tests::persistent_console_spec(MOB, "", "")?;
    assert!(
        spec.durable_session_store.is_none(),
        "the composition hands the runtime no durable session store"
    );
    let runtime = Box::pin(MobRuntime::bootstrap(spec)).await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    seeded_member(&runtime, "worker", "beta", &[]).await?;
    let app = console_json_router_with_state(enforced_console(
        &runtime,
        Some(everyone_drives_every_agent()),
    ));
    let forked = fork_on_console(
        &app,
        Some(&person_bearer(alice_claims())),
        "alpha",
        "alpha-side",
    )
    .await;
    assert!(forked["error"].is_null(), "{forked:#}");
    drop(app);
    let side_chat_session = session_of(&runtime, "alpha-side").await?;
    let beta_session = session_of(&runtime, "beta").await?;
    leaves(&runtime, "alpha-side").await?;
    leaves(&runtime, "beta").await?;
    let never_ran = meerkat_core::types::SessionId::new();

    let handle = runtime.handle();
    assert!(runtime.private_owners().seeded(&handle).await.landed());
    let operator = primed_operator(&runtime).await;
    let app = console_json_router_with_state(console_that_identifies_nobody(&runtime));

    // The ordinary ended member's session is attached again under its name,
    // as it was before the console read who an ended session was private to.
    for (session, whose) in [
        (&beta_session, "the ordinary ended member's session"),
        (&never_ran, "a session nobody ran on"),
    ] {
        assert_eq!(
            attach_decision(&operator, &runtime, session).await,
            "allowed",
            "{whose}"
        );
    }
    let attached = console_rpc_as(
        &app,
        None,
        "meta/attach_existing_session",
        json!({
            "role": "worker",
            "agent_identity": "beta",
            "session_id": beta_session.to_string(),
        }),
    )
    .await;
    assert!(attached["error"].is_null(), "{attached:#}");
    assert_eq!(
        session_of(&runtime, "beta").await?,
        beta_session,
        "beta is seated again on the session it ran on"
    );

    // The ended private side chat's session is not.
    assert_eq!(
        attach_decision(&operator, &runtime, &side_chat_session).await,
        "absent",
        "the private member's session"
    );
    let private = attach_answer(&app, MEMBER, &side_chat_session).await;
    assert!(
        !private.contains("alpha-side"),
        "the answer names no member the session belonged to: {private}"
    );
    assert_eq!(
        private,
        attach_answer(&app, MEMBER, &never_ran).await,
        "the private member's session and a session nobody ran on get one answer"
    );
    assert!(
        handle
            .get_member(&AgentIdentity::from(MEMBER))
            .await?
            .is_none(),
        "nobody is seated"
    );
    Ok(())
}

/// What a session's stored document says of its private owner. The labels
/// its mob member was built with name the owner. A document built for no
/// mob member has none. A document that names its member and carries no
/// labels, or that carries no session metadata at all, cannot be decided.
#[tokio::test]
async fn a_stored_session_that_does_not_carry_its_members_labels_establishes_no_owner() -> TestResult
{
    const MOB: &str = "kept-apart-stored-document";
    const KEY: &str = meerkat_core::session::SESSION_METADATA_KEY;
    let left = state_after_a_console_with_sign_in(MOB).await?;
    let restarted = persistent_gateway_runtime_in(left.state.path(), MOB, "", "").await?;
    let service = restarted
        .session_service()
        .cloned()
        .ok_or("the restarted runtime keeps its session service")?;
    let stored = match meerkat_mob::MobSessionService::load_session_for_resume(
        service.as_ref(),
        &left.side_chat_session,
    )
    .await?
    {
        meerkat_mob::ResumeSessionLoad::Revivable(session) => *session,
        other => {
            return Err(format!("the ended side chat's session is archived: {other:?}").into());
        }
    };
    assert!(
        matches!(
            StoredPrivateOwner::of_stored_session(&stored),
            StoredPrivateOwner::Owner(_)
        ),
        "the ended private side chat's stored session names its owner"
    );

    let raw = serde_json::to_value(&stored)?;
    let edited = |edit: &dyn Fn(&mut serde_json::Map<String, serde_json::Value>)| {
        let mut raw = raw.clone();
        edit(
            raw["metadata"]
                .as_object_mut()
                .expect("the stored session's metadata"),
        );
        serde_json::from_value::<meerkat_core::Session>(raw)
    };
    let member_without_labels = edited(&|metadata| {
        metadata[KEY]["peer_meta"] = serde_json::Value::Null;
    })?;
    assert!(
        matches!(
            StoredPrivateOwner::of_stored_session(&member_without_labels),
            StoredPrivateOwner::Unreadable
        ),
        "a document that names its member and carries no labels cannot be decided"
    );
    let no_metadata = edited(&|metadata| {
        metadata.remove(KEY);
    })?;
    assert!(
        matches!(
            StoredPrivateOwner::of_stored_session(&no_metadata),
            StoredPrivateOwner::Unreadable
        ),
        "a document with no session metadata cannot be decided"
    );
    let no_member = edited(&|metadata| {
        metadata[KEY]["peer_meta"] = serde_json::Value::Null;
        metadata[KEY]["mob_member_binding"] = serde_json::Value::Null;
    })?;
    assert!(
        matches!(
            StoredPrivateOwner::of_stored_session(&no_member),
            StoredPrivateOwner::NoOwner
        ),
        "a document built for no mob member has no private owner"
    );
    Ok(())
}

/// A stated limit: a runtime taken from a bare handle has no session service
/// and cannot read who an ended session was private to. Its console answers
/// every session no member holds as a session that does not exist to a
/// caller who is not an administrator, the one operator of a console that
/// can identify nobody included, also once it has read who its members are
/// private to. Where access rules are enforced, a caller who is not an
/// administrator is told that the session has no established owner. An
/// administrator attaches such a session.
#[tokio::test]
async fn a_runtime_taken_from_a_bare_handle_attaches_an_ended_session_for_an_administrator_only()
-> TestResult {
    const MOB: &str = "kept-apart-attach-bare-handle";
    let left = state_after_a_console_with_sign_in(MOB).await?;
    let restarted = persistent_gateway_runtime_in(left.state.path(), MOB, "", "").await?;
    let runtime = MobRuntime::from_handle(restarted.handle());
    assert!(
        runtime.session_service().is_none(),
        "a runtime taken from a bare handle has no session service"
    );
    let handle = runtime.handle();
    assert!(runtime.private_owners().seeded(&handle).await.landed());
    let operator = primed_operator(&runtime).await;
    let administrator = AccessController::new(AccessControlConfig {
        enabled: false,
        admins: vec![ROOT.to_string()],
        ..AccessControlConfig::default()
    })
    .expect("access controller")
    .view_for_caller(Some(ROOT), None);
    let never_ran = meerkat_core::types::SessionId::new();
    // A person who is not an administrator, on a console whose access rules
    // are enforced.
    let person = everyone_drives_every_agent().view_for_caller(Some(BOB), None);
    assert!(person.enforced() && !person.is_admin());
    for (session, whose) in [
        (&left.beta_session, "an ordinary ended member's session"),
        (&left.side_chat_session, "an ended private member's session"),
        (&never_ran, "a session nobody ran on"),
    ] {
        assert_eq!(
            attach_decision(&operator, &runtime, session).await,
            "absent",
            "the operator of a console that identifies nobody: {whose}"
        );
        assert_eq!(
            attach_decision(&administrator, &runtime, session).await,
            "allowed",
            "the administrator: {whose}"
        );
        match attached_session_decision(Some(&person), &runtime, None, session).await {
            SessionAttachDecision::Denied(error) => assert_eq!(
                error.message, "access denied: the session has no established owner",
                "a person who is not an administrator, access rules enforced: {whose}"
            ),
            SessionAttachDecision::Allowed | SessionAttachDecision::Absent => {
                panic!(
                    "access rules enforced: a person who is not an administrator is refused: {whose}"
                )
            }
        }
    }
    Ok(())
}

/// The record of who the members of `mob` are private to, read through a
/// gate: every read waits until the gate opens, then reads the mob's event
/// log. Counts the reads that start (a read starts at the log's beginning).
struct GatedRecord {
    gate: tokio::sync::watch::Receiver<bool>,
    mob: meerkat_mob::MobHandle,
    reads: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl crate::private_owners::MemberSpawnLog for GatedRecord {
    async fn spawns_after(
        &self,
        cursor: u64,
        limit: usize,
    ) -> Result<Option<crate::private_owners::MemberSpawnPage>, String> {
        if cursor == 0 {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        let mut gate = self.gate.clone();
        let _ = gate.wait_for(|open| *open).await;
        crate::private_owners::MemberSpawnLog::spawns_after(&self.mob, cursor, limit).await
    }
}

/// The console over the mob of `restarted` whose first read of who members
/// are private to is in flight behind `gate` (as the background read is
/// right after a restart), holding a frame with no witness of the ended
/// private member and one of the ordinary ended member. Returns the
/// console's router and the record being read.
async fn console_whose_first_read_is_in_flight(
    restarted: &MobRuntime,
    gate: tokio::sync::watch::Receiver<bool>,
) -> Result<(Router, Arc<GatedRecord>), Box<dyn std::error::Error + Send + Sync>> {
    let runtime = MobRuntime::from_handle(restarted.handle());
    let record = Arc::new(GatedRecord {
        gate,
        mob: restarted.handle(),
        reads: std::sync::atomic::AtomicUsize::new(0),
    });
    // The background read, as a runtime starts it: one task, until it lands.
    let owners = runtime.private_owners().clone();
    let reading = Arc::clone(&record);
    tokio::spawn(async move {
        owners.seeded(reading.as_ref()).await;
    });
    for _ in 0..200 {
        if record.reads.load(std::sync::atomic::Ordering::SeqCst) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        record.reads.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the first read is in flight"
    );
    let aggregator = MetaConsoleAggregator::in_memory();
    for (name, canary) in [
        ("alpha-side", "record-of-the-private-member"),
        ("beta", "record-of-the-ordinary-member"),
    ] {
        aggregator
            .store()
            .append_if_absent(no_witness_frame(name, canary))
            .await?;
    }
    let mut console = console_that_identifies_nobody(&runtime);
    console.console_aggregator = Some(aggregator);
    Ok((console_json_router_with_state(console), record))
}

/// The frames the RPC timeline page serves a caller with no token, as text.
async fn rpc_page(app: &Router) -> String {
    let page = console_rpc_as(
        app,
        None,
        "meta/console/query_timeline",
        json!({ "limit": 500 }),
    )
    .await;
    assert!(page["error"].is_null(), "{page:#}");
    page["result"]["frames"].to_string()
}

/// A route waits for a first read that is in flight, but not for ever: when
/// the read does not return, the route answers within its bound, and
/// answers as it does while the read has not succeeded: no frame with no
/// witness for anybody but an administrator.
#[tokio::test]
async fn a_route_waits_a_bounded_time_for_a_first_read_that_does_not_return() -> TestResult {
    const MOB: &str = "kept-apart-first-read-bound";
    let left = state_after_a_console_with_sign_in(MOB).await?;
    let restarted = persistent_gateway_runtime_in(left.state.path(), MOB, "", "").await?;
    // The gate never opens.
    let (_closed, gate) = tokio::sync::watch::channel(false);
    let (app, record) = console_whose_first_read_is_in_flight(&restarted, gate).await?;

    let bound = crate::private_owners::FIRST_READ_WAIT;
    let asked = std::time::Instant::now();
    let served = tokio::time::timeout(bound * 6, rpc_page(&app))
        .await
        .map_err(|_| "the route answers although the read never returns")?;
    let waited = asked.elapsed();
    assert!(
        waited >= bound.mul_f32(0.9),
        "the route waited for the read in flight: {waited:?}"
    );
    for canary in [
        "record-of-the-private-member",
        "record-of-the-ordinary-member",
    ] {
        assert!(
            !served.contains(canary),
            "after the bound the route serves no frame with no witness: {canary}"
        );
    }
    assert_eq!(
        record.reads.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the waiting route started no read of its own"
    );
    Ok(())
}

/// Many route calls made while the first read is in flight wait for that
/// one read: none starts a read of its own, and once the read lands each of
/// them answers from what it read, the ordinary ended member's frame served
/// and the private member's hidden.
#[tokio::test]
async fn route_calls_made_while_the_first_read_is_in_flight_wait_for_that_one_read() -> TestResult {
    const MOB: &str = "kept-apart-first-read-waiters";
    let left = state_after_a_console_with_sign_in(MOB).await?;
    let restarted = persistent_gateway_runtime_in(left.state.path(), MOB, "", "").await?;
    let (open, gate) = tokio::sync::watch::channel(false);
    let (app, record) = console_whose_first_read_is_in_flight(&restarted, gate).await?;

    let mut calls = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let app = app.clone();
        calls.spawn(async move { rpc_page(&app).await });
    }
    // Every call has had time to reach its wait; the read is still the one.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(record.reads.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(
        calls.try_join_next().is_none(),
        "no call answers while the read is in flight"
    );
    open.send(true)?;
    let mut answers = 0;
    while let Some(served) = calls.join_next().await {
        let served = served?;
        assert!(
            served.contains("record-of-the-ordinary-member"),
            "a waiting call serves the ordinary ended member's frame once the read lands"
        );
        assert!(
            !served.contains("record-of-the-private-member"),
            "and keeps the private member's frame hidden"
        );
        answers += 1;
    }
    assert_eq!(answers, 8);
    assert_eq!(
        record.reads.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "eight calls, one read"
    );
    Ok(())
}

/// A runtime a console no longer serves keeps none of its callers apart. A
/// console that serves several runtimes reads who the members of each are
/// private to, and while one of them has not read that record the one
/// operator of a console that identifies nobody is kept apart like everybody
/// else. Once that runtime is unregistered the console serves the runtime
/// whose record it has read, and nothing reads the other record again: the
/// operator is kept apart no longer.
#[tokio::test]
async fn a_runtime_a_console_no_longer_serves_keeps_no_caller_apart() -> TestResult {
    let home_state = tempfile::tempdir()?;
    let home = persistent_gateway_runtime_in(home_state.path(), "kept-apart-home", "", "").await?;
    let home_handle = home.handle();
    assert!(home.private_owners().seeded(&home_handle).await.landed());
    let team_state = tempfile::tempdir()?;
    let team_mob =
        persistent_gateway_runtime_in(team_state.path(), "kept-apart-team", "", "").await?;
    let team = runtime_whose_first_read_failed(&team_mob).await;

    // One console over both runtimes, each under its own namespace.
    let aggregator = MetaConsoleAggregator::in_memory();
    for (key, runtime) in [("home", &home), ("team", &team)] {
        aggregator.register_runtime_handles_with_policy(
            key,
            key,
            runtime.clone(),
            None,
            crate::unified_runtime::ConsoleEventStore::new(),
            Arc::new(AllowAllConsoleVisibilityPolicy),
        );
    }
    let operator = console_request_auth_context(
        &console_that_identifies_nobody(&home),
        &HeaderMap::new(),
        &Uri::from_static("/console/timeline"),
    )
    .expect("the console admits its operator")
    .audience;
    // The audience is primed as every route of a console with no runtime of
    // its own primes it: from each runtime the console serves.
    prime_access_cache_from_aggregator(&aggregator, &operator.controller()).await;
    assert_eq!(
        kept_apart_rules(&operator),
        (true, false, true),
        "while the console serves a runtime that has not read who its members are private to, \
         its operator is kept apart"
    );

    aggregator.unregister_runtime("team");
    prime_access_cache_from_aggregator(&aggregator, &operator.controller()).await;
    assert_eq!(
        kept_apart_rules(&operator),
        (false, true, false),
        "once the console no longer serves that runtime, its operator is kept apart no longer"
    );
    Ok(())
}

/// Two runtimes a console serves under one namespace are each counted for
/// themselves. While either of them has not read who its members are
/// private to, the one operator of a console that identifies nobody is kept
/// apart, whichever of the two the console reads last, and reading both
/// again changes nothing. Once the console no longer serves the runtime
/// that owes the read, the operator is kept apart no longer.
#[tokio::test]
async fn each_of_two_runtimes_under_one_namespace_keeps_callers_apart_until_it_is_read()
-> TestResult {
    let home_state = tempfile::tempdir()?;
    let home =
        persistent_gateway_runtime_in(home_state.path(), "kept-apart-shared-home", "", "").await?;
    let home_handle = home.handle();
    assert!(home.private_owners().seeded(&home_handle).await.landed());
    let team_state = tempfile::tempdir()?;
    let team_mob =
        persistent_gateway_runtime_in(team_state.path(), "kept-apart-shared-team", "", "").await?;
    let team = runtime_whose_first_read_failed(&team_mob).await;

    // A console reads its runtimes in the order of their keys: the runtime
    // that owes its read is read first on one console and last on the other.
    for (owing, read) in [("a", "b"), ("b", "a")] {
        let aggregator = MetaConsoleAggregator::in_memory();
        for (key, runtime) in [(owing, &team), (read, &home)] {
            aggregator.register_runtime_handles_with_policy(
                key,
                "shared",
                runtime.clone(),
                None,
                crate::unified_runtime::ConsoleEventStore::new(),
                Arc::new(AllowAllConsoleVisibilityPolicy),
            );
        }
        let operator = console_request_auth_context(
            &console_that_identifies_nobody(&home),
            &HeaderMap::new(),
            &Uri::from_static("/console/timeline"),
        )
        .expect("the console admits its operator")
        .audience;
        for reading in ["first", "second"] {
            prime_access_cache_from_aggregator(&aggregator, &operator.controller()).await;
            assert_eq!(
                kept_apart_rules(&operator),
                (true, false, true),
                "the runtime that owes its read is registered as `{owing}`, the {reading} \
                 reading of both: the operator is kept apart"
            );
        }

        aggregator.unregister_runtime(owing);
        prime_access_cache_from_aggregator(&aggregator, &operator.controller()).await;
        assert_eq!(
            kept_apart_rules(&operator),
            (false, true, false),
            "the runtime that owed its read was registered as `{owing}`: once the console no \
             longer serves it, the operator is kept apart no longer"
        );
        aggregator.unregister_runtime(read);
    }
    Ok(())
}

/// A console's own runtime is counted by the routes that hold it, whatever
/// the console's aggregator serves. While the console's own runtime has not
/// read who its members are private to, reading the runtimes the aggregator
/// serves does not end the wait for it. And when the aggregator serves the
/// console's own runtime as well, it is one runtime: though the reading of
/// the served runtimes found its read owed, the operator is kept apart no
/// longer once a route that holds the runtime finds its record read.
#[tokio::test]
async fn a_consoles_own_runtime_is_counted_by_the_routes_that_hold_it() -> TestResult {
    let own_state = tempfile::tempdir()?;
    let own_mob =
        persistent_gateway_runtime_in(own_state.path(), "kept-apart-own-runtime", "", "").await?;
    let own = runtime_whose_first_read_failed(&own_mob).await;
    let home_state = tempfile::tempdir()?;
    let home =
        persistent_gateway_runtime_in(home_state.path(), "kept-apart-own-home", "", "").await?;
    let home_handle = home.handle();
    assert!(home.private_owners().seeded(&home_handle).await.landed());
    // The one operator of a console that identifies nobody and holds `own`
    // as its own runtime.
    let operator_of_a_console = || {
        console_request_auth_context(
            &console_that_identifies_nobody(&own),
            &HeaderMap::new(),
            &Uri::from_static("/console/rpc"),
        )
        .expect("the console admits its operator")
        .audience
    };
    let serving = |key: &str, namespace: &str, runtime: &MobRuntime| {
        let aggregator = MetaConsoleAggregator::in_memory();
        aggregator.register_runtime_handles_with_policy(
            key,
            namespace,
            runtime.clone(),
            None,
            crate::unified_runtime::ConsoleEventStore::new(),
            Arc::new(AllowAllConsoleVisibilityPolicy),
        );
        aggregator
    };

    // One console's aggregator serves another runtime, whose record is read.
    let operator = operator_of_a_console();
    let others = serving("home", "home", &home);
    prime_access_cache_from_runtime(&own, &operator.controller()).await;
    prime_access_cache_from_aggregator(&others, &operator.controller()).await;
    assert_eq!(
        kept_apart_rules(&operator),
        (true, false, true),
        "the console's own runtime owes its read: reading the runtimes its aggregator serves \
         leaves the operator kept apart"
    );

    // Another console's aggregator serves the console's own runtime, and the
    // reading of the served runtimes is the one that finds the read owed.
    let operator = operator_of_a_console();
    let itself = serving("default", "", &own);
    prime_access_cache_from_aggregator(&itself, &operator.controller()).await;
    assert_eq!(
        kept_apart_rules(&operator),
        (true, false, true),
        "the runtime owes its read, as the reading of the served runtimes found it"
    );
    // The read succeeds, and a route that holds the runtime reads it alone.
    let own_handle = own.handle();
    assert!(own.private_owners().seeded(&own_handle).await.landed());
    prime_access_cache_from_runtime(&own, &operator.controller()).await;
    assert_eq!(
        kept_apart_rules(&operator),
        (false, true, false),
        "the runtime's record is read: the operator is kept apart no longer"
    );
    Ok(())
}

/// Two consoles over one access controller, each with an aggregator of its
/// own that serves another runtime. A console reads only the runtimes it
/// serves: while the runtime one console serves has not read who its
/// members are private to, the other console's reading leaves the operator
/// of a console that identifies nobody kept apart. Once the console that
/// serves that runtime no longer does, the operator is kept apart no longer.
#[tokio::test]
async fn a_console_counts_no_runtime_out_that_another_console_of_its_controller_serves()
-> TestResult {
    let home_state = tempfile::tempdir()?;
    let home =
        persistent_gateway_runtime_in(home_state.path(), "kept-apart-two-consoles-home", "", "")
            .await?;
    let home_handle = home.handle();
    assert!(home.private_owners().seeded(&home_handle).await.landed());
    let team_state = tempfile::tempdir()?;
    let team_mob =
        persistent_gateway_runtime_in(team_state.path(), "kept-apart-two-consoles-team", "", "")
            .await?;
    let team = runtime_whose_first_read_failed(&team_mob).await;
    let serving = |key: &str, runtime: &MobRuntime| {
        let aggregator = MetaConsoleAggregator::in_memory();
        aggregator.register_runtime_handles_with_policy(
            key,
            key,
            runtime.clone(),
            None,
            crate::unified_runtime::ConsoleEventStore::new(),
            Arc::new(AllowAllConsoleVisibilityPolicy),
        );
        aggregator
    };
    let console_home = serving("home", &home);
    let console_team = serving("team", &team);
    let operator = console_request_auth_context(
        &console_that_identifies_nobody(&home),
        &HeaderMap::new(),
        &Uri::from_static("/console/timeline"),
    )
    .expect("the console admits its operator")
    .audience;
    // A request of the console that serves the runtime that owes its read.
    prime_access_cache_from_aggregator(&console_team, &operator.controller()).await;
    let after_its_own_reading = kept_apart_rules(&operator);
    // A request of the other console, over the same controller.
    prime_access_cache_from_aggregator(&console_home, &operator.controller()).await;
    let after_the_other_consoles_reading = kept_apart_rules(&operator);
    assert_eq!(
        (after_its_own_reading, after_the_other_consoles_reading),
        ((true, false, true), (true, false, true)),
        "the runtime the first console serves still owes its read"
    );

    console_team.unregister_runtime("team");
    prime_access_cache_from_aggregator(&console_home, &operator.controller()).await;
    assert_eq!(
        kept_apart_rules(&operator),
        (true, false, true),
        "the other console's reading does not end the wait either once the runtime is \
         unregistered: only its own console's reading does"
    );
    prime_access_cache_from_aggregator(&console_team, &operator.controller()).await;
    assert_eq!(
        kept_apart_rules(&operator),
        (false, true, false),
        "once its console no longer serves it, the operator is kept apart no longer"
    );
    Ok(())
}

/// A runtime that a route which holds it found owing its read stays counted
/// when the console's aggregator, whose reading found the read owed first,
/// stops serving it: the operator of a console that identifies nobody is
/// kept apart until a reading of the runtime finds its record read.
#[tokio::test]
async fn a_runtime_a_route_holds_stays_counted_when_its_aggregator_stops_serving_it() -> TestResult
{
    let own_state = tempfile::tempdir()?;
    let own_mob =
        persistent_gateway_runtime_in(own_state.path(), "kept-apart-held-runtime", "", "").await?;
    let own = runtime_whose_first_read_failed(&own_mob).await;
    let operator = console_request_auth_context(
        &console_that_identifies_nobody(&own),
        &HeaderMap::new(),
        &Uri::from_static("/console/rpc"),
    )
    .expect("the console admits its operator")
    .audience;
    let aggregator = MetaConsoleAggregator::in_memory();
    aggregator.register_runtime_handles_with_policy(
        "default",
        "",
        own.clone(),
        None,
        crate::unified_runtime::ConsoleEventStore::new(),
        Arc::new(AllowAllConsoleVisibilityPolicy),
    );
    // The reading of the served runtimes finds the read owed first, then a
    // route that holds the runtime finds it owed too.
    prime_access_cache_from_aggregator(&aggregator, &operator.controller()).await;
    prime_access_cache_from_runtime(&own, &operator.controller()).await;
    // The aggregator stops serving the runtime; the console still holds it.
    aggregator.unregister_runtime("default");
    prime_access_cache_from_aggregator(&aggregator, &operator.controller()).await;
    assert_eq!(
        kept_apart_rules(&operator),
        (true, false, true),
        "the console's own runtime still owes its read"
    );
    let own_handle = own.handle();
    assert!(own.private_owners().seeded(&own_handle).await.landed());
    prime_access_cache_from_runtime(&own, &operator.controller()).await;
    assert_eq!(
        kept_apart_rules(&operator),
        (false, true, false),
        "the runtime's record is read: the operator is kept apart no longer"
    );
    Ok(())
}

/// A priming counts a runtime's first read as done only once it has
/// recorded who the runtime's members are private to. While the priming that
/// finds the read done is still reading the agents no member is seated for,
/// the one operator of a console that identifies nobody stays kept apart and
/// is served no frame with no witness under an ended private member's name.
/// Once that priming has finished, the operator is kept apart no longer, the
/// ordinary ended member's frame is served and the private member's stays
/// hidden.
#[tokio::test]
async fn a_priming_keeps_callers_apart_until_it_has_recorded_who_members_are_private_to()
-> TestResult {
    const MOB: &str = "kept-apart-priming-order";
    let left = state_after_a_console_with_sign_in(MOB).await?;
    let restarted = persistent_gateway_runtime_in(left.state.path(), MOB, "", "").await?;
    let runtime = runtime_whose_first_read_failed(&restarted).await;
    // A first priming, while the read is owed.
    let operator = primed_operator(&runtime).await;
    assert_eq!(
        kept_apart_rules(&operator),
        (true, false, true),
        "while the first read is owed the operator is kept apart"
    );

    // The read succeeds, and the next priming is held at its read of the
    // agents no member is seated for.
    let handle = runtime.handle();
    assert!(runtime.private_owners().seeded(&handle).await.landed());
    let (open, gate) = tokio::sync::watch::channel(false);
    let reached = super::unseated_read_hold::hold(MOB, gate);
    let priming = tokio::spawn({
        let runtime = runtime.clone();
        let controller = operator.controller();
        async move { prime_access_cache_from_runtime(&runtime, &controller).await }
    });
    for _ in 0..500 {
        if reached.load(std::sync::atomic::Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        reached.load(std::sync::atomic::Ordering::SeqCst),
        "the priming reached its read of the agents no member is seated for"
    );
    assert_eq!(
        (
            kept_apart_rules(&operator),
            knows_and_reads(&operator, "alpha-side").await.1
        ),
        ((true, false, true), false),
        "while that priming has not recorded who the members are private to, the operator is \
         kept apart and is not served the ended private member's frame"
    );

    open.send(true)?;
    priming.await?;
    assert_eq!(
        (
            kept_apart_rules(&operator),
            knows_and_reads(&operator, "alpha-side").await,
            knows_and_reads(&operator, "beta").await
        ),
        ((false, true, false), (true, false), (true, true)),
        "once the priming has finished the operator is kept apart no longer: the private \
         member's frame stays hidden and the ordinary ended member's is served"
    );

    // The same holds for the first priming of a console that starts when
    // the read is already done: nothing has been recorded for the runtime
    // yet, and the operator is kept apart from the start of that priming.
    let operator = console_request_auth_context(
        &console_that_identifies_nobody(&runtime),
        &HeaderMap::new(),
        &Uri::from_static("/console/rpc"),
    )
    .expect("the console admits its operator")
    .audience;
    let (open, gate) = tokio::sync::watch::channel(false);
    let reached = super::unseated_read_hold::hold(MOB, gate);
    let priming = tokio::spawn({
        let runtime = runtime.clone();
        let controller = operator.controller();
        async move { prime_access_cache_from_runtime(&runtime, &controller).await }
    });
    for _ in 0..500 {
        if reached.load(std::sync::atomic::Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        reached.load(std::sync::atomic::Ordering::SeqCst),
        "the first priming reached its read of the agents no member is seated for"
    );
    assert_eq!(
        (
            kept_apart_rules(&operator),
            knows_and_reads(&operator, "alpha-side").await.1
        ),
        ((true, false, true), false),
        "while a console's first priming has not recorded who the members are private to, \
         the operator is kept apart and is not served the ended private member's frame"
    );
    open.send(true)?;
    priming.await?;
    assert_eq!(
        (
            kept_apart_rules(&operator),
            knows_and_reads(&operator, "alpha-side").await,
            knows_and_reads(&operator, "beta").await
        ),
        ((false, true, false), (true, false), (true, true)),
        "once the first priming has finished the operator is kept apart no longer"
    );
    Ok(())
}

/// A member whose run is in flight is retired. The run ends on the console
/// with a failure record that names the run's session: it carries the
/// member's witness, so everyone who may view the member reads that the run
/// ended. The retire notice itself names no session and carries no witness:
/// an administrator reads it, no other person does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_in_flight_at_a_retire_ends_with_a_record_the_members_viewers_read() -> TestResult {
    use crate::unified_runtime::in_flight_drain_tests::{ModelCalls, gated_runtime, seat_mid_turn};

    let (_gate, gate) = tokio::sync::watch::channel(false);
    let calls = Arc::new(ModelCalls::default());
    let runtime = Arc::new(gated_runtime("kept-apart-cut-run", gate, Arc::clone(&calls)).await);
    // The gateways drain runtime events on a task of their own.
    let drain = Arc::clone(&runtime).spawn_event_drain_task();
    let aggregator = MetaConsoleAggregator::in_memory();
    aggregator.register_runtime_handles_with_policy(
        "kept-apart",
        "",
        runtime.mob_runtime().clone(),
        None,
        runtime.console_events(),
        Arc::new(AllowAllConsoleVisibilityPolicy),
    );
    let identity = seat_mid_turn(&runtime.mob_handle(), &calls, "alpha").await;
    let frames = || async {
        aggregator
            .store()
            .query_frames(ConsoleTimelineQuery {
                identity: Some("alpha".to_string()),
                limit: 1_000,
                ..Default::default()
            })
            .await
            .expect("stored frames")
            .frames
    };
    // The run's start reaches the console, with the member's witness.
    let mut started = None;
    for _ in 0..200 {
        started = frames()
            .await
            .into_iter()
            .find(|frame| frame.kind == "run_started");
        if started.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let started = started.ok_or("the run's start reaches the console")?;
    let session = started
        .session_id
        .clone()
        .ok_or("the run's start names its session")?;
    assert!(started.source.member_provenance.is_some());

    runtime.mob_handle().retire(identity.clone()).await?;
    runtime
        .record_console_lifecycle("alpha", "member_retired", json!({}))
        .await;
    let (mut ended, mut notice) = (None, None);
    for _ in 0..200 {
        let stored = frames().await;
        ended = stored
            .iter()
            .find(|frame| matches!(frame.kind.as_str(), "interaction_failed" | "run_failed"))
            .cloned();
        notice = stored
            .iter()
            .find(|frame| frame.kind == "member_retired")
            .cloned();
        if ended.is_some() && notice.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let ended = ended.ok_or("the run in flight ends with a failure record")?;
    let notice = notice.ok_or("the retire notice is stored")?;
    let controller = everyone_drives_every_agent();
    let person = controller.view_for_caller(Some(BOB), Some("bob-key"));
    let admin = controller.view_for_caller(Some(ROOT), None);
    assert_eq!(
        ended.session_id.as_deref(),
        Some(session.as_str()),
        "the failure record names the run's session"
    );
    assert!(
        ended.source.member_provenance.is_some() && timeline_frame_visible_to(&person, &ended),
        "it carries the member's witness and a person who may view the member reads it"
    );
    assert!(
        notice.session_id.is_none() && notice.source.member_provenance.is_none(),
        "the retire notice names no session and carries no witness"
    );
    assert!(!timeline_frame_visible_to(&person, &notice));
    assert!(timeline_frame_visible_to(&admin, &notice));
    drain.abort();
    let _ = runtime.shutdown().await;
    Ok(())
}

/// A member seated on a stored session is the member that session was built
/// for, also after a restart and on a runtime taken from a bare handle,
/// which has Core's member history alone to read: a private member's ended
/// session seats a member private to the same person, exempt from the
/// definition's wiring rules, and an ordinary member's ended session seats
/// the request unchanged. A session no member history binds is decided by
/// the session's own stores: one that does not exist seats the request
/// unchanged where a session service says so, and is not seated where
/// nothing can be read.
#[tokio::test]
async fn a_member_seated_on_a_stored_session_is_the_member_it_was_built_for() -> TestResult {
    const MOB: &str = "kept-apart-seat-on-stored-session";
    let left = state_after_a_console_with_sign_in(MOB).await?;
    let restarted = persistent_gateway_runtime_in(left.state.path(), MOB, "", "").await?;
    let bare = MobRuntime::from_handle(restarted.handle());
    assert!(restarted.session_service().is_some() && bare.session_service().is_none());
    let owner = restarted
        .handle()
        .member_binding_for_session(&left.side_chat_session)
        .await?
        .and_then(|binding| crate::access::private_owner(binding.labels()).map(str::to_string))
        .ok_or("the side chat was private to a person")?;
    let never_ran = meerkat_core::types::SessionId::new();
    let request = || {
        SpawnMemberSpec::new(
            ProfileName::from("worker"),
            AgentIdentity::from("seated-again"),
        )
    };
    for (runtime, which, of_a_session_nobody_ran_on) in [
        (&restarted, "a runtime with a session service", Ok(None)),
        (
            &bare,
            "a runtime taken from a bare handle",
            Err("access denied: the session has no established owner".to_string()),
        ),
    ] {
        let private = seat_on_stored_session(runtime, &left.side_chat_session, request())
            .await
            .map_err(|refusal| refusal.message)?;
        assert_eq!(
            private
                .labels
                .as_ref()
                .and_then(crate::access::private_owner),
            Some(owner.as_str()),
            "{which}: a private member's ended session"
        );
        assert!(
            private.definition_wiring.is_exempt(),
            "{which}: a private member is seated exempt from the wiring rules"
        );
        let shared = seat_on_stored_session(runtime, &left.beta_session, request())
            .await
            .map_err(|refusal| refusal.message)?;
        assert_eq!(
            shared.labels, None,
            "{which}: an ordinary ended member's session"
        );
        assert_eq!(
            seat_on_stored_session(runtime, &never_ran, request())
                .await
                .map(|spec| spec.labels)
                .map_err(|refusal| refusal.message),
            of_a_session_nobody_ran_on,
            "{which}: a session nobody ran on"
        );
    }
    restarted.handle().shutdown().await?;
    Ok(())
}

/// A stored session that is not archived keeps the labels its member was
/// built with: after a restart, a private member's session that no member
/// ended is served with a label map that names its owner, and the resume
/// read hands out its document with member labels that name the same owner.
/// The session's own stores name that owner whether Core's member history
/// cannot be read, holds no binding of the session, or names nobody in its
/// newest row.
#[tokio::test]
async fn a_stored_session_that_is_not_archived_names_its_owner_after_a_restart() -> TestResult {
    const MOB: &str = "kept-apart-seat-on-served-session";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(
        &runtime,
        Some(everyone_drives_every_agent()),
    ));
    let forked = fork_on_console(
        &app,
        Some(&person_bearer(alice_claims())),
        "alpha",
        "alpha-side",
    )
    .await;
    assert!(forked["error"].is_null(), "{forked:#}");
    drop(app);
    let session = session_of(&runtime, "alpha-side").await?;
    let owner = runtime
        .handle()
        .get_member(&AgentIdentity::from("alpha-side"))
        .await?
        .and_then(|entry| crate::access::private_owner(&entry.labels).map(str::to_string))
        .ok_or("the side chat is private to a person")?;
    runtime.handle().shutdown().await?;
    let _ = runtime
        .stand_down_child_mobs(std::time::Instant::now() + Duration::from_secs(90))
        .await;
    drop(runtime);

    let restarted = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    let service = restarted
        .session_service()
        .ok_or("the restarted runtime's session service")?;
    let served = meerkat_core::service::SessionService::read(service.as_ref(), &session).await?;
    assert_eq!(
        crate::access::private_owner(&served.state.labels),
        Some(owner.as_str()),
        "Core serves the stored session with the labels its member was built with"
    );
    let document =
        match meerkat_mob::MobSessionService::load_session_for_resume(service.as_ref(), &session)
            .await?
        {
            meerkat_mob::ResumeSessionLoad::Active(document) => document,
            other => return Err(format!("the session is not archived: {other:?}").into()),
        };
    assert_eq!(
        stored_document_member_labels(&document)
            .as_ref()
            .and_then(crate::access::private_owner),
        Some(owner.as_str()),
        "the stored document's member labels name the owner"
    );
    let stored = session_stored_member_labels(&restarted, &session).await;
    assert_eq!(
        stored.as_ref().and_then(crate::access::private_owner),
        Some(owner.as_str()),
        "the session's own stores name the owner"
    );
    for (history, what) in [
        (
            None,
            "a member history that cannot be read or holds no binding of the session",
        ),
        (
            Some(BTreeMap::new()),
            "a newest member row that names nobody",
        ),
    ] {
        assert_eq!(
            stored_member_labels([history, stored.clone()])
                .as_ref()
                .and_then(crate::access::private_owner),
            Some(owner.as_str()),
            "{what}: the member is seated private to the document's owner"
        );
    }
    restarted.handle().shutdown().await?;
    Ok(())
}

/// A session stored before a session's labels were kept in its document is
/// decided by its stored document: Core serves it with a label map that
/// names nobody, the resume read hands out its document, and the member
/// labels the document carries name its owner. The document is committed
/// straight into the runtime store: a member's session with its member
/// labels and no labels of its own, as a release that kept a session's
/// labels on its live handle only stored it.
#[tokio::test]
async fn a_session_stored_without_its_labels_is_decided_by_its_stored_document() -> TestResult {
    const MOB: &str = "kept-apart-document-without-labels";
    let (state, spec) = super::console_side_chat_tests::persistent_console_spec(MOB, "", "")?;

    let mut session = meerkat_core::Session::new();
    session
        .set_session_metadata(meerkat_core::SessionMetadata {
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "gpt-5.5".to_string(),
            model_fallback: None,
            max_tokens: 1024,
            structured_output_retries: meerkat_core::config::default_structured_output_retries(),
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            tooling: meerkat_core::SessionTooling::default(),
            keep_alive: false,
            comms_name: None,
            peer_meta: Some(meerkat_core::PeerMeta::default().with_label(PRIVATE_TO_LABEL, ALICE)),
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: Some(meerkat_core::MobMemberBinding {
                mob_id: MOB.to_string(),
                role: "worker".to_string(),
                member: "alpha-side".to_string(),
            }),
        })
        .map_err(|error| format!("the document's session metadata: {error:?}"))?;
    session.push(meerkat_core::Message::User(
        meerkat_core::UserMessage::text("said before a session kept its labels"),
    ));
    let session_id = session.id().clone();
    let layout = crate::storage_layout::MetaStorageLayout::with_injected_roots(
        state.path().join("state"),
        None,
    );
    let store = meerkat_runtime::store::SqliteRuntimeStore::new(layout.runtime_db())?;
    meerkat_runtime::RuntimeStore::commit_session_snapshot(
        &store,
        &meerkat_runtime::LogicalRuntimeId::for_session(&session_id),
        meerkat_runtime::store::SerializedSessionSnapshot {
            session_snapshot: Arc::new(session.to_persisted_bytes()?),
        },
    )
    .await?;
    drop(store);

    let runtime = Box::pin(MobRuntime::bootstrap(spec)).await?;
    let service = runtime
        .session_service()
        .ok_or("the runtime's session service")?;
    let served = meerkat_core::service::SessionService::read(service.as_ref(), &session_id).await?;
    assert_eq!(
        crate::access::private_owner(&served.state.labels),
        None,
        "Core serves the session with a label map that names nobody"
    );
    let document = match meerkat_mob::MobSessionService::load_session_for_resume(
        service.as_ref(),
        &session_id,
    )
    .await?
    {
        meerkat_mob::ResumeSessionLoad::Active(document) => document,
        other => return Err(format!("the session is not archived: {other:?}").into()),
    };
    assert_eq!(
        stored_document_member_labels(&document)
            .as_ref()
            .and_then(crate::access::private_owner),
        Some(ALICE),
        "the stored document's member labels name the owner"
    );
    let stored = session_stored_member_labels(&runtime, &session_id).await;
    assert_eq!(
        stored.as_ref().and_then(crate::access::private_owner),
        Some(ALICE),
        "the session's own stores name the owner"
    );
    runtime.handle().shutdown().await?;
    Ok(())
}

/// The answer of `method` to a caller with no token who seats a member named
/// `member` on `session`, named under the parameter `key`, with the
/// session's id replaced by a placeholder.
async fn seat_answer(
    app: &Router,
    method: &str,
    key: &str,
    member: &str,
    session: &meerkat_core::types::SessionId,
) -> String {
    let mut params = json!({ "role": "worker", "agent_identity": member });
    params[key] = json!(session.to_string());
    console_rpc_as(app, None, method, params)
        .await
        .to_string()
        .replace(&session.to_string(), "<session>")
}

/// A session the caller may not know of is answered as a session nobody ran
/// on by both methods that seat a member on a stored session: on a console
/// that identifies nobody whose read of a stored session fails, an ended
/// private member's session and a session nobody ran on are answered in the
/// words a console that reads its sessions answers a session nobody ran on,
/// and nobody is seated.
#[tokio::test]
async fn a_session_the_caller_may_not_know_is_answered_as_one_nobody_ran_on_by_both_methods()
-> TestResult {
    const MOB: &str = "kept-apart-seat-unreadable";
    const MEMBER: &str = "seat-unreadable";
    let left = state_after_a_console_with_sign_in(MOB).await?;
    let restarted = persistent_gateway_runtime_in(left.state.path(), MOB, "", "").await?;
    let handle = restarted.handle();
    assert!(restarted.private_owners().seeded(&handle).await.landed());
    let never_ran = meerkat_core::types::SessionId::new();
    let service = crate::console_aggregator::tests::DelayedHistorySessionService::new(
        restarted
            .session_service()
            .cloned()
            .ok_or("the restarted runtime keeps its session service")?,
        Duration::ZERO,
    );
    service.refuse_resume_loads();
    let unreadable = MobRuntime::from_handle(restarted.handle())
        .with_session_service_for_test(Arc::new(service));
    assert!(unreadable.private_owners().seeded(&handle).await.landed());
    let readable_app = console_json_router_with_state(console_that_identifies_nobody(&restarted));
    let unreadable_app =
        console_json_router_with_state(console_that_identifies_nobody(&unreadable));
    for (method, key) in [
        ("meta/attach_existing_session", "session_id"),
        ("meta/ensure_member", "resume_session_id"),
    ] {
        let unknown = seat_answer(&readable_app, method, key, MEMBER, &never_ran).await;
        assert!(
            unknown.contains("\"error\":{"),
            "{method}: a console that reads its sessions seats nobody on a session nobody ran \
             on: {unknown}"
        );
        for (session, whose) in [
            (&left.side_chat_session, "an ended private member's session"),
            (&never_ran, "a session nobody ran on"),
        ] {
            assert_eq!(
                seat_answer(&unreadable_app, method, key, MEMBER, session).await,
                unknown,
                "{method}: {whose}"
            );
        }
    }
    assert!(
        handle
            .get_member(&AgentIdentity::from(MEMBER))
            .await?
            .is_none(),
        "nobody is seated"
    );
    Ok(())
}

/// On a console that identifies nobody, with the access rules on, the
/// session of a member the console's access cache does not know is not
/// attached by a caller a rule refuses through what a name does not carry:
/// under a deny by role the attach is refused, as the memory panel refuses
/// such a member's memory. Where no such rule applies the name decides.
#[tokio::test]
async fn a_session_whose_owner_the_console_does_not_know_is_refused_under_a_deny_its_name_cannot_decide()
-> TestResult {
    use crate::identity_first::core_test_bridge::{CoreReadsBridge, bind_live};
    const MOB: &str = "kept-apart-unknown-owner-rules";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    // Core's member history binds a session to a member no roster holds
    // any more and the console's cache never recorded.
    let session = meerkat_core::types::SessionId::new();
    let bridge = Arc::new(CoreReadsBridge::default());
    bind_live(
        &bridge.core,
        &crate::identity_first::AgentIdentity::parse("ended-worker").expect("identity"),
        &meerkat_mob::ProfileName::from("worker"),
        0,
        Some(session.clone()),
    )
    .expect("the member history binds the session");
    let identity_runtime = Arc::new(crate::identity_first::IdentityRuntime::new(
        crate::identity_first::IdentityRuntimeConfig {
            continuity_store: Arc::new(crate::identity_first::LocalContinuityStore::in_memory()?),
            lease_provider: Arc::new(crate::identity_first::LocalLeaseProvider::new()),
            runtime_instance_id: MOB.to_string(),
            has_runtime_store: true,
            durability_policy: crate::identity_first::DurabilityPolicy::SyncWriteThrough,
            bridge: Some(bridge.clone()),
            default_timeout: None,
        },
    ));
    let every_agent = AccessRule {
        id: "every-caller-drives-every-agent".to_string(),
        actions: vec!["agent.*".to_string()],
        agents: vec!["*".to_string()],
        ..AccessRule::default()
    };
    let no_workers = AccessRule {
        id: "no-caller-reaches-the-workers".to_string(),
        effect: AccessEffect::Deny,
        actions: vec!["agent.*".to_string()],
        roles: vec!["worker".to_string()],
        ..AccessRule::default()
    };
    let mut answers = Vec::new();
    for rules in [
        vec![every_agent.clone(), no_workers],
        vec![every_agent.clone()],
    ] {
        // The one operator of a console that identifies nobody.
        let operator = AccessController::new(AccessControlConfig {
            enabled: true,
            admins: vec![ROOT.to_string()],
            rules,
            ..AccessControlConfig::default()
        })
        .expect("access controller")
        .view_for_caller(None, None)
        .on_console(false);
        assert!(!operator.knows_agent("ended-worker"));
        answers.push(
            match attached_session_decision(
                Some(&operator),
                &runtime,
                Some(&identity_runtime),
                &session,
            )
            .await
            {
                SessionAttachDecision::Allowed => "allowed",
                SessionAttachDecision::Absent => "absent",
                SessionAttachDecision::Denied(_) => "denied",
            },
        );
    }
    assert_eq!(
        answers,
        ["denied", "allowed"],
        "under a deny by role, then with no such rule"
    );
    Ok(())
}
