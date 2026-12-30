use super::*;
use meerkat_core::types::ContentBlock;
use pages::Pages;

fn send(pages: &mut Pages<'_>, page: Value) -> Result<()> {
    pages.accept(&[ContentBlock::Text {
        text: page.to_string(),
    }])
}

#[test]
fn channel_and_thread_chains_use_only_host_selected_arguments_and_produce_ordered_rows() {
    let parent = json!({"ts":"1700000000.000002","text":"parent","reply_count":2});
    let broadcast =
        json!({"ts":"1700000000.000003","thread_ts":parent["ts"],"text":"shared reply"});
    let reply = json!({"ts":"1700000000.000004","thread_ts":parent["ts"],"text":"ordinary reply"});
    let mut pages = Pages::new("C1", "T1", 2);
    assert_eq!(
        pages.next(),
        Some((OPERATION, json!({"channel_id":"C1","limit":2})))
    );
    send(
        &mut pages,
        json!({"messages":[broadcast,parent],"response_metadata":{"next_cursor":"opaque+=="}}),
    )
    .unwrap();
    assert_eq!(
        pages.next(),
        Some((
            OPERATION,
            json!({"channel_id":"C1","limit":2,"cursor":"opaque+=="})
        ))
    );
    send(&mut pages,json!({"messages":[{"ts":"1700000000.000001","text":"older","reply_count":0}],"has_more":false})).unwrap();
    let args = json!({"channel_id":"C1","limit":2,"message_ts":parent["ts"]});
    assert_eq!(pages.next(), Some((THREAD, args)));
    send(
        &mut pages,
        json!({"messages":[parent,broadcast],"has_more":true,"next_cursor":"thread-only"}),
    )
    .unwrap();
    assert_eq!(
        pages.next(),
        Some((
            THREAD,
            json!({"channel_id":"C1","limit":2,"message_ts":parent["ts"],"cursor":"thread-only"})
        ))
    );
    send(&mut pages, json!({"messages":[reply],"next_cursor":""})).unwrap();
    assert!(pages.next().is_none());
    assert_eq!(
        json!(pages.finish().unwrap()),
        json!([
            {"id":"1700000000.000001","text":"older"},
            {"id":parent["ts"],"text":"parent"},
            {"id":broadcast["ts"],"thread_ts":parent["ts"],"text":"shared reply"},
            {"id":reply["ts"],"thread_ts":parent["ts"],"text":"ordinary reply"}
        ])
    );
}

#[test]
fn ambiguous_or_incomplete_history_cannot_produce_an_export() {
    let row = json!({"ts":"1700000000.000001","text":"first"});
    for bad in [
        json!({"messages":[]}),
        json!({"messages":[],"has_more":true}),
        json!({"messages":[],"next_cursor":null}),
        json!({"messages":[],"next_cursor":"a","has_more":false}),
        json!({"messages":[],"next_cursor":"a","response_metadata":{"next_cursor":"b"}}),
        json!({"messages":[],"has_more":false,"ok":false}),
        json!({"messages":[],"has_more":false,"is_limited":true}),
        json!({"messages":[row,row],"has_more":false}),
        json!({"messages":[row],"has_more":false,"channel_id":"C2"}),
        json!({"messages":[row],"has_more":false,"team_id":"T2"}),
        json!({"messages":[{"ts":1700000000.001,"text":"numeric"}],"has_more":false}),
    ] {
        assert!(send(&mut Pages::new("C1", "T1", 10), bad).is_err());
    }
    let mut pages = Pages::new("C1", "T1", 10);
    let more = json!({"messages":[],"next_cursor":"again"});
    send(&mut pages, more.clone()).unwrap();
    assert!(send(&mut pages, more).is_err());
    let mut pages = Pages::new("C1", "T1", 10);
    send(&mut pages, json!({"messages":[row],"has_more":false})).unwrap();
    assert_eq!(pages.next().unwrap().0, THREAD);
    assert!(pages.finish().is_err());
    let mut pages = Pages::new("C1", "T1", 10);
    let duplicate = ContentBlock::Text {
        text: r#"{"messages":[],"has_more":true,"has_more":false}"#.into(),
    };
    assert!(pages.accept(&[duplicate]).is_err());
}

#[test]
fn history_review_cannot_supply_selectors_or_an_extra_operation() {
    let selection = json!({"action":"review","operation":"slack_history","identity":"editor:main","tool":"channel"});
    assert!(serde_json::from_value::<Request>(selection.clone()).is_ok());
    for field in [
        "channel_id",
        "cursor",
        "message_ts",
        "limit",
        "grant_id",
        "operations",
        "account",
    ] {
        let mut bad = selection.clone();
        bad[field] = json!("override");
        assert!(serde_json::from_value::<Request>(bad).is_err());
    }
}

#[test]
fn ambiguous_thread_linkage_and_advertised_gaps_are_rejected() {
    let root = json!({"ts":"1700000000.000001","text":"parent","reply_count":1});
    let reply = json!({"ts":"1700000000.000002","text":"reply","thread_ts":root["ts"]});
    for bad in [
        json!([root]),
        json!([reply]),
        json!([root,{"ts":"1700000000.000002","text":"reply","thread_ts":"1700000000.000000"}]),
        json!([root,{"ts":"1700000000.000002","text":"reply"}]),
        json!([{"ts":root["ts"],"text":"changed"},reply]),
        json!([{"ts":root["ts"],"text":"parent","reply_count":2},reply]),
        json!([{"ts":root["ts"],"text":"parent","latest_reply":"1700000000.000003"},reply]),
        json!([{"ts":root["ts"],"text":"parent","replies":[{"ts":"1700000000.000003"}]},reply]),
    ] {
        let mut pages = Pages::new("C1", "T1", 10);
        send(&mut pages, json!({"messages":[root],"has_more":false})).unwrap();
        assert!(send(&mut pages, json!({"messages":bad,"has_more":false})).is_err());
    }
}

#[test]
fn enforce_serialized_export_bytes_and_message_budget() {
    let mut pages = Pages::new("C1", "T1", 100);
    let row = json!({"ts":"1700000000.000001","text":"\n".repeat(MAX_BYTES/2),"reply_count":0});
    assert_eq!(
        send(&mut pages, json!({"messages":[row],"has_more":false})),
        Err("byte_limit")
    );
    let mut pages = Pages::new("C1", "T1", 100);
    for i in 0..10 {
        let rows = (0..100)
            .map(|n| {
                json!({
                    "ts":format!("1700000000.{:06}", i*100+n),"text":"ok","reply_count":0
                })
            })
            .collect::<Vec<_>>();
        send(
            &mut pages,
            json!({"messages":rows,"next_cursor":i.to_string()}),
        )
        .unwrap();
    }
    let row = json!({"ts":"1700000000.999999","text":"excess","reply_count":0});
    assert_eq!(
        send(&mut pages, json!({"messages":[row],"has_more":false})),
        Err("message_limit")
    );
}

#[test]
fn require_the_exact_listed_operation_and_its_declared_inputs() {
    let schema = json!({"type":"object","properties":{
        "channel_id":{"type":"string"},"cursor":{"type":"string"},"limit":{"type":"integer","maximum":100},
        "message_ts":{"type":"string"}
    },"required":["channel_id","message_ts"]});
    let args = json!({"channel_id":"C1","message_ts":"1700000000.123456","limit":10});
    let tool = Arc::new(ToolDef::new(THREAD, "thread", schema.clone()));
    assert!(supports(std::slice::from_ref(&tool), THREAD, &args));
    assert!(!supports(std::slice::from_ref(&tool), OPERATION, &args));
    assert!(!supports(&[tool.clone(), tool], THREAD, &args));
    for field in ["cursor", "message_ts", "channel_id", "limit"] {
        let mut bad = schema.clone();
        bad["properties"].as_object_mut().unwrap().remove(field);
        assert!(!supports(
            &[Arc::new(ToolDef::new(THREAD, "thread", bad))],
            THREAD,
            &args
        ));
    }
}

#[tokio::test]
async fn history_requires_the_exact_registered_principal_grant_and_channel() -> crate::Result<()> {
    use meerkat_connect::portable::live::LiveReads;
    use toolkit_store::SqliteStore;
    const PROJECT: &str = "launch-brief";
    const MEMBER: &str = "researcher:main";
    let team = crate::PortableTeam::parse(
        PROJECT,
        include_bytes!("../../../../tests/fixtures/portable/team.json"),
    )?;
    let sources = crate::catalog(
        &team,
        Some(include_bytes!(
            "../../../../examples/portable_team/launch-brief.history.json"
        )),
    )?;
    let root = tempfile::tempdir()?;
    let store = SqliteStore::open(root.path().join("selection.sqlite"))?;
    let live = LiveReads::open_with_accounts(store, Uuid::new_v4(), &team, &sources).await?;
    let accounts = Accounts::open(PROJECT, None, &Default::default())?
        .1
        .for_destination(&sources, Some(&live));
    let args = json!({"channel_id":"CNEWS","limit":10});
    let binding=live.preview_account(MEMBER,"channels.read","updates","research",json!({
        "url":ENDPOINT,"account":"T1:U1","raw_operation":OPERATION,"public_arguments":args,
        "slack":{"app_id":"ATEST","client_id":"123.456","callback_port":3118,"browser_prompt":true}
    }))?;
    let baseline = Review {
        live_reads: Some(live.clone()),
        ..Default::default()
    };
    live.commit(binding).await?;
    let mut current = Arc::new(baseline.clone());
    refresh_reads(&baseline, &mut current)?;
    let row = &current.available[0];
    let server = row.mcp_server.as_ref().unwrap();
    let mut status = accounts.status(server).await?;
    let grant = json!({"grant_id":Uuid::new_v4(),"expires_at_ms":8_000_000_000_000_u64});
    let mut view = json!({"gated":true,"complete":true,"active":[grant]});
    project(&accounts, row, &status, &mut view);
    assert!(view.get("can_read_slack_history").is_none());
    assert!(review(row, status.clone(), view.clone()).is_err());
    status.phase = HostMcpAuthPhase::Authorized;
    status.account_id = Some("T2:U1".to_owned());
    assert!(authorized(&accounts, row, &status).is_none());
    status.account_id = Some("T1:U1".to_owned());
    let mut other = row.clone();
    other.public_arguments = serde_json::from_value(json!({"channel_id":"COTHER","limit":10}))?;
    assert!(authorized(&accounts, &other, &status).is_none());
    for (key, wrong) in [
        ("complete", json!(false)),
        ("gated", json!(false)),
        ("active", json!([])),
        ("active", json!([grant, grant])),
        ("active", json!([{"expires_at_ms":1}])),
    ] {
        let mut changed = view.clone();
        changed[key] = wrong;
        project(&accounts, row, &status, &mut changed);
        assert!(changed.get("can_read_slack_history").is_none());
    }
    project(&accounts, row, &status, &mut view);
    let plan = review(row, status, view.clone())?;
    assert_eq!(
        plan.details,
        json!({"operation":"slack_history","read":view,"history":{
            "channel_id":"CNEWS","limit":10,"operations":OPERATIONS,"max_requests":100,"max_messages":1000,"max_bytes":524288
        }})
    );
    assert!(!plan.details.to_string().contains("T1:U1"));
    let Effect::SlackHistory(collection) = plan.effect else {
        panic!("expected a separate operator collection");
    };
    let id = Uuid::new_v4();
    assert_eq!(
        collection.receipt(id, 2, Err(CHANGED)),
        json!({"slack_history":{
            "review_id":id,"identity":MEMBER,"tool":row.name,"channel_id":"CNEWS","requests":2,
            "complete":false,"messages":[],"reason":"authority_changed"
        }})
    );
    assert_eq!(
        accounts.phase(server).await?,
        HostMcpAuthPhase::AuthorizationRequired
    );
    Ok(())
}
