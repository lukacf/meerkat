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
fn login_receipt_distinguishes_a_refused_account_from_an_uncertain_result() {
    use login::{Failure, Refusal};

    let mismatch = Refusal::AccountMismatch.message();
    assert_eq!(
        login_receipt(Err(Failure::Refused(Refusal::AccountMismatch))),
        Ok(mismatch)
    );
    // The very same words cannot promote an uncertain result to a receipt.
    assert_eq!(
        login_receipt(Err(Failure::Unconfirmed(mismatch))),
        Err(mismatch)
    );
    let exchange = login::completion_error(&meerkat::McpOAuthError::TokenExchangeFailed {
        server_name: "private-server".into(),
        reason: "private-detail".into(),
    });
    assert_eq!(
        login_receipt(Err(exchange)),
        Ok(Refusal::Exchange.message())
    );
    let unsettled = login::completion_error(&meerkat::McpOAuthError::CommitUnsettled {
        server_name: "private-server".into(),
    });
    assert!(login_receipt(Err(unsettled)).is_err());
    assert_eq!(
        login_receipt(Ok(())),
        Ok("Account authorized. Check member grants separately.")
    );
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
        &json!({"action":"run_inputs","run_id":Uuid::new_v4(),"flow":"briefing","definition_digest":format!("sha256:{}", "a".repeat(64))}),
        &json!({"action":"run_status","run_id":Uuid::new_v4()}),
        &review,
        &json!({"action":"review","operation":"verify_inputs","identity":"research:main","tool":"minutes"}),
        &decision,
        &daily,
        &json!({"action":"run_once","flow":"briefing"}),
        &json!({"action":"controls"}),
        &json!({"action":"registry","keyword":"docs","confirm":"search"}),
        &json!({"action":"discover","url":"https://example.org/mcp","confirm":"inspect example.org"}),
        &json!({"action":"inspect","url":"https://example.org/mcp","operation":"read","inventory_id":Uuid::new_v4()}),
        &json!({"action":"recent_public_reads","identity":"research:main"}),
        &json!({"action":"check_installation","identity":"research:main","tool":"minutes"}),
        &json!({"action":"retire_live_read","identity":"research:main","tool":"minutes"}),
        &json!({"action":"public_read_fingerprints","identity":"research:main"}),
    ] {
        serde_json::from_value::<Request>(valid.clone()).unwrap();
        for field in [
            "missing_reads",
            "row_sha256",
            "source",
            "can_retire",
            "receipt_sha256",
            "public_arguments",
            "verified",
            "missing_read",
            "proposed_read",
            "public_search",
            "slack_page",
            "idempotency_key",
            "duration_ms",
            "grant_window",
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
        json!({"action":"discover","url":"https://example.org/mcp"}),
        json!({"action":"inspect","url":"https://example.org/mcp"}),
        json!({"action":"inspect","url":"https://example.org/mcp","operation":"read"}),
        json!({"action":"inspect","url":"https://example.org/mcp","operation":"read","inventory_id":"invalid"}),
        json!({"action":"inspect","url":"https://example.org/mcp","operation":"read","inventory_id":Uuid::new_v4(),"input_schema":{}}),
        json!({"action":"review","operation":"grant","tool":"minutes"}),
        json!({"action":"review","operation":"rpc","tool":"minutes","identity":"research:main"}),
        json!({"action":"confirm"}),
        json!({"action":"run_results","run_id":"unknown"}),
        json!({"action":"run_inputs","run_id":Uuid::new_v4(),"flow":"briefing","definition_digest":format!("sha256:{}", "a".repeat(64)),"params_json":"{}"}),
        json!({"action":"run_inputs","run_id":Uuid::new_v4(),"flow":"briefing"}),
        json!({"action":"run_inputs","run_id":Uuid::new_v4(),"definition_digest":format!("sha256:{}", "a".repeat(64))}),
        json!({"action":"run_inputs","run_id":FIRST.to_uppercase(),"flow":"briefing","definition_digest":format!("sha256:{}", "a".repeat(64))}),
        json!({"action":"run_inputs","run_id":Uuid::nil(),"flow":"briefing","definition_digest":format!("sha256:{}", "a".repeat(64))}),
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
fn only_the_running_host_requires_an_inventory_id() {
    let mut request =
        json!({"action":"inspect","url":"https://example.org/mcp","operation":"read"});
    assert!(serde_json::from_value::<crate::startup_review::Action>(request.clone()).is_ok());
    assert!(serde_json::from_value::<Request>(request.clone()).is_err());
    let id = Uuid::new_v4();
    request["inventory_id"] = json!(id);
    assert!(serde_json::from_value::<crate::startup_review::Action>(request.clone()).is_err());
    assert!(matches!(serde_json::from_value::<Request>(request),
        Ok(Request::Inspect { inventory_id, .. }) if inventory_id == id));
}

#[test]
fn registry_requests_require_a_keyword_confirmation_and_exact_optional_digest() {
    let digest = crate::ContentDigest::of_bytes(b"page");
    let mut request =
        json!({"action":"registry","keyword":"docs","confirm":"search","after":digest});
    assert!(matches!(
        serde_json::from_value::<Request>(request.clone()),
        Ok(Request::Registry(Search { after: Some(after), .. })) if after == digest
    ));
    for field in ["keyword", "confirm"] {
        let mut missing = request.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(serde_json::from_value::<Request>(missing).is_err());
    }
    for field in ["cursor", "url", "registry_remaining"] {
        let mut extra = request.clone();
        extra[field] = json!("other");
        assert!(serde_json::from_value::<Request>(extra).is_err());
    }
    for invalid in [
        Value::Null,
        json!(""),
        json!("opaque"),
        json!("A".repeat(64)),
    ] {
        request["after"] = invalid;
        assert!(serde_json::from_value::<Request>(request.clone()).is_err());
    }
}

#[test]
fn registry_requires_host_permission_and_preserves_any_pending_review() {
    let mut commands = Commands::default();
    let controls = |commands: &mut Commands, review: &Review| {
        let mut view = json!({});
        commands.registry_controls(review, &mut view);
        view
    };
    assert_eq!(controls(&mut commands, &Review::default()), json!({}));
    let (mut review, _, _) = crate::release_run::tests::fixture();
    review.allow_public = true;
    assert_eq!(
        controls(&mut commands, &review),
        json!({"registry_remaining":8, "preview_public":true})
    );
    let offer = commands.offer(
        Request::RunOnce {
            flow: "prototype".into(),
            params_json: "{}".into(),
        },
        run_once_plan(&review, "prototype", "{}").unwrap(),
    );
    assert_eq!(controls(&mut commands, &review), json!({}));
    assert!(commands.registry(&review).is_none());
    let id = serde_json::from_value(offer["review_id"].clone()).unwrap();
    assert!(commands.take(id).is_ok());
    assert_eq!(commands.registry(&review).unwrap().remaining(), 8);
    commands.offer(
        Request::RunOnce {
            flow: "prototype".into(),
            params_json: "{}".into(),
        },
        run_once_plan(&review, "prototype", "{}").unwrap(),
    );
    let abandoned = commands.pending.as_mut().unwrap();
    abandoned.offered -= REVIEW_TTL;
    let id = abandoned.id;
    assert_eq!(commands.registry(&review).unwrap().remaining(), 8);
    assert_eq!(commands.pending.as_ref().unwrap().id, id);
    assert!(commands.take(id).is_err());
}

const FIRST: &str = "e73692cf-7570-4307-8687-d9be8a888940";
const SECOND: &str = "103dd5df-8554-5bdd-8b0e-e86024157047";

fn revoke(id: &str) -> Operation {
    Operation::Revoke {
        grant_id: ToolGrantId::parse(id).unwrap(),
    }
}

#[test]
fn only_revoke_requires_an_exact_core_grant_id() {
    let mut request =
        json!({"action":"review","operation":"revoke","identity":"research:main","tool":"minutes"});
    assert!(serde_json::from_value::<Request>(request.clone()).is_err());
    for id in [
        Value::Null,
        json!(1),
        json!(""),
        json!("unknown"),
        json!(FIRST.to_uppercase()),
        json!("00000000-0000-0000-0000-000000000000"),
    ] {
        request["grant_id"] = id;
        assert!(serde_json::from_value::<Request>(request.clone()).is_err());
    }
    for id in [FIRST, SECOND] {
        request["grant_id"] = json!(id);
        let Request::Review(access) = serde_json::from_value(request.clone()).unwrap() else {
            panic!("expected review")
        };
        assert_eq!(
            json!(access.operation),
            json!({"operation":"revoke","grant_id":id})
        );
    }
    let mut extra = request.clone();
    extra["target"] = json!({});
    assert!(serde_json::from_value::<Request>(extra).is_err());
    for operation in ["grant", "respawn", "login", "logout", "account"] {
        request["operation"] = json!(operation);
        for id in [json!(FIRST), Value::Null] {
            request["grant_id"] = id;
            assert!(serde_json::from_value::<Request>(request.clone()).is_err());
        }
        request.as_object_mut().unwrap().remove("grant_id");
        let Request::Review(access) = serde_json::from_value(request.clone()).unwrap() else {
            panic!("expected review")
        };
        assert_eq!(json!(access.operation), json!({"operation":operation}));
    }
}

fn direct_grant(row: &Read, id: &str) -> Value {
    json!({
        "subject":{"kind":"identity","identity":row.identity},
        "status":"active","grant_id":id,"expires_at_ms":1000,
        "target":row.target(),"reason":"must not cross the operator channel"
    })
}

#[test]
fn reloaded_public_search_is_visible_in_review_and_keeps_the_tool_grant() -> crate::Result<()> {
    let scope = json!({"member":"researcher:main","operation":"documents.read",
        "resource":"learn-docs","purpose":"fact-check"});
    let public = json!({
        "server":"connect-2","url":"https://example.org/mcp","raw_operation":"search",
        "public_definition_sha256":crate::ContentDigest::of_bytes(b"test"),
        "public_arguments":{"locale":"en"},"public_result_kib":64,
        "public_search":{"parameter":"query","phrases":["Azure Functions hosting","Azure Functions containers"]}
    });
    let mut route = scope.clone();
    route
        .as_object_mut()
        .unwrap()
        .extend(public.as_object().unwrap().clone());
    route["tool"] = json!("learn_docs");
    let mut addition = json!({"local_read_v1":scope,
        "source":{"project":"launch-brief","http_reads":[route]}});
    let bytes = crate::draft::document_bytes(&addition)?;
    let digest = crate::ContentDigest::of_bytes(&bytes);
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    crate::managed::save(root, &bytes, &digest)?;
    let path = crate::managed::verify(root, &digest)?;
    let (team, records) = crate::local_catalog(
        "launch-brief",
        include_bytes!("../../../tests/fixtures/portable/team.json"),
        Some(include_bytes!(
            "../../../examples/portable_team/launch-brief.history.json"
        )),
        &[std::fs::read(&path)?],
    )?;
    let prepared = team.prepare_meta(Some(
        records.host_reads(None)?.allow_unconfigured_optional(),
    ))?;
    let row = &prepared.optional_reads[0];
    assert_eq!(row.name.as_str(), "learn_docs");
    assert!(row.mcp_server.is_none());
    assert_eq!(
        operator::report_with_destination(row, &records)["public_read"],
        public
    );
    let mut review = Review::default();
    review.public_reads.insert(
        row.name.to_string(),
        records.public_read(row.name.as_str()).unwrap(),
    );
    let grants = json!({"gate":{"next_build":{"gated":{"tools":["learn_docs"]}}},"grants":[]});
    let view = read_view(&review, row, &grants, None);
    let operation = Operation::Grant {
        grant_window: GrantWindow::TenMinutes,
    };
    check_grants(&operation, &view)?;
    assert_eq!(
        access_details(&operation, view)["read"]["public_read"],
        public
    );
    let request = operator::grant_request(row);
    assert_eq!(request["target"], json!(row.target()));
    assert!(!request.to_string().contains("Azure Functions"));

    addition["source"]["http_reads"][0]["public_search"]["phrases"][1] = json!("Other search");
    std::fs::write(path, crate::draft::document_bytes(&addition)?)?;
    assert!(crate::managed::verify(root, &digest).is_err());
    Ok(())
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
    let view = |list: &Value| read_view(&review, row, list, None);
    assert!(
        check_grants(
            &Operation::Grant {
                grant_window: GrantWindow::TenMinutes
            },
            &view(&list)
        )
        .is_ok()
    );
    assert!(check_grants(&revoke(FIRST), &view(&list)).is_err());
    list["unreadable"] = json!([{"grant_id":"unreadable"}]);
    assert!(
        check_grants(
            &Operation::Grant {
                grant_window: GrantWindow::TenMinutes
            },
            &view(&list)
        )
        .is_err()
    );
    list["unreadable"] = json!([]);
    let grant = direct_grant(row, FIRST);
    let unrelated = direct_grant(&review.available[1], SECOND);
    list["grants"] = json!([grant, unrelated]);
    let active = view(&list);
    assert_eq!(
        active["active"],
        json!([{"grant_id":FIRST,"expires_at_ms":1000}])
    );
    assert!(
        check_grants(
            &Operation::Grant {
                grant_window: GrantWindow::TenMinutes
            },
            &active
        )
        .is_err()
    );
    assert!(check_grants(&revoke(FIRST), &active).is_ok());
    assert!(check_grants(&revoke(SECOND), &active).is_err());
    assert!(check_grants(&Operation::Respawn {}, &active).is_ok());
    list["gate"]["running"] = json!({"gated":{"tools":["minutes"]}});
    assert!(check_grants(&Operation::Respawn {}, &view(&list)).is_err());
    assert!(check_grants(&revoke(FIRST), &view(&list)).is_ok());
    review.available.push(read("research:main"));
    assert!(selection(&review, "research:main", "minutes").is_err());
}

#[test]
fn revocation_selects_one_of_several_live_grants_and_refuses_ambiguous_lists() {
    let review = Review::default();
    let row = read("research:main");
    let gate = json!({"gated":{"mcp_servers":["documents"]}});
    let mut list = json!({"gate":{"next_build":gate},
        "grants":[direct_grant(&row,FIRST),direct_grant(&row,SECOND)]});
    list["grants"][1]["expires_at_ms"] = json!(2000);
    let view = |list: &Value| read_view(&review, &row, list, None);
    let both = view(&list);
    assert!(
        check_grants(
            &Operation::Grant {
                grant_window: GrantWindow::TenMinutes
            },
            &both
        )
        .is_err()
    );
    assert!(check_grants(&Operation::Respawn {}, &both).is_err());
    for id in [FIRST, SECOND] {
        let operation = revoke(id);
        assert!(check_grants(&operation, &both).is_ok());
        let details = access_details(&operation, both.clone());
        assert_eq!(details["grant_id"], id);
        assert_eq!(
            details["read"]["active"],
            json!([
                {"grant_id":FIRST,"expires_at_ms":1000},{"grant_id":SECOND,"expires_at_ms":2000}
            ])
        );
    }
    for (path, value) in [
        ("/grants/0/grant_id", json!(SECOND)),
        ("/grants/0/grant_id", json!("")),
        ("/grants/0/grant_id", json!("bad")),
        ("/grants/0/expires_at_ms", Value::Null),
        ("/grants/0/expires_at_ms", json!(u64::MAX)),
        ("/grants/1/status", json!("expired")),
        ("/grants/1/status", json!("revoked")),
        ("/grants/1/subject/kind", json!("session")),
        ("/grants/1/target/tools", json!(["minutes", "agenda"])),
    ] {
        let mut changed = list.clone();
        *changed.pointer_mut(path).unwrap() = value;
        let projected = view(&changed);
        assert!(check_grants(&revoke(SECOND), &projected).is_err(), "{path}");
        if path.starts_with("/grants/0/") {
            assert_eq!(projected["complete"], false);
            assert_eq!(projected["active"], json!([]));
        }
    }
    list["unreadable"] = json!([{"grant_id":"other"}]);
    assert!(check_grants(&revoke(SECOND), &view(&list)).is_err());
}

#[test]
fn revocation_needs_the_exact_changed_receipt() {
    let row = read("research:main");
    let id = ToolGrantId::parse(SECOND).unwrap();
    let mut result = json!({"changed":true, "grant":direct_grant(&row,SECOND)});
    result["grant"]["status"] = json!("revoked");
    assert!(check_revocation(&row, &id, &result).is_ok());
    for (path, value) in [
        ("/changed", json!(false)),
        ("/grant/grant_id", json!(FIRST)),
        ("/grant/status", json!("expired")),
        ("/grant/subject/identity", json!("editor:main")),
        ("/grant/target/tools", json!(["other"])),
    ] {
        let mut changed = result.clone();
        *changed.pointer_mut(path).unwrap() = value;
        assert_eq!(check_revocation(&row, &id, &changed), Err(UNCONFIRMED));
    }
}

#[test]
fn approvals_are_single_use_and_bound_to_the_reviewed_receipt() {
    let row = read("research:main");
    let review = Review::default();
    let list = json!({"grants":[direct_grant(&row, FIRST),direct_grant(&row, SECOND)]});
    let plan = |id: &str| Plan {
        summary: "Revoke",
        details: access_details(&revoke(id), read_view(&review, &row, &list, None)),
        account: None,
        effect: Effect::Revoke(&row, ToolGrantId::parse(id).unwrap()),
    };
    let offer = |commands: &mut Commands| {
        let request = Request::Review(Access {
            operation: revoke(FIRST),
            identity: "research:main".into(),
            tool: "minutes".into(),
        });
        serde_json::from_value::<Uuid>(commands.offer(request, plan(FIRST))["review_id"].clone())
            .unwrap()
    };
    let mut commands = Commands::default();
    let first = offer(&mut commands);
    assert!(
        commands
            .take(first)
            .unwrap()
            .validate(plan(SECOND))
            .is_err()
    );
    assert!(commands.take(first).is_err());
    let changed = offer(&mut commands);
    let mut replacement = plan(FIRST);
    replacement.details["read"]["active"][1]["expires_at_ms"] = json!(2000);
    assert!(
        commands
            .take(changed)
            .unwrap()
            .validate(replacement)
            .is_err()
    );
    let replaced = offer(&mut commands);
    let current = offer(&mut commands);
    assert_ne!(replaced, current);
    assert!(commands.take(replaced).is_err());
    assert!(commands.take(current).is_err());
    let current = offer(&mut commands);
    commands.pending.as_mut().unwrap().offered -= Duration::from_secs(301);
    assert!(commands.take(current).is_err());
    let current = offer(&mut commands);
    let effect = commands
        .take(current)
        .unwrap()
        .validate(plan(FIRST))
        .unwrap();
    assert!(matches!(effect, Effect::Revoke(_, id) if id.to_string() == FIRST));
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
    assert!(removal_details(&review, &row).get("replacement").is_none());
    review.flows.binding = "changed".into();
    assert_eq!(schedule_view(&review, &row)["current"], false);
    assert!(removal_details(&review, &row).get("replacement").is_none());
    review.flows.earlier_bindings.push("original".to_owned());
    assert!(schedule_view(&review, &row).get("replacement").is_none());
    let draft = &removal_details(&review, &row)["replacement"];
    assert_eq!(draft["params_json"], details["effective_params_json"]);
    assert_eq!(draft["steps"], details["steps"]);
    assert_eq!(draft["definition_digest"], details["definition_digest"]);
    assert!(!daily::current(&review, &row.target));
    let mut changed = row.clone();
    changed.config.planning_horizon_days += 1;
    assert!(
        removal_details(&review, &changed)
            .get("replacement")
            .is_none()
    );
    changed = row.clone();
    changed.config.name = Some("other".into());
    assert!(
        removal_details(&review, &changed)
            .get("replacement")
            .is_none()
    );
    let mut changed = row.clone();
    let meerkat::TargetBinding::HostRunnable(binding) = &mut changed.target else {
        panic!()
    };
    let mut redirected = stored;
    redirected["request"]["role_targets"]["research"] = json!(["editor:main"]);
    binding.params = Some(meerkat::HostRunnableParams::try_from(redirected).unwrap());
    assert!(
        removal_details(&review, &changed)
            .get("replacement")
            .is_none()
    );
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
fn only_workflow_reviews_for_the_slack_member_show_the_configured_page() {
    let (review, _, _) = crate::release_run::tests::fixture();
    let once = Request::RunOnce {
        flow: "prototype".into(),
        params_json: "{}".into(),
    };
    let daily = Request::Daily {
        time: "09:02".into(),
        timezone: "UTC".into(),
        flow: "prototype".into(),
        params_json: "{}".into(),
    };
    let mut plan = run_once_plan(&review, "prototype", "{}").unwrap();
    let (_, mut scheduled) = daily_request(&review, "09:02", "UTC", "prototype", "{}").unwrap();
    let page = Some(("tester:main", 37));
    for (request, details) in [(&once, &mut plan.details), (&daily, &mut scheduled)] {
        for other in [None, Some(("other:main", 37))] {
            let mut unrelated = details.clone();
            bind_review(&mut unrelated, &review, request, other);
            assert!(unrelated.get("slack_page").is_none());
        }
        let mut expected = details.clone();
        expected["deployment"] = json!(review.flows.binding);
        expected["slack_page"] = json!({"member":"tester:main","limit":37});
        bind_review(details, &review, request, page);
        assert_eq!(*details, expected);
    }
    let mut changed = run_once_plan(&review, "prototype", "{}").unwrap();
    bind_review(
        &mut changed.details,
        &review,
        &once,
        Some(("tester:main", 38)),
    );
    let mut commands = Commands::default();
    commands.offer(once, plan);
    assert!(commands.pending.take().unwrap().validate(changed).is_err());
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

#[test]
fn grant_window_is_reviewed_and_comes_only_from_the_selected_operation() {
    let row = read("research:main");
    let base =
        json!({"action":"review","operation":"grant","identity":"research:main","tool":"minutes"});
    let select = |value: Value| {
        let mut request = base.clone();
        request["grant_window"] = value;
        request
    };
    assert_eq!(json!(GrantWindow::EXTENDED), json!(["1h", "8h", "24h"]));
    for (request, millis) in [
        (base.clone(), 600_000u64),
        (select(json!("1h")), 3_600_000),
        (select(json!("8h")), 28_800_000),
        (select(json!("24h")), 86_400_000),
    ] {
        let Request::Review(access) = serde_json::from_value(request.clone()).unwrap() else {
            panic!()
        };
        let Operation::Grant { grant_window } = access.operation else {
            panic!()
        };
        let details = access_details(&access.operation, json!({}));
        assert_eq!(details.get("grant_window"), request.get("grant_window"));
        let mut expected = operator::grant_request(&row);
        expected["duration_ms"] = json!(millis);
        assert_eq!(operator::grant_request_for(&row, grant_window), expected);
        let mut receipt = json!({"applies":"now","grant":direct_grant(&row,FIRST)});
        receipt["grant"]["issued_at_ms"] = json!(900);
        receipt["grant"]["expires_at_ms"] = json!(900 + millis);
        assert!(grant_receipt(&row, grant_window, &receipt).is_ok());
        for invalid in [json!(899), json!(901 + millis), Value::Null] {
            receipt["grant"]["expires_at_ms"] = invalid;
            assert!(grant_receipt(&row, grant_window, &receipt).is_err());
        }
    }
    for invalid in [
        Value::Null,
        json!(true),
        json!(3600000),
        json!("10m"),
        json!("48h"),
        json!("1H"),
        json!(["1h"]),
        json!({"1h":null}),
    ] {
        assert!(
            serde_json::from_value::<Request>(select(invalid.clone())).is_err(),
            "{invalid}"
        );
    }
    for op in ["login", "respawn", "account", "logout"] {
        let mut request = select(json!("8h"));
        request["operation"] = json!(op);
        assert!(serde_json::from_value::<Request>(request).is_err());
    }
    let mut commands = Commands::default();
    let plan = |window| Plan {
        summary: "Review grant",
        details: access_details(
            &Operation::Grant {
                grant_window: window,
            },
            json!({}),
        ),
        account: None,
        effect: Effect::Grant(&row, window),
    };
    let offer = commands.offer(
        serde_json::from_value(base).unwrap(),
        plan(GrantWindow::TenMinutes),
    );
    let id = serde_json::from_value(offer["review_id"].clone()).unwrap();
    assert!(
        commands
            .take(id)
            .unwrap()
            .validate(plan(GrantWindow::TwentyFourHours))
            .is_err()
    );
    assert!(commands.take(id).is_err());
}

#[test]
fn input_review_requires_a_known_signed_in_optional_account() {
    use meerkat::HostMcpAuthPhase::*;
    for (phase, optional, offered) in [
        (Authorized, true, true),
        (Authorized, false, false),
        (AuthorizationRequired, true, false),
        (ReauthRequired, true, false),
    ] {
        let mut view = json!({});
        show_account(&mut view, &phase, optional);
        assert_eq!(view["account_phase"], json!(phase));
        assert_eq!(
            view.get("can_verify_inputs"),
            offered.then_some(&Value::Bool(true))
        );
    }
    for field in [
        "server",
        "public_arguments",
        "grant_window",
        "url",
        "raw_operation",
        "account",
        "account_phase",
        "can_verify_inputs",
    ] {
        let request = json!({"action":"review","operation":"verify_inputs","identity":"research:main","tool":"minutes", (field):"override"});
        assert!(serde_json::from_value::<Request>(request).is_err());
    }
}
