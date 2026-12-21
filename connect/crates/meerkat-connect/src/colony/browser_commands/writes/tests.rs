use super::*;
use crate::browser_commands::{Commands, Request};

fn declaration() -> ServiceWriteRequest {
    ServiceWriteRequest {
        member: Id::new("writer:main").unwrap(),
        operation: Id::new("issues.create").unwrap(),
        resource: Id::new("tracker").unwrap(),
        purpose: Id::new("record-bug").unwrap(),
    }
}

fn review() -> Review {
    Review {
        allow_public: true,
        writes: vec![declaration()],
        ..Default::default()
    }
}

fn request() -> Value {
    let mut request = json!(declaration());
    request["action"] = json!("add_write_route");
    request["url"] = json!("https://tracker.example.org/mcp");
    request["confirm"] = json!("inspect tracker.example.org");
    request["raw_operation"] = json!("create_issue");
    request
}

fn addition(input: Value) -> Box<Addition> {
    let Request::AddWriteRoute(add) = serde_json::from_value(input).unwrap() else {
        panic!("expected a write route")
    };
    add
}

fn destination() -> WriteDestination {
    let (d, source) = addition(request())
        .destination(&review(), "weekly", vec![])
        .unwrap();
    assert_eq!(source, json!({"url":d.url}));
    d
}

fn tool() -> Arc<ToolDef> {
    Arc::new(ToolDef::new(
        "create_issue",
        "Untrusted provider description",
        json!({
            "type":"object","required":["title"],"additionalProperties":false,
            "properties":{"title":{"type":"string"}}
        }),
    ))
}

fn evidence() -> write_proposals::Proposal {
    let scope = declaration();
    write_proposals::Proposal {
        request_id: Id::new("a".repeat(64)).unwrap(),
        member: scope.member,
        operation: scope.operation,
        resource: scope.resource,
        purpose: scope.purpose,
        run_id: uuid::Uuid::new_v4().to_string(),
        step: "report".into(),
        arguments_json: r#"{"title":"Exact user-facing title"}"#.into(),
    }
}

#[test]
fn browser_cannot_supply_payload_or_override_authority() {
    for field in [
        "account",
        "headers",
        "server",
        "arguments_json",
        "grant",
        "session",
        "definition_sha256",
    ] {
        let mut invalid = request();
        invalid[field] = json!("override");
        assert!(serde_json::from_value::<Request>(invalid).is_err());
    }
    for action in ["reject_write", "review_write"] {
        let mut choice = json!({"action":action, "proposal_id":"a".repeat(64)});
        assert!(serde_json::from_value::<Request>(choice.clone()).is_ok());
        choice["arguments_json"] = json!("{}");
        assert!(serde_json::from_value::<Request>(choice).is_err());
        for invalid in [Value::Null, json!("A".repeat(64)), json!("0".repeat(63))] {
            assert!(
                serde_json::from_value::<Request>(json!({"action":action,"proposal_id":invalid}))
                    .is_err()
            );
        }
    }
}

#[test]
fn inspection_requires_declared_scope_and_exact_domain_before_contact() {
    for (field, replacement) in [
        ("member", "other:main"),
        ("operation", "issues.close"),
        ("purpose", "new-purpose"),
        ("resource", "another"),
        ("confirm", "inspect other.example.org"),
        ("url", "https://tracker.example.org/mcp?token=secret"),
        ("url", "http://tracker.example.org/mcp"),
        ("url", "https://admin@tracker.example.org/mcp"),
        ("url", "https://tracker.example.org/mcp#fragment"),
        ("identity", "writer:main"),
    ] {
        let mut invalid = request();
        invalid[field] = json!(replacement);
        assert!(
            addition(invalid)
                .destination(&review(), "weekly", vec![])
                .is_err(),
            "{field}"
        );
    }
    let mut root = request();
    root["url"] = json!("https://tracker.example.org");
    let (endpoint, source) = addition(root)
        .destination(&review(), "weekly", vec![])
        .unwrap();
    assert_eq!(source["url"], "https://tracker.example.org");
    assert_eq!(endpoint.url, "https://tracker.example.org/");
    let d = destination();
    assert_eq!(d.server.as_str(), public_server(&declaration()));
    assert_eq!(d.tool, alias(&declaration()));
    assert!(d.account.is_none());
    assert_ne!(d.tool, d.raw_operation.as_str());
    assert!(select(d.clone(), &[]).is_err());
    assert!(select(d, &[tool(), tool()]).is_err());
}

#[test]
fn only_the_writers_own_gated_account_can_be_selected() {
    let mut input = request();
    input.as_object_mut().unwrap().remove("url");
    input["identity"] = json!("writer:main");
    input["tool"] = json!("read_issue");
    let source = |identity: &str| Source {
        identity: identity.into(),
        tool: "read_issue".into(),
        url: "https://tracker.example.org/private/mcp".into(),
        account: Some((Id::new("gated-server").unwrap(), "reviewed-account".into())),
    };
    let read = source("writer:main");
    let view = read.view().unwrap().to_string();
    assert!(!view.contains("reviewed-account") && !view.contains("/private/"));
    let (d, selected) = addition(input.clone())
        .destination(&review(), "weekly", vec![read])
        .unwrap();
    assert_eq!(d.account.as_deref(), Some("reviewed-account"));
    assert_eq!(d.server.as_str(), "gated-server");
    assert_eq!(
        selected,
        json!({"identity":"writer:main","tool":"read_issue"})
    );
    assert!(
        addition(input.clone())
            .destination(&review(), "weekly", vec![])
            .is_err()
    );
    input["identity"] = json!("other:main");
    assert!(
        addition(input)
            .destination(&review(), "weekly", vec![source("other:main")])
            .is_err()
    );
}

#[test]
fn review_consumes_exact_payload_destination_and_session_once() -> crate::Result<()> {
    let route = select(destination(), &[tool()])?;
    let row = evidence();
    let proposal = build(std::slice::from_ref(&route), &row).unwrap();
    let changed = |arguments_json: &str| write_proposals::Proposal {
        arguments_json: arguments_json.into(),
        ..row.clone()
    };
    for invalid in [
        changed(r#"{"title":"ok","title":"wrong"}"#),
        changed(r#"{"unexpected":"wrong"}"#),
        write_proposals::Proposal {
            member: Id::new("other:main")?,
            ..row.clone()
        },
    ] {
        assert!(build(std::slice::from_ref(&route), &invalid).is_none());
    }
    let item = |p: WriteProposal| Item {
        proposal: p,
        run_id: row.run_id.clone(),
        step: row.step.clone(),
        status: None,
    };
    let session = SessionId::new();
    let plan = || item(proposal.clone()).plan(Some(session.clone()), None);
    assert_eq!(plan().details["arguments_json"], row.arguments_json);
    assert_eq!(plan().details["destination"], json!(route.destination()));
    assert_eq!(
        plan().details["input_schema_json"],
        tool().input_schema.to_string()
    );
    assert!(
        !item(proposal.clone())
            .view()
            .to_string()
            .contains("Exact user-facing title")
    );
    let mut commands = Commands::default();
    let mut replacement = destination();
    replacement.url = "https://tracker.example.org/other".into();
    let alternate = select(replacement, &[tool()])?;
    let new_payload = build(&[route], &changed(r#"{"title":"New title"}"#)).unwrap();
    for next in [
        item(proposal.clone()).plan(Some(SessionId::new()), None),
        item(proposal.clone()).plan(None, None),
        item(new_payload).plan(Some(session.clone()), None),
        item(build(&[alternate], &row).unwrap()).plan(Some(session.clone()), None),
    ] {
        let offer = commands.offer(
            Request::ReviewWrite {
                proposal_id: proposal.digest().clone(),
            },
            plan(),
        );
        let id = serde_json::from_value(offer["review_id"].clone())?;
        assert!(matches!(commands.take(id)?.validate(next), Err(STALE)));
        assert!(commands.take(id).is_err());
    }
    Ok(())
}

#[test]
fn rejecting_the_review_survives_restart_and_never_calls_the_service() -> crate::Result<()> {
    let state = tempfile::tempdir()?;
    let ledger = WriteLedger::open(state.path())?;
    let route = select(destination(), &[tool()])?;
    ledger.register(route.clone())?;
    let proposal = build(&[route], &evidence()).unwrap();
    let mut commands = Commands::default();
    let plan = || {
        Item {
            proposal: proposal.clone(),
            run_id: "workflow".into(),
            step: "report".into(),
            status: None,
        }
        .plan(None, None)
    };
    let prompt = commands.offer(
        Request::RejectWrite {
            proposal_id: proposal.digest().clone(),
        },
        plan(),
    );
    let id = serde_json::from_value(prompt["review_id"].clone())?;
    let Effect::Write(effect) = commands.take(id)?.validate(plan())? else {
        panic!("expected a write decision")
    };
    let Decision::Reject(p) = *effect else {
        panic!("expected rejection")
    };
    let receipt = ledger.reject(&p, proposal.digest())?;
    assert_eq!(checked_status(&proposal, &receipt)?, WriteStatus::Rejected);
    assert!(commands.take(id).is_err());
    let restored = WriteLedger::open(state.path())?;
    assert_eq!(restored.status(p.request_id())?, Some(receipt.clone()));
    assert!(restored.reject(&p, proposal.digest()).is_err());
    let mut invalid = receipt;
    invalid.digest = ContentDigest::of_bytes(b"other");
    assert_eq!(checked_status(&proposal, &invalid), Err(STORAGE));
    Ok(())
}

fn history_fixture() -> (Review, Arc<WriteRoute>, MobRun) {
    use meerkat_mob::run::flow_run;

    let (mut review, _, mut record) = release_run::tests::fixture();
    let scope = ServiceWriteRequest {
        member: Id::new("producer:main").unwrap(),
        ..declaration()
    };
    let route = select(
        WriteDestination {
            project: Id::new(&review.flows.project).unwrap(),
            member: scope.member.clone(),
            tool: alias(&scope),
            server: Id::new(public_server(&scope)).unwrap(),
            ..destination()
        },
        &[tool()],
    )
    .unwrap();
    review.writes.push(scope);
    let when = "2026-12-19T00:14:00Z";
    let mut state = flow_run::State::default();
    for step in ["build", "review"] {
        state
            .step_status
            .insert(step.into(), Some(flow_run::StepRunStatus::Completed));
    }
    for row in record["step_ledger"].as_array_mut().unwrap() {
        row["timestamp"] = json!(when);
    }
    record["created_at"] = json!(when);
    record["completed_at"] = json!(when);
    record["flow_state"] = json!(state);
    record["failure_ledger"] = json!([]);
    record["activation_params"] = json!({});
    let mut run: MobRun = serde_json::from_value(record).unwrap();
    set_write(&mut run, "tracker", json!({"title":"New issue"}));
    (review, route, run)
}

fn set_write(run: &mut MobRun, resource: &str, arguments: Value) {
    let request = json!({"operation":"issues.create", "resource":resource,
        "purpose":"record-bug", "arguments":arguments});
    let output = json!({"mk--producer_cmain":format!("Propose write {request}")});
    run.root_step_outputs.insert("build".into(), output.clone());
    run.step_ledger[1].output = Some(output);
}

fn later(run: &MobRun, seconds: u64) -> MobRun {
    MobRun {
        run_id: meerkat_mob::RunId::new(),
        completed_at: Some(run.created_at + Duration::from_secs(seconds)),
        ..run.clone()
    }
}

#[test]
fn unconfigured_and_invalid_writes_do_not_hide_a_pending_write_beyond_128_runs() -> crate::Result<()>
{
    let state = tempfile::tempdir()?;
    let ledger = WriteLedger::open(state.path())?;
    let (mut review, route, run) = history_fixture();
    review.writes.push(ServiceWriteRequest {
        resource: Id::new("unconfigured")?,
        ..review.writes[0].clone()
    });
    let mut history = (1..=130)
        .map(|seconds| {
            let mut newer = later(&run, seconds);
            if seconds % 2 == 0 {
                set_write(&mut newer, "unconfigured", json!({"title":"No route"}));
            } else {
                set_write(&mut newer, "tracker", json!({"bad":"Invalid arguments"}));
            }
            newer
        })
        .collect::<Vec<_>>();
    history.push(run.clone());
    let (items, complete) = history_items(&review, &ledger, &[route], history)?;
    assert!(complete);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].run_id, run.run_id.to_string());
    assert_eq!(items[0].status, None);
    Ok(())
}

#[test]
fn oldest_pending_writes_keep_their_place_and_decisions_release_slots() -> crate::Result<()> {
    let state = tempfile::tempdir()?;
    let ledger = WriteLedger::open(state.path())?;
    let (review, route, run) = history_fixture();
    ledger.register(route.clone())?;
    let routes = &[route];
    let mut history = (1..=33).rev().map(|n| later(&run, n)).collect::<Vec<_>>();
    let (first, complete) = history_items(&review, &ledger, routes, history.clone())?;
    assert!(!complete);
    assert_eq!(first.len(), 32);
    assert_eq!(first[0].run_id, history[32].run_id.to_string());
    assert_eq!(first[31].run_id, history[1].run_id.to_string());
    for item in first {
        ledger.reject(&item.proposal, item.proposal.digest())?;
    }
    // A still older pending request and the previously omitted newest
    // request both take priority over 32 more recent decisions.
    history.push(run.clone());
    let (items, complete) = history_items(&review, &ledger, routes, history.clone())?;
    assert!(!complete);
    assert_eq!(items.len(), 32);
    assert_eq!(items[0].run_id, run.run_id.to_string());
    assert_eq!(items[1].run_id, history[0].run_id.to_string());
    assert!(items[..2].iter().all(|i| i.status.is_none()));
    for (item, settled) in items[2..].iter().zip(&history[1..]) {
        assert_eq!(item.run_id, settled.run_id.to_string());
        assert_eq!(item.status, Some(WriteStatus::Rejected));
    }
    Ok(())
}

#[test]
fn incomplete_or_duplicate_run_evidence_cannot_look_like_a_complete_history() -> crate::Result<()> {
    let state = tempfile::tempdir()?;
    let ledger = WriteLedger::open(state.path())?;
    let (review, route, run) = history_fixture();
    let routes = &[route];
    let mut broken = later(&run, 1);
    broken.root_step_outputs.insert("unknown".into(), json!({}));
    let (items, complete) = history_items(&review, &ledger, routes, vec![broken, run.clone()])?;
    assert!(!complete);
    assert_eq!(items.len(), 1);
    assert!(matches!(
        history_items(&review, &ledger, routes, vec![run.clone(), run]),
        Err(STALE)
    ));
    Ok(())
}
