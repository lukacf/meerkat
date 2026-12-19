use super::*;
use crate::{Id, PortableTeam};

fn read(member: &str) -> Read {
    Read {
        identity: Id::new(member).unwrap(),
        operation: Id::new("documents.read").unwrap(),
        resource: Id::new("minutes").unwrap(),
        purpose: Id::new("check-dates").unwrap(),
        name: "minutes".into(),
        mcp_server: Some(Id::new("documents").unwrap()),
        public_arguments: Default::default(),
    }
}

#[test]
fn only_typed_selections_and_decisions_enter_the_host() {
    let review =
        json!({"action":"review","operation":"grant","identity":"research:main","tool":"minutes"});
    let decision = json!({"action":"confirm","review_id":Uuid::new_v4()});
    let daily = json!({"action":"daily","flow":"briefing","time":"09:00","timezone":"UTC"});
    let results = json!({"action":"run_results","run_id":Uuid::new_v4()});
    for valid in [
        &results,
        &json!({"action":"run_status","run_id":Uuid::new_v4()}),
        &review,
        &decision,
        &daily,
        &json!({"action":"run_once","flow":"briefing"}),
        &json!({"action":"controls"}),
    ] {
        serde_json::from_value::<Request>(valid.clone()).unwrap();
        for field in [
            "idempotency_key",
            "duration_ms",
            "method",
            "role_targets",
            "grant_id",
            "target",
            "params",
            "approved",
            "server",
        ] {
            let mut invalid = valid.clone();
            invalid[field] = json!("override");
            assert!(
                serde_json::from_value::<Request>(invalid).is_err(),
                "{field}"
            );
        }
    }
    for invalid in [
        json!({"action":"review","operation":"grant","tool":"minutes"}),
        json!({"action":"review","operation":"rpc","tool":"minutes","identity":"research:main"}),
        json!({"action":"confirm"}),
        json!({"action":"run_results","run_id":"unknown"}),
        json!({"action":"run_status"}),
        json!({"action":"run_status","run_id":"unknown"}),
        json!({"action":"run_status","run_id":Uuid::new_v4(),"flow":"briefing"}),
        json!({"action":"run_status","run_id":Uuid::new_v4(),"outputs":true}),
        json!({"action":"run_once","flow":"briefing","params_json":{}}),
        json!({"action":"run_once","flow":"briefing","time":"09:00"}),
        json!({"action":"run_once","flow":"briefing","run_id":Uuid::new_v4()}),
        json!({"action":"grant","tool":"minutes"}),
        json!({"action":"unschedule","id":"not-an-id"}),
    ] {
        assert!(serde_json::from_value::<Request>(invalid).is_err());
    }
}

#[test]
fn access_requires_one_member_scope_and_a_complete_live_grant_list() {
    let mut review = Review {
        available: vec![read("research:main"), read("editor:main")],
        ..Default::default()
    };
    let row = selection(&review, "research:main", "minutes").unwrap();
    assert!(selection(&review, "research:main", "other").is_err());
    assert!(selection(&review, "missing:main", "minutes").is_err());
    let gate = json!({"gated":{"mcp_servers":["documents"]}});
    let mut list = json!({"gate":{"running":gate,"next_build":gate},"grants":[]});
    let view = |list: &Value| read_view(&review, row, list);
    assert_eq!(check_grants(Operation::Grant, &view(&list)), Ok(None));
    list["unreadable"] = json!([{"grant_id":"unreadable"}]);
    assert!(check_grants(Operation::Grant, &view(&list)).is_err());
    list["unreadable"] = json!([]);
    let grant = json!({
        "subject":{"kind":"identity","identity":"research:main"},
        "status":"active","grant_id":"live","expires_at_ms":1000,
        "target":row.target(),"reason":"must not cross the operator channel"
    });
    let mut unrelated = grant.clone();
    unrelated["subject"]["identity"] = json!("editor:main");
    list["grants"] = json!([grant, unrelated]);
    let active = view(&list);
    assert_eq!(
        active["active"],
        json!([{"grant_id":"live","expires_at_ms":1000}])
    );
    assert!(check_grants(Operation::Grant, &active).is_err());
    assert_eq!(
        check_grants(Operation::Revoke, &active),
        Ok(Some("live".into()))
    );
    assert!(check_grants(Operation::Respawn, &active).is_ok());
    list["gate"]["running"] = json!({"gated":{"tools":["minutes"]}});
    assert!(check_grants(Operation::Respawn, &view(&list)).is_err());
    list["grants"] = json!([grant, grant]);
    assert!(check_grants(Operation::Revoke, &view(&list)).is_err());
    review.available.push(read("research:main"));
    assert!(selection(&review, "research:main", "minutes").is_err());
}

#[test]
fn approvals_are_single_use_and_bound_to_the_reviewed_receipt() {
    let row = read("research:main");
    let plan = |id: &str| Plan {
        summary: "Revoke",
        details: json!({"read":{"active":[{"grant_id":id}]}}),
        account: None,
        effect: Effect::Revoke(&row, id.to_string()),
    };
    let offer = |commands: &mut Commands| {
        let request = Request::Review {
            operation: Operation::Revoke,
            identity: "research:main".into(),
            tool: "minutes".into(),
        };
        serde_json::from_value::<Uuid>(commands.offer(request, plan("first"))["review_id"].clone())
            .unwrap()
    };
    let mut commands = Commands::default();
    let first = offer(&mut commands);
    assert!(
        commands
            .take(first)
            .unwrap()
            .validate(plan("second"))
            .is_err()
    );
    assert!(commands.take(first).is_err());
    let replaced = offer(&mut commands);
    let current = offer(&mut commands);
    assert_ne!(replaced, current);
    assert!(commands.take(replaced).is_err());
    assert!(commands.take(current).is_err());
    let current = offer(&mut commands);
    commands.pending.as_mut().unwrap().offered -= Duration::from_secs(301);
    assert!(commands.take(current).is_err());
    let current = offer(&mut commands);
    assert!(
        commands
            .take(current)
            .unwrap()
            .validate(plan("first"))
            .is_ok()
    );
    assert!(commands.take(current).is_err());
}

#[tokio::test]
async fn daily_review_round_trips_through_the_destination_calendar() {
    let team = PortableTeam::parse(
        "launch-desk",
        include_bytes!("../../../tests/fixtures/portable/briefing.json"),
    )
    .unwrap();
    let mut review = Review {
        flows: operator::Workflows::from_team(&team).unwrap(),
        ..Default::default()
    };
    review.flows.binding = "original".into();
    for (time, zone, flow, params) in [
        ("25:00", "UTC", "briefing", "{}"),
        ("09:02", "UTC briefing", "briefing", "{}"),
        ("09:02", "Europe//Stockholm", "briefing", "{}"),
        ("09:02", "UTC", "briefing {}", "{}"),
        ("09:02", "UTC", "briefing", "[]"),
        ("09:02", "UTC", "briefing", r#"{"nested":{"v":1,"v":2}}"#),
    ] {
        assert!(daily_request(&review, time, zone, flow, params).is_err());
    }
    let (spec, details) = daily_request(
        &review,
        "09:02",
        "Europe/Stockholm",
        "briefing",
        r#"{"role_targets":"input only","topic":"updates","id":18446744073709551615}"#,
    )
    .unwrap();
    let params: Value = serde_json::from_str(daily::workflow(&spec.target).unwrap()).unwrap();
    assert_eq!(details["operation"], "daily");
    assert_eq!(details["time"], "09:02");
    assert_eq!(details["timezone"], "Europe/Stockholm");
    assert_eq!(details["flow"], params["request"]["flow_id"]);
    assert_eq!(details["definition_digest"], params["definition"]);
    assert_eq!(details["all_steps_receive_parameters"], true);
    assert_eq!(details["steps"], review.flows.report()["briefing"]["steps"]);
    let text = details["spec_json"].as_str().unwrap();
    assert_eq!(details["spec"], serde_json::to_value(&spec).unwrap());
    assert_eq!(
        text,
        serde_json::to_string_pretty(&details["spec"]).unwrap()
    );
    assert!(text.contains("18446744073709551615"));
    assert_eq!(
        serde_json::from_str::<Value>(text).unwrap(),
        details["spec"]
    );
    assert_eq!(
        params["request"]["role_targets"]["research"],
        json!(["research:main"])
    );
    assert_eq!(params["request"]["params"]["role_targets"], "input only");
    let dir = tempfile::tempdir().unwrap();
    let owner = daily::calendar(dir.path(), None).await.unwrap();
    let row = owner.create(spec).await.unwrap();
    let row = owner.get(&row.schedule_id).await.unwrap();
    let stored: Value = serde_json::from_str(daily::workflow(&row.target).unwrap()).unwrap();
    assert_eq!(stored, params);
    assert_eq!(stored["request"]["params"]["id"].as_u64(), Some(u64::MAX));
    assert_eq!(
        details["effective_params_json"],
        stored["request"]["params"].to_string()
    );
    let view = schedule_view(&review, &row);
    assert_eq!(view["current"], true);
    assert_eq!(view["flow"], "briefing");
    assert_eq!(view["time"], "09:02");
    assert_eq!(view["timezone"], "Europe/Stockholm");
    assert_eq!(view["phase"], "active");
    review.flows.binding = "changed".into();
    assert_eq!(schedule_view(&review, &row)["current"], false);
    owner.delete(&row.schedule_id).await.unwrap();
    assert!(owner.list().await.unwrap().is_empty());
}

#[test]
fn run_once_uses_the_reviewed_workflow_and_the_same_bounded_inputs_as_daily() {
    let (review, _, _) = crate::release_run::tests::fixture();
    let Request::RunOnce { flow, params_json } =
        serde_json::from_value(json!({"action":"run_once","flow":"prototype"})).unwrap()
    else {
        panic!("expected a one-time workflow review")
    };
    assert_eq!(params_json, "{}");
    assert!(run_once_plan(&review, "other", "{}").is_err());
    assert!(daily_request(&review, "09:02", "UTC", "other", "{}").is_err());
    let oversized = format!("{}{{}}", " ".repeat(16384));
    for invalid in ["[]", "null", r#"{"a":{"x":1,"x":2}}"#, &oversized] {
        assert!(run_once_plan(&review, &flow, invalid).is_err());
        assert!(daily_request(&review, "09:02", "UTC", &flow, invalid).is_err());
    }

    let inputs = r#"{ "role_targets": "input only", "topic": "test" }"#;
    let plan = run_once_plan(&review, &flow, inputs).unwrap();
    let large = r#"{"id":18446744073709551615}"#;
    let exact = run_once_plan(&review, &flow, large).unwrap();
    assert_eq!(exact.details["effective_params_json"], large);
    let overflow = r#"{"id":18446744073709551617}"#;
    let changed = run_once_plan(&review, &flow, overflow).unwrap();
    let Effect::RunOnce(_, sent) = changed.effect else {
        panic!("expected workflow parameters")
    };
    assert_eq!(changed.details["params_json"], overflow);
    assert_eq!(
        changed.details["effective_params_json"],
        sent["params"].to_string()
    );
    assert_eq!(plan.details["operation"], "run_once");
    assert_eq!(plan.details["flow"], flow);
    assert_eq!(plan.details["params_json"], inputs);
    assert_eq!(
        plan.details["steps"],
        review.flows.report()["prototype"]["steps"]
    );
    assert_eq!(
        plan.details["steps"][1]["receives_outputs_from"],
        json!(["build"])
    );
    let Effect::RunOnce(_, request) = plan.effect else {
        panic!("unexpected effect")
    };
    assert_eq!(request["flow_id"], "prototype");
    assert_eq!(request["params"]["role_targets"], "input only");
    assert_eq!(
        request["role_targets"],
        json!({"producer":["producer:main"],"tester":["tester:main"]})
    );
    assert!(request.get("idempotency_key").is_none());
    let (daily, details) = daily_request(&review, "09:02", "UTC", &flow, inputs).unwrap();
    let payload: Value = serde_json::from_str(daily::workflow(&daily.target).unwrap()).unwrap();
    assert_eq!(request, payload["request"]);
    for key in [
        "flow",
        "params_json",
        "effective_params_json",
        "definition_digest",
        "all_steps_receive_parameters",
        "steps",
    ] {
        assert_eq!(details[key], plan.details[key], "{key}");
    }
    let (daily, details) = daily_request(&review, "09:02", "UTC", &flow, overflow).unwrap();
    let payload: Value = serde_json::from_str(daily::workflow(&daily.target).unwrap()).unwrap();
    assert_eq!(details["params_json"], overflow);
    assert_eq!(
        details["effective_params_json"],
        payload["request"]["params"].to_string()
    );
    assert_eq!(
        details["effective_params_json"],
        changed.details["effective_params_json"]
    );
}

#[test]
fn daily_review_tracks_recipient_changes_even_with_the_same_workflow_digest() {
    let mut team = PortableTeam::parse(
        "launch-desk",
        include_bytes!("../../../tests/fixtures/portable/briefing.json"),
    )
    .unwrap();
    let schedule = |team: &PortableTeam| {
        let review = Review {
            flows: operator::Workflows::from_team(team).unwrap(),
            ..Default::default()
        };
        let (spec, details) = daily_request(&review, "09:02", "UTC", "briefing", "{}").unwrap();
        let payload: Value = serde_json::from_str(daily::workflow(&spec.target).unwrap()).unwrap();
        assert_eq!(details["definition_digest"], payload["definition"]);
        assert_eq!(details["effective_params_json"], "{}");
        (details, payload["request"]["role_targets"].clone())
    };
    let (original, _) = schedule(&team);
    let member = team
        .roster
        .iter_mut()
        .find(|m| m.identity.as_str() == "research:main")
        .unwrap();
    member.identity =
        meerkat_mobkit::identity_first::AgentIdentity::parse("research:other").unwrap();
    let (reassigned, targets) = schedule(&team);
    assert_eq!(
        original["definition_digest"],
        reassigned["definition_digest"]
    );
    assert_ne!(original["steps"], reassigned["steps"]);
    assert_eq!(targets["research"], json!(["research:other"]));
    assert!(
        reassigned["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|step| step["step"] == "research" && step["member"] == "research:other")
    );

    team.definition
        .flows
        .values_mut()
        .next()
        .unwrap()
        .description = Some("changed".into());
    let (updated, _) = schedule(&team);
    assert_ne!(
        reassigned["definition_digest"],
        updated["definition_digest"]
    );
    assert_eq!(reassigned["steps"], updated["steps"]);
}

#[test]
fn run_once_consumes_the_review_even_when_meta_admission_is_uncertain() {
    let (review, run_id, _) = crate::release_run::tests::fixture();
    let mut commands = Commands::default();
    let offer = |commands: &mut Commands| {
        let request = Request::RunOnce {
            flow: "prototype".into(),
            params_json: "{}".into(),
        };
        let offer = commands.offer(request, run_once_plan(&review, "prototype", "{}").unwrap());
        serde_json::from_value::<Uuid>(offer["review_id"].clone()).unwrap()
    };
    let stale = offer(&mut commands);
    let changed = run_once_plan(&review, "prototype", r#"{"changed":true}"#).unwrap();
    assert!(commands.take(stale).unwrap().validate(changed).is_err());
    assert!(commands.take(stale).is_err());

    let id = offer(&mut commands);
    let plan = run_once_plan(&review, "prototype", "{}").unwrap();
    let Effect::RunOnce(workflow, request) = commands.take(id).unwrap().validate(plan).unwrap()
    else {
        panic!("expected one workflow submission")
    };
    for uncertain in [
        Err(UNCONFIRMED),
        Ok(json!({"run_id":run_id})),
        Ok(json!({"run_id":run_id,"role_targets":{"producer":["guest:main"]}})),
        Ok(json!({"run_id":"unknown","role_targets":request["role_targets"]})),
    ] {
        assert!(
            run_receipt(workflow, uncertain)
                .unwrap_err()
                .contains("unconfirmed")
        );
        assert!(commands.take(id).is_err());
    }
    let reply = json!({"run_id":run_id, "role_targets":request["role_targets"]});
    assert_eq!(
        run_receipt(workflow, Ok(reply)).unwrap(),
        format!("Workflow started. Run ID {run_id}")
    );
}
