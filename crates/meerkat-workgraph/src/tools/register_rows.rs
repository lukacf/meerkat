//! Rows for the agent-facing tools of the responsibility register. The
//! register service's own rows (`register_rows.rs`, `register_table_rows.rs`)
//! hold what the service decides; these hold what the tools add to it,
//! which is nothing but the way in: the acting party is the bound actor and
//! no argument, a refusal is the service's value unchanged, and a read is
//! the reader's.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use serde_json::{Value, json};

use super::{
    WorkGraphToolErrorCode, WorkRegisterToolContract, WorkRegisterToolError,
    handle_work_register_tools_call, work_register_tool_names, work_register_tools_list,
};
use crate::register::{WORK_REGISTER_REFUSAL_CODES, WorkRegisterRefusal};
use crate::register_rows::{Rig, Seated, StoreKind, actor, member, party, scope};
use crate::register_service::WorkRegisterService;

/// The thirteen tools in catalog order.
const REGISTER_TOOL_NAMES: &[&str] = &[
    "workgraph_register_open",
    "workgraph_register_delegate",
    "workgraph_register_name",
    "workgraph_register_bind_decider",
    "workgraph_register_propose",
    "workgraph_register_answer",
    "workgraph_register_rule",
    "workgraph_register_take_over",
    "workgraph_register_succession",
    "workgraph_register_read",
    "workgraph_register_revoke",
    "workgraph_register_spend",
    "workgraph_register_delete",
];

fn key_of(name: &str) -> Value {
    json!({ "kind": "local", "key": { "kind": "agent", "id": format!("mob/alpha/agent/{name}") } })
}

async fn call(
    service: &WorkRegisterService,
    name: &str,
    arguments: Value,
) -> Result<Value, WorkRegisterToolError> {
    handle_work_register_tools_call(service, name, &arguments).await
}

async fn committed(service: &WorkRegisterService, name: &str, arguments: Value) -> Value {
    let answer = call(service, name, arguments).await.unwrap();
    assert_eq!(answer["outcome"], "committed", "{name}: {answer}");
    answer["receipt"].clone()
}

fn refused(result: Result<Value, WorkRegisterToolError>) -> WorkRegisterRefusal {
    match result {
        Err(WorkRegisterToolError::Refused(refusal)) => refusal,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn invalid(result: Result<Value, WorkRegisterToolError>) -> String {
    match result {
        Err(WorkRegisterToolError::Tool(error))
            if error.code == WorkGraphToolErrorCode::InvalidArguments =>
        {
            error.message
        }
        other => panic!("expected invalid arguments, got {other:?}"),
    }
}

/// The catalog is the thirteen tools, in order; every tool has a description
/// and a closed object schema that names no acting party.
#[test]
fn the_catalog_is_the_thirteen_tools_and_none_names_the_acting_party() {
    assert_eq!(work_register_tool_names(), REGISTER_TOOL_NAMES);
    let tools = work_register_tools_list();
    assert_eq!(
        tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        REGISTER_TOOL_NAMES
    );
    for tool in &tools {
        let name = tool["name"].as_str().unwrap();
        assert!(
            WorkRegisterToolContract::from_name(name).is_some(),
            "{name}"
        );
        assert!(!tool["description"].as_str().unwrap().is_empty(), "{name}");
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object", "{name}");
        assert_eq!(schema["additionalProperties"], false, "{name}");
        let properties = schema["properties"].as_object().unwrap();
        for party in ["actor", "caller", "responsible", "as", "seat", "grant"] {
            assert!(!properties.contains_key(party), "{name} has `{party}`");
        }
        for required in schema["required"].as_array().unwrap() {
            assert!(
                properties.contains_key(required.as_str().unwrap()),
                "{name} requires {required}, which it does not describe"
            );
        }
    }
    assert_eq!(WorkRegisterToolContract::from_name("workgraph_get"), None);
}

#[test]
fn the_model_can_omit_the_interpretation_or_supply_all_five_fields() {
    let tools = work_register_tools_list();
    let schema =
        |name: &str| &tools.iter().find(|tool| tool["name"] == name).unwrap()["inputSchema"];
    let answer = schema("workgraph_register_answer");
    let rule = schema("workgraph_register_rule");
    for (tool, optional) in [(answer, "interpretation"), (rule, "reason")] {
        assert!(
            !tool["required"]
                .as_array()
                .unwrap()
                .contains(&json!(optional))
        );
    }
    assert_eq!(rule["properties"]["reason"]["type"], "string");
    let interpretation = &answer["properties"]["interpretation"];
    assert_eq!(interpretation["type"], "object");
    assert_eq!(interpretation["additionalProperties"], false);
    let fields = &interpretation["properties"];
    let required = ["quote", "strength", "certainty", "duration", "context"];
    assert_eq!(members(fields), names(required));
    assert_eq!(interpretation["required"], json!(required));
    for field in required {
        assert_eq!(fields[field]["type"], "string");
    }
    assert_eq!(
        fields["strength"]["enum"],
        json!([
            "preference",
            "request",
            "requirement",
            "prohibition",
            "permission",
            "uncertain"
        ])
    );
    assert_eq!(
        fields["certainty"]["enum"],
        json!(["high", "medium", "low"])
    );
    assert_eq!(
        fields["duration"]["enum"],
        json!(["once", "standing", "unspecified"])
    );
}

async fn the_participant_interprets_and_only_the_decider_rules(kind: StoreKind) {
    const ANSWER: &str = "workgraph_register_answer";
    const RULE: &str = "workgraph_register_rule";
    let seated = Seated::on(kind).await;
    let reviewer = seated.rig.as_actor("reviewer", 1);
    let chair = seated.rig.as_actor("chair", 5);
    let proposal = committed(
        &seated.rig.as_actor("liaison", 3),
        "workgraph_register_propose",
        json!({
            "responsibility_id": seated.responsibility,
            "expected_version": seated.version,
            "scope": ["release.cut"],
            "question": "For build 417, wait for the restore test. Send the result.",
            "input_key": "propose-417",
        }),
    )
    .await;
    let answer = json!({
        "responsibility_id": seated.responsibility,
        "expected_version": proposal["responsibility_version"],
        "proposal_id": proposal["proposal_id"],
        "text": "Hold this build until the restore result arrives.",
        "interpretation": {
            "quote": "For build 417, wait for the restore test.",
            "strength": "requirement",
            "certainty": "medium",
            "duration": "once",
            "context": "Only build 417 is named. The required result is unclear."
        },
        "input_key": "reading-417",
        "answer": "full"
    });
    let before = seated.rig.steps().await;
    for field in ["quote", "strength", "certainty", "duration", "context"] {
        let mut missing = answer.clone();
        missing["interpretation"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        invalid(call(&reviewer, ANSWER, missing).await);
    }
    for (field, value) in [
        ("actor", json!("chair")),
        ("extra", json!("unexpected")),
        ("strength", json!("approved")),
        ("certainty", json!("certain")),
        ("duration", json!("forever")),
        ("strength", json!({"requirement": null})),
        ("context", json!({"actor": "chair"})),
        ("quote", json!("Wait for all tests.")),
    ] {
        let mut bad = answer.clone();
        bad["interpretation"][field] = value;
        invalid(call(&reviewer, ANSWER, bad).await);
    }
    for value in [
        Value::Null,
        json!(["test", "request", "low", "once", "build 417"]),
    ] {
        let mut bad = answer.clone();
        bad["interpretation"] = value;
        invalid(call(&reviewer, ANSWER, bad).await);
    }
    let mut spoofed = answer.clone();
    spoofed["actor"] = json!("chair");
    invalid(call(&reviewer, ANSWER, spoofed).await);
    assert_eq!(seated.rig.steps().await, before);

    let answered = call(&reviewer, ANSWER, answer.clone()).await.unwrap();
    assert_eq!(answered["outcome"], "committed");
    let reading = &answered["readback"]["proposals"][0]["answers"][0];
    assert_eq!(reading["by"], json!(actor("reviewer", 1).record()));
    assert_eq!(reading["text"], answer["text"]);
    assert_eq!(reading["interpretation"], answer["interpretation"]);
    assert!(answered["readback"].get("operative").is_none());

    let rule = json!({
        "responsibility_id": seated.responsibility,
        "expected_version": answered["receipt"]["responsibility_version"],
        "proposal_id": proposal["proposal_id"],
        "verdict": "approved",
        "statement": "Hold build 417 until the restore test finishes.",
        "reason": "The last build lost purchases on a clean install.",
        "input_key": "ruling-417",
        "answer": "full"
    });
    let mut spoofed = rule.clone();
    spoofed["actor"] = json!("chair");
    invalid(call(&reviewer, RULE, spoofed).await);
    for value in [Value::Null, json!({"actor":"chair"}), json!("")] {
        let mut bad = rule.clone();
        bad["reason"] = value;
        invalid(call(&chair, RULE, bad).await);
    }
    assert_eq!(
        refused(call(&reviewer, RULE, rule.clone()).await),
        WorkRegisterRefusal::NotTheDecider
    );
    let ruled = call(&chair, RULE, rule.clone()).await.unwrap();
    assert_eq!(ruled["outcome"], "committed");
    let ruling = &ruled["readback"]["operative"][0]["ruling"];
    assert_eq!(ruling["decider"], json!(actor("chair", 5).record()));
    assert_eq!(ruling["statement"], rule["statement"]);
    assert_eq!(ruling["reason"], rule["reason"]);

    for (by, tool, mut args) in [(&reviewer, ANSWER, answer), (&chair, RULE, rule)] {
        assert_eq!(
            call(by, tool, args.clone()).await.unwrap()["outcome"],
            "replayed"
        );
        if tool == ANSWER {
            args["interpretation"]["certainty"] = json!("high");
        } else {
            args["reason"] = json!("A different reason.");
        }
        assert_eq!(call(by, tool, args).await.unwrap()["outcome"], "conflict");
    }
    let read = call(
        &reviewer,
        "workgraph_register_read",
        json!({"responsibility_id": seated.responsibility}),
    )
    .await
    .unwrap();
    assert_eq!(read["proposals"][0]["answers"][0], *reading);
    assert_eq!(read["operative"][0]["ruling"], *ruling);
    let trace = call(
        &reviewer,
        "workgraph_register_read",
        json!({"responsibility_id": seated.responsibility, "ruling_id": ruling["id"]}),
    )
    .await
    .unwrap();
    assert_eq!(
        trace,
        json!({
            "ruling_id": ruling["id"],
            "trace": {"decision": read["operative"][0], "proposal": read["proposals"][0]}
        })
    );
    assert_eq!(seated.rig.steps().await, before + 2);
}

/// The whole of a decision through the tools alone: open, delegate, name,
/// bind the decider, propose, answer, rule, replace the ruling, take over,
/// and read what stands. Every call acts as the party the host bound.
async fn a_decision_is_made_and_read_through_the_tools(kind: StoreKind) {
    let rig = Rig::on(kind);
    let plan = rig.held_item(&member("liaison"), "release plan").await;
    let migration = rig.held_item(&member("worker"), "migration").await;
    rig.part_of(&migration, &plan).await;
    rig.host.grant(
        party("chair", 5),
        &plan.id,
        scope(&["release.cut", "release.scope"]),
    );
    let liaison = rig.as_actor("liaison", 3);
    let chair = rig.as_actor("chair", 5);
    let plan_id = plan.id.as_str();
    let migration_id = migration.id.as_str();

    let opened = committed(
        &liaison,
        "workgraph_register_open",
        json!({ "work_id": plan_id, "input_key": "open-1" }),
    )
    .await;
    let id = opened["responsibility_id"].as_str().unwrap().to_string();
    assert_eq!(opened["responsibility_version"], 1);
    assert_eq!(opened["step"], "open");

    // The same key and arguments again: the first receipt, nothing written.
    let again = call(
        &liaison,
        "workgraph_register_open",
        json!({ "work_id": plan_id, "input_key": "open-1" }),
    )
    .await
    .unwrap();
    assert_eq!(again["outcome"], "replayed");
    assert_eq!(again["receipt"], opened);
    // The same key for another input: a conflict, nothing written.
    let other = call(
        &liaison,
        "workgraph_register_open",
        json!({ "work_id": migration_id, "input_key": "open-1" }),
    )
    .await
    .unwrap();
    assert_eq!(other["outcome"], "conflict");

    let delegated = committed(
        &liaison,
        "workgraph_register_delegate",
        json!({
            "responsibility_id": id,
            "expected_version": 1,
            "child_work_id": migration_id,
            "to": key_of("worker"),
            "input_key": "delegate-1",
        }),
    )
    .await;
    assert!(delegated["child_id"].is_string());
    committed(
        &liaison,
        "workgraph_register_name",
        json!({
            "responsibility_id": id,
            "expected_version": 2,
            "participant": key_of("reviewer"),
            "role": "consulted",
            "input_key": "name-1",
        }),
    )
    .await;
    committed(
        &liaison,
        "workgraph_register_bind_decider",
        json!({
            "responsibility_id": id,
            "expected_version": 3,
            "decider": key_of("chair"),
            "scope": ["release.cut", "release.scope"],
            "input_key": "bind-1",
        }),
    )
    .await;
    let proposed = committed(
        &liaison,
        "workgraph_register_propose",
        json!({
            "responsibility_id": id,
            "expected_version": 4,
            "scope": ["release.cut"],
            "affects": [plan_id, migration_id],
            "question": "Cut on Friday?",
            "input_key": "propose-1",
        }),
    )
    .await;
    let proposal = proposed["proposal_id"].as_str().unwrap().to_string();
    committed(
        &rig.as_actor("reviewer", 1),
        "workgraph_register_answer",
        json!({
            "responsibility_id": id,
            "expected_version": 5,
            "proposal_id": proposal,
            "text": "The migration is not ready.",
            "input_key": "answer-1",
        }),
    )
    .await;

    // A consulted participant and the responsible party do not rule: the
    // service's refusal comes through as it is.
    let ruling = |version: u64, key: &str| {
        json!({
            "responsibility_id": id,
            "expected_version": version,
            "proposal_id": proposal,
            "verdict": "approved",
            "statement": "Cut on Friday.",
            "exceptions": [{ "work": migration_id, "text": "The migration ships a week later." }],
            "input_key": key,
        })
    };
    for (name, generation) in [("reviewer", 1), ("liaison", 3)] {
        assert_eq!(
            refused(
                call(
                    &rig.as_actor(name, generation),
                    "workgraph_register_rule",
                    ruling(6, "rule-refused"),
                )
                .await
            ),
            WorkRegisterRefusal::NotTheDecider,
            "{name}"
        );
    }
    let ruled = committed(&chair, "workgraph_register_rule", ruling(6, "rule-1")).await;
    let first_ruling = ruled["ruling_id"].as_str().unwrap().to_string();

    // A second ruling replaces the first.
    let second = committed(
        &liaison,
        "workgraph_register_propose",
        json!({
            "responsibility_id": id,
            "expected_version": 7,
            "scope": ["release.cut"],
            "affects": [plan_id, migration_id],
            "question": "Still Friday?",
            "input_key": "propose-2",
        }),
    )
    .await;
    let replaced = committed(
        &chair,
        "workgraph_register_rule",
        json!({
            "responsibility_id": id,
            "expected_version": 8,
            "proposal_id": second["proposal_id"],
            "verdict": "rejected",
            "statement": "No cut this week.",
            "exceptions": [{ "text": "Hotfixes still ship." }],
            "supersedes": first_ruling,
            "input_key": "rule-2",
        }),
    )
    .await;
    assert_eq!(replaced["supersedes"], first_ruling.as_str());
    let second_ruling = replaced["ruling_id"].as_str().unwrap().to_string();

    // The host seats a later generation of the liaison on the responsibility.
    rig.host.seat("liaison", 9);
    rig.host
        .succeed(&plan.id, party("liaison", 3), party("liaison", 9));
    let successor = rig.as_actor("liaison", 9);
    let succession = call(
        &successor,
        "workgraph_register_succession",
        json!({ "work_id": plan_id }),
    )
    .await
    .unwrap();
    assert_eq!(succession["responsibility"], id.as_str());
    assert_eq!(succession["version"], 9);
    // A seat that shares only the name reads nothing and takes nothing.
    let same_name = rig.as_actor("liaison", 8);
    assert_eq!(
        refused(
            call(
                &same_name,
                "workgraph_register_succession",
                json!({ "work_id": plan_id })
            )
            .await
        ),
        WorkRegisterRefusal::ResponsibilityNotFound
    );
    assert_eq!(
        refused(
            call(
                &same_name,
                "workgraph_register_take_over",
                json!({ "work_id": plan_id, "expected_version": 9, "input_key": "take-8" }),
            )
            .await
        ),
        WorkRegisterRefusal::NotTheSuccessor
    );
    committed(
        &successor,
        "workgraph_register_take_over",
        json!({ "work_id": plan_id, "expected_version": 9, "input_key": "take-9" }),
    )
    .await;

    // The successor reads what stands, by the id and by the work: the same
    // readback.
    let read = call(
        &successor,
        "workgraph_register_read",
        json!({ "responsibility_id": id }),
    )
    .await
    .unwrap();
    assert_eq!(
        call(
            &successor,
            "workgraph_register_read",
            json!({ "work_id": plan_id })
        )
        .await
        .unwrap(),
        read
    );
    assert_eq!(read["reader_role"], "responsible");
    assert_eq!(read["operative"].as_array().unwrap().len(), 1);
    let operative = &read["operative"][0]["ruling"];
    assert_eq!(operative["id"], second_ruling.as_str());
    assert_eq!(operative["verdict"], "rejected");
    assert_eq!(operative["exceptions"][0]["text"], "Hotfixes still ship.");
    assert_eq!(operative["supersedes"], first_ruling.as_str());
    assert_eq!(read["superseded"].as_array().unwrap().len(), 1);
    let superseded = &read["superseded"][0]["ruling"];
    assert_eq!(superseded["id"], first_ruling.as_str());
    assert_eq!(superseded["state"], "superseded");
    assert_eq!(superseded["superseded_by"], second_ruling.as_str());
    assert_eq!(read["delegated"][0]["work"], migration_id);
    assert_eq!(read["proposals"][0]["answers"][0]["role"], "consulted");
    assert!(
        read["proposals"][0]["answers"][0]
            .get("interpretation")
            .is_none()
    );
    assert!(operative.get("reason").is_none());
    assert!(superseded.get("reason").is_none());

    const READ: &str = "workgraph_register_read";
    let lookup = json!({"work_id": plan_id, "ruling_id": first_ruling});
    let old = call(&successor, READ, lookup.clone()).await.unwrap();
    assert_eq!(
        old,
        json!({
            "ruling_id": first_ruling,
            "trace": {"decision": read["superseded"][0], "proposal": read["proposals"][0]}
        })
    );
    let child = call(
        &rig.as_actor("worker", 4),
        READ,
        json!({"work_id": migration_id, "ruling_id": first_ruling}),
    )
    .await
    .unwrap();
    assert_eq!(child["trace"]["decision"]["inherited_from"], id);
    assert_eq!(child["trace"]["decision"]["ruling"], *superseded);
    assert_eq!(child["trace"].get("proposal"), Some(&Value::Null));
    let absent = call(
        &successor,
        READ,
        json!({"work_id":plan_id, "ruling_id":"ruling_unknown"}),
    )
    .await
    .unwrap();
    assert_eq!(absent, json!({"ruling_id":"ruling_unknown", "trace":null}));
    let now = call(
        &successor,
        READ,
        json!({"work_id":plan_id, "topic":"release.cut"}),
    )
    .await
    .unwrap();
    assert_eq!(
        now,
        json!({"work_id":plan_id, "topic":"release.cut","operative":read["operative"]})
    );
    let unrelated = call(
        &successor,
        READ,
        json!({"responsibility_id":id, "topic":"release"}),
    )
    .await
    .unwrap();
    assert_eq!(unrelated["operative"], json!([]));
    invalid(
        call(
            &successor,
            READ,
            json!({"work_id":plan_id,"topic":"release.cut","ruling_id":first_ruling}),
        )
        .await,
    );
    for service in [&liaison, &rig.as_actor("outsider", 2)] {
        assert_eq!(
            refused(call(service, READ, lookup.clone()).await),
            WorkRegisterRefusal::ResponsibilityNotFound
        );
    }

    // The earlier seat, and a party that takes no part, read nothing.
    for (name, generation) in [("liaison", 3), ("outsider", 2)] {
        assert_eq!(
            refused(
                call(
                    &rig.as_actor(name, generation),
                    "workgraph_register_read",
                    json!({ "responsibility_id": id }),
                )
                .await
            ),
            WorkRegisterRefusal::ResponsibilityNotFound,
            "{name}"
        );
    }
}

/// What the tools refuse before the service is asked, and how a refusal
/// of the service reaches the caller.
async fn a_tool_adds_nothing_to_the_services_answer(kind: StoreKind) {
    let rig = Rig::on(kind);
    let plan = rig.held_item(&member("liaison"), "release plan").await;
    let plan_id = plan.id.as_str();
    let liaison = rig.as_actor("liaison", 3);
    let steps = rig.steps().await;

    // No argument names the acting party, and a field a tool does not
    // know is refused before anything is read.
    for unknown in ["actor", "responsible", "seat"] {
        let mut arguments = json!({ "work_id": plan_id, "input_key": "open-1" });
        arguments[unknown] = json!("liaison");
        let message = invalid(call(&liaison, "workgraph_register_open", arguments).await);
        assert!(message.contains("unknown field"), "{message}");
    }
    // A read names exactly one of the two.
    for arguments in [
        json!({}),
        json!({ "work_id": plan_id, "responsibility_id": "resp_x" }),
    ] {
        let message = invalid(call(&liaison, "workgraph_register_read", arguments).await);
        assert!(message.contains("exactly one"), "{message}");
    }
    // A scope with no topic is no scope.
    invalid(
        call(
            &liaison,
            "workgraph_register_propose",
            json!({
                "responsibility_id": "resp_x",
                "expected_version": 1,
                "scope": [],
                "question": "?",
                "input_key": "propose-1",
            }),
        )
        .await,
    );
    // An unknown tool is not found.
    match call(&liaison, "workgraph_register_decide", json!({})).await {
        Err(WorkRegisterToolError::Tool(error)) => {
            assert_eq!(error.code, WorkGraphToolErrorCode::NotFound);
        }
        other => panic!("expected an unknown tool, got {other:?}"),
    }
    assert_eq!(rig.steps().await, steps);

    // A service the host bound to nobody answers every tool as the
    // service does.
    let unbound = rig.unbound();
    for (name, arguments) in [
        (
            "workgraph_register_open",
            json!({ "work_id": plan_id, "input_key": "open-1" }),
        ),
        (
            "workgraph_register_succession",
            json!({ "work_id": plan_id }),
        ),
        ("workgraph_register_read", json!({ "work_id": plan_id })),
    ] {
        assert_eq!(
            refused(call(&unbound, name, arguments).await),
            WorkRegisterRefusal::ActorRequired,
            "{name}"
        );
    }

    // A refusal keeps its typed form beside its text: its code, and for a
    // stale version the two versions.
    let opened = committed(
        &liaison,
        "workgraph_register_open",
        json!({ "work_id": plan_id, "input_key": "open-1" }),
    )
    .await;
    let stale = call(
        &liaison,
        "workgraph_register_name",
        json!({
            "responsibility_id": opened["responsibility_id"],
            "expected_version": 7,
            "participant": key_of("reviewer"),
            "role": "informed",
            "input_key": "name-1",
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(
        stale.refusal(),
        Some(&WorkRegisterRefusal::StaleRegisterVersion {
            expected: 7,
            current: 1
        })
    );
    let text = stale.to_string();
    assert!(text.ends_with("(code stale_register_version)"), "{text}");
    let error = stale.into_tool_error();
    assert_eq!(
        error.structured_data(),
        Some(json!({
            "refusal": { "code": "stale_register_version", "expected": 7, "current": 1 }
        }))
    );
    let exists = call(
        &liaison,
        "workgraph_register_open",
        json!({ "work_id": plan_id, "input_key": "open-2" }),
    )
    .await
    .unwrap_err();
    let code = exists.refusal().map(WorkRegisterRefusal::code);
    assert_eq!(code, Some("responsibility_exists"));
    assert!(WORK_REGISTER_REFUSAL_CODES.contains(&"responsibility_exists"));
    assert_eq!(
        exists.into_tool_error().structured_data(),
        Some(json!({ "refusal": { "code": "responsibility_exists" } }))
    );
}

#[path = "register_withdrawal_rows.rs"]
mod withdrawals;

/// The first eight write tools are exercised together. The three
/// withdrawal tools use separate rulings in the rows above.
const WRITE_TOOL_NAMES: &[&str] = &[
    "workgraph_register_open",
    "workgraph_register_delegate",
    "workgraph_register_name",
    "workgraph_register_bind_decider",
    "workgraph_register_propose",
    "workgraph_register_answer",
    "workgraph_register_rule",
    "workgraph_register_take_over",
];

/// One committed call of a tool that writes.
struct Write {
    tool: &'static str,
    /// The service of the party that made the call.
    by: WorkRegisterService,
    args: Value,
    answer: Value,
    /// That party's own read of the responsibility, right after the call.
    read: Value,
}

/// The names of an answer's members, whatever order it holds them in.
fn members(value: &Value) -> std::collections::BTreeSet<&str> {
    value
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect()
}

fn names<const N: usize>(members: [&'static str; N]) -> std::collections::BTreeSet<&'static str> {
    members.into_iter().collect()
}

/// One committed call of each of the first eight write tools, on one
/// responsibility: the liaison opens it, delegates, names a reviewer, binds
/// the chair and proposes; the reviewer answers; the chair rules; the
/// liaison's later seat takes over. `form` is the `answer` argument every call
/// states, if any. Answers the calls and the responsibility's id.
async fn the_eight_writes(rig: &Rig, form: Option<&str>) -> (Vec<Write>, String) {
    let stated = |mut args: Value| {
        if let Some(form) = form {
            args["answer"] = json!(form);
        }
        args
    };
    let plan = rig.held_item(&member("liaison"), "release plan").await;
    let migration = rig.held_item(&member("worker"), "migration").await;
    rig.part_of(&migration, &plan).await;
    rig.host.grant(
        party("chair", 5),
        &plan.id,
        scope(&["release.cut", "release.scope"]),
    );
    let plan_id = plan.id.as_str();
    let migration_id = migration.id.as_str();
    let mut writes: Vec<Write> = Vec::new();
    let mut id = String::new();
    let mut proposal = String::new();

    for &tool in WRITE_TOOL_NAMES {
        let (by, args) = match tool {
            "workgraph_register_open" => (
                rig.as_actor("liaison", 3),
                json!({ "work_id": plan_id, "input_key": "open-1" }),
            ),
            "workgraph_register_delegate" => (
                rig.as_actor("liaison", 3),
                json!({
                    "responsibility_id": id,
                    "expected_version": 1,
                    "child_work_id": migration_id,
                    "to": key_of("worker"),
                    "input_key": "delegate-1",
                }),
            ),
            "workgraph_register_name" => (
                rig.as_actor("liaison", 3),
                json!({
                    "responsibility_id": id,
                    "expected_version": 2,
                    "participant": key_of("reviewer"),
                    "role": "consulted",
                    "input_key": "name-1",
                }),
            ),
            "workgraph_register_bind_decider" => (
                rig.as_actor("liaison", 3),
                json!({
                    "responsibility_id": id,
                    "expected_version": 3,
                    "decider": key_of("chair"),
                    "scope": ["release.cut", "release.scope"],
                    "input_key": "bind-1",
                }),
            ),
            "workgraph_register_propose" => (
                rig.as_actor("liaison", 3),
                json!({
                    "responsibility_id": id,
                    "expected_version": 4,
                    "scope": ["release.cut"],
                    "affects": [plan_id, migration_id],
                    "question": "Cut on Friday?",
                    "input_key": "propose-1",
                }),
            ),
            "workgraph_register_answer" => (
                rig.as_actor("reviewer", 1),
                json!({
                    "responsibility_id": id,
                    "expected_version": 5,
                    "proposal_id": proposal,
                    "text": "The migration is not ready.",
                    "input_key": "answer-1",
                }),
            ),
            "workgraph_register_rule" => (
                rig.as_actor("chair", 5),
                json!({
                    "responsibility_id": id,
                    "expected_version": 6,
                    "proposal_id": proposal,
                    "verdict": "approved",
                    "statement": "Cut on Friday.",
                    "input_key": "rule-1",
                }),
            ),
            "workgraph_register_take_over" => {
                // The host seats a later generation of the liaison on the
                // responsibility.
                rig.host.seat("liaison", 9);
                rig.host
                    .succeed(&plan.id, party("liaison", 3), party("liaison", 9));
                (
                    rig.as_actor("liaison", 9),
                    json!({ "work_id": plan_id, "expected_version": 7, "input_key": "take-9" }),
                )
            }
            other => panic!("{other} is no tool that writes"),
        };
        let args = stated(args);
        let answer = call(&by, tool, args.clone()).await.unwrap();
        assert_eq!(answer["outcome"], "committed", "{tool}: {answer}");
        if tool == "workgraph_register_open" {
            id = answer["receipt"]["responsibility_id"]
                .as_str()
                .expect("the opened responsibility")
                .to_string();
        }
        if tool == "workgraph_register_propose" {
            proposal = answer["receipt"]["proposal_id"]
                .as_str()
                .expect("the proposal")
                .to_string();
        }
        let read = call(
            &by,
            "workgraph_register_read",
            json!({ "responsibility_id": id }),
        )
        .await
        .unwrap_or_else(|error| panic!("{tool}: its caller reads what it wrote: {error:?}"));
        writes.push(Write {
            tool,
            by,
            args,
            answer,
            read,
        });
    }
    (writes, id)
}

/// A tool that writes answers the service's outcome with its receipt, and
/// nothing else, where its call states no `answer`. On a repeat the same
/// two members are returned only to a caller still entitled to the receipt.
async fn a_write_that_states_no_answer_is_answered_its_outcome_and_receipt_alone(kind: StoreKind) {
    let rig = Rig::on(kind);
    let (writes, _) = the_eight_writes(&rig, None).await;
    for write in &writes {
        let tool = write.tool;
        assert_eq!(
            members(&write.answer),
            names(["outcome", "receipt"]),
            "{tool}: {}",
            write.answer
        );
        let again = call(&write.by, tool, write.args.clone()).await;
        if WRITE_TOOL_NAMES[..5].contains(&tool) {
            assert_eq!(
                refused(again),
                WorkRegisterRefusal::ResponsibilityNotFound,
                "{tool}"
            );
        } else {
            assert_eq!(
                again.unwrap(),
                json!({ "outcome": "replayed", "receipt": write.answer["receipt"] }),
                "{tool}"
            );
        }
    }
}

/// With `answer: "full"` a write is answered the same outcome and receipt
/// and, beside them as `readback`, the responsibility as its caller reads
/// it after the write: member for member what `workgraph_register_read`
/// answers that caller, whatever its part (the responsible party, a
/// consulted participant, the decider).
///
/// The form is no part of the input. The same key with another form is the
/// same input: it is answered `replayed` with the first receipt, in the
/// form the repeat asks for, provided its caller can still read the receipt.
/// The member whose seat was taken over is refused in every answer form.
///
/// RED before the argument existed: a call that states `answer` was
/// refused as an unknown field.
async fn a_write_asked_for_the_whole_answer_adds_its_caller_s_own_readback(kind: StoreKind) {
    let rig = Rig::on(kind);
    let (writes, id) = the_eight_writes(&rig, Some("full")).await;
    for write in &writes {
        let tool = write.tool;
        assert_eq!(
            members(&write.answer),
            names(["outcome", "readback", "receipt"]),
            "{tool}: {}",
            write.answer
        );
        assert_eq!(
            write.answer["readback"], write.read,
            "{tool}: the readback beside the receipt is the caller's own read"
        );
    }

    // After the take-over, every input again in each form.
    let steps = rig.steps().await;
    for write in &writes {
        let tool = write.tool;
        let first = json!({ "outcome": "replayed", "receipt": write.answer["receipt"] });
        let mut as_receipt = write.args.clone();
        as_receipt["answer"] = json!("receipt");
        let mut unstated = write.args.clone();
        unstated.as_object_mut().unwrap().remove("answer");
        // The predecessor made the first five inputs. Even a receipt-only
        // retry by that seat returns the same refusal as a read.
        if WRITE_TOOL_NAMES[..5].contains(&tool) {
            for args in [as_receipt, unstated, write.args.clone()] {
                assert_eq!(
                    refused(call(&write.by, tool, args).await),
                    WorkRegisterRefusal::ResponsibilityNotFound,
                    "{tool}"
                );
            }
            continue;
        }
        for args in [as_receipt, unstated] {
            assert_eq!(call(&write.by, tool, args).await.unwrap(), first, "{tool}");
        }
        let read_now = call(
            &write.by,
            "workgraph_register_read",
            json!({ "responsibility_id": id }),
        )
        .await
        .unwrap();
        let mut full = first;
        full["readback"] = read_now;
        assert_eq!(
            call(&write.by, tool, write.args.clone()).await.unwrap(),
            full,
            "{tool}"
        );
    }
    assert_eq!(rig.steps().await, steps, "no repeat wrote");
}

/// Any other word for `answer` is refused as an invalid argument before
/// the service is asked, for each of these eight tools, and nothing is
/// written. A refusal of the service is the same refusal whatever answer
/// was asked for: its text and its typed form are equal with `answer`
/// absent, with `receipt` and with `full`.
///
/// RED before the argument existed: `receipt` and `full` were refused as
/// an unknown field, which is another answer than the service's.
async fn the_answer_form_changes_no_refusal_and_another_word_is_no_form(kind: StoreKind) {
    let rig = Rig::on(kind);
    let (writes, _) = the_eight_writes(&rig, None).await;
    let steps = rig.steps().await;

    for write in &writes {
        let tool = write.tool;
        for word in [
            json!("everything"),
            json!("Full"),
            json!("summary"),
            json!(1),
        ] {
            let mut args = write.args.clone();
            args["answer"] = word.clone();
            let message = invalid(call(&write.by, tool, args).await);
            assert!(!message.is_empty(), "{tool} with answer {word}");
        }
    }

    // A party that takes no part makes each input under a key of its own:
    // every one is refused, and the same in each form.
    let outsider = rig.as_actor("outsider", 2);
    for write in &writes {
        let tool = write.tool;
        let mut args = write.args.clone();
        args["input_key"] = json!(format!("outsider-{tool}"));
        let unstated = call(&outsider, tool, args.clone())
            .await
            .expect_err("a party that takes no part is refused");
        assert!(unstated.refusal().is_some(), "{tool}: {unstated:?}");
        for form in ["receipt", "full"] {
            let mut stated = args.clone();
            stated["answer"] = json!(form);
            let refused = call(&outsider, tool, stated)
                .await
                .expect_err("a party that takes no part is refused");
            assert_eq!(refused.refusal(), unstated.refusal(), "{tool} with {form}");
            assert_eq!(
                refused.to_string(),
                unstated.to_string(),
                "{tool} with {form}"
            );
            assert_eq!(
                refused.into_tool_error().structured_data(),
                unstated.clone().into_tool_error().structured_data(),
                "{tool} with {form}"
            );
        }
    }
    assert_eq!(rig.steps().await, steps, "no refused call wrote");
}

/// Run every listed row on the Memory stores and on the SQLite store.
macro_rules! register_tool_rows {
    ($($row:ident),* $(,)?) => {
        mod on_memory {
            $(
                #[tokio::test]
                async fn $row() {
                    super::$row(super::StoreKind::Memory).await;
                }
            )*
        }

        #[cfg(not(target_arch = "wasm32"))]
        mod on_sqlite {
            $(
                #[tokio::test]
                async fn $row() {
                    super::$row(super::StoreKind::Sqlite).await;
                }
            )*
        }
    };
}

register_tool_rows!(
    the_participant_interprets_and_only_the_decider_rules,
    a_decision_is_made_and_read_through_the_tools,
    a_tool_adds_nothing_to_the_services_answer,
    a_write_that_states_no_answer_is_answered_its_outcome_and_receipt_alone,
    a_write_asked_for_the_whole_answer_adds_its_caller_s_own_readback,
    the_answer_form_changes_no_refusal_and_another_word_is_no_form,
);
