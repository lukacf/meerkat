use super::*;
use meerkat_connect::portable::{
    local::{LocalDeployment, ReviewedFile, Start},
    selection::ContentDigest,
};
use reqwest::Client;

const FORGE: &str = "http://127.0.0.1:4123";
const TEAM: &[u8] = include_bytes!("../../../tests/fixtures/portable/team.json");
const SNAPSHOTS: &[u8] =
    include_bytes!("../../../examples/portable_team/launch-brief.snapshots.json");

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_admitted_tab_reaches_the_running_portable_team() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let design = ContentDigest::of_bytes(TEAM);
    let destination = ContentDigest::of_bytes(SNAPSHOTS);
    let deployment = LocalDeployment::new(
        "launch-brief",
        ReviewedFile::new(TEAM, &design)?,
        Some(ReviewedFile::new(SNAPSHOTS, &destination)?),
        [],
        |_, _| true,
    )?;
    let local = Box::pin(deployment.prepare(dir.path(), Start::Open, |_| {
        Err("unexpected account for snapshot".into())
    }))
    .await?;
    let runtime =
        Arc::new(Box::pin(local.prepared.builder.access_controller(access()?).build()).await?);
    let server = Server::start(&runtime).await?;
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .build()?;
    let base = format!("http://{}", server.gate.host);
    let experience = format!("{base}/console/experience");
    let rpc = format!("{base}/console/rpc");
    let stream = format!("{base}/console/timeline/stream");
    for url in [&experience, &stream, &format!("{base}/healthz")] {
        assert_eq!(
            client.get(url).send().await?.status(),
            StatusCode::UNAUTHORIZED
        );
    }
    assert!(server.admit("http://127.0.0.1:4123/").is_err());
    assert!(server.admit("https://example.com").is_err());
    assert!(server.admit(&base).is_err());
    let stale = server.admit(FORGE)?;
    server
        .gate
        .pending
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .expires = Instant::now();
    let expired = client
        .post(format!("{base}/admit"))
        .header("origin", FORGE)
        .form(&[("ticket", stale["ticket"].as_str().unwrap())])
        .send()
        .await?;
    assert_eq!(expired.status(), StatusCode::FORBIDDEN);
    let handoff = server.admit(FORGE)?;
    assert_eq!(handoff["action"], format!("{base}/admit"));
    let ticket = handoff["ticket"].as_str().unwrap();
    let exchange = |origin: &str| {
        client
            .post(format!("{base}/admit"))
            .header("origin", origin)
            .form(&[("ticket", ticket)])
    };
    assert_eq!(
        exchange("null").send().await?.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        exchange(&base).send().await?.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        exchange(FORGE)
            .header("host", "localhost")
            .send()
            .await?
            .status(),
        StatusCode::FORBIDDEN
    );
    let reply = exchange(FORGE).send().await?.error_for_status()?;
    assert!(!reply.headers().contains_key(header::SET_COOKIE));
    assert_eq!(reply.headers()[header::CACHE_CONTROL], "no-store");
    let page = reply.text().await?;
    assert!(!page.contains(ticket));
    let session = page
        .split_once(r#"sessionStorage.setItem("meerkat.colony",""#)
        .unwrap()
        .1
        .split_once('"')
        .unwrap()
        .0;
    assert_eq!(
        exchange(FORGE).send().await?.status(),
        StatusCode::FORBIDDEN
    );

    let index = client
        .get(format!("{base}/console"))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    assert!(
        index.find("/colony-session.js").unwrap()
            < index.find("/console/assets/console-app.js").unwrap()
    );
    assert!(!index.contains(session));
    assert_eq!(
        client
            .get(&experience)
            .header("x-colony-session", ticket)
            .send()
            .await?
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let get = |url: &str| client.get(url).header("x-colony-session", session);
    assert_eq!(
        get(&experience)
            .header("origin", FORGE)
            .send()
            .await?
            .status(),
        StatusCode::FORBIDDEN
    );
    let command = || {
        client
            .post(&rpc)
            .header("x-colony-session", session)
            .header(header::CONTENT_TYPE, "application/json")
            .body(r#"{"jsonrpc":"2.0","id":"probe","method":"meta/capabilities","params":{}}"#)
    };
    assert_eq!(command().send().await?.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        command().header("origin", FORGE).send().await?.status(),
        StatusCode::FORBIDDEN
    );
    command()
        .header("origin", &base)
        .send()
        .await?
        .error_for_status()?;

    // The Console snapshot is populated asynchronously from Meta's roster.
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let bytes = get(&experience)
                .send()
                .await?
                .error_for_status()?
                .bytes()
                .await?;
            let data: Value = serde_json::from_slice(&bytes)?;
            if data
                .pointer("/agent_sidebar/live_snapshot/agents")
                .and_then(Value::as_array)
                .is_some_and(|rows| rows.iter().any(|r| r["identity"] == "researcher:main"))
            {
                return Ok::<_, Box<dyn std::error::Error + Send + Sync>>(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await??;

    let reviewed = &local.prepared.optional_reads[0];
    let grant = json!({
        "jsonrpc": "2.0", "id": "review", "method": "meta/tool_grants/grant",
        "params": crate::operator::grant_request(reviewed)
    })
    .to_string();
    let denied = command()
        .header("origin", &base)
        .body(grant.clone())
        .send()
        .await?;
    let refusal: Value = serde_json::from_slice(&denied.bytes().await?)?;
    assert_eq!(refusal["error"]["code"], -32030, "{refusal}");
    // The trusted host still makes the identical reviewed call through Meta.
    let receipt = meerkat_mobkit::handle_unified_rpc_json(
        &runtime,
        &grant,
        Duration::from_secs(10),
        None,
        None,
    )
    .await;
    let receipt: Value = serde_json::from_str(&receipt)?;
    assert!(
        crate::operator::active_grant(reviewed, &receipt["result"]["grant"]),
        "{receipt}"
    );

    // The Console sees the receipt from this same runtime immediately.
    let list = command()
        .header("origin", &base)
        .body(
            json!({
                "jsonrpc": "2.0", "id": "observe", "method": "meta/tool_grants/list",
                "params": {"identity": reviewed.identity}
            })
            .to_string(),
        )
        .send()
        .await?
        .error_for_status()?;
    let list: Value = serde_json::from_slice(&list.bytes().await?)?;
    assert_eq!(
        list["result"]["grants"][0]["grant_id"], receipt["result"]["grant"]["grant_id"],
        "{list}"
    );

    let events = get(&stream).send().await?.error_for_status()?;
    assert!(
        events.headers()[header::CONTENT_TYPE]
            .to_str()?
            .starts_with("text/event-stream")
    );
    let fresh = server.admit(FORGE)?;
    assert_eq!(get(&experience).send().await?.status(), StatusCode::OK);
    if std::env::var_os("MEERKAT_TEST_COLONY_BROWSER").is_some() {
        // Opt in by pointing MEERKAT_TEST_COLONY_BROWSER at a Chromium executable.
        // The browser receives its own fresh ticket, over stdin only.
        use tokio::io::AsyncWriteExt;
        let mut browser = tokio::process::Command::new("node")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/colony/console/browser.mjs"
            ))
            .stdin(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let launch = json!({"origin": FORGE, "handoff": fresh});
        browser
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(&launch)?)
            .await?;
        assert!(
            tokio::time::timeout(Duration::from_secs(60), browser.wait())
                .await??
                .success()
        );
    } else {
        client
            .post(format!("{base}/admit"))
            .header("origin", FORGE)
            .form(&[("ticket", fresh["ticket"].as_str().unwrap())])
            .send()
            .await?
            .error_for_status()?;
    }
    assert_eq!(
        get(&experience).send().await?.status(),
        StatusCode::UNAUTHORIZED
    );
    tokio::time::timeout(Duration::from_secs(2), events.bytes()).await??;
    server.shutdown().await;
    assert!(get(&experience).send().await.is_err());
    assert!(Box::pin(runtime.shutdown()).await.cleanup_completed());
    Ok(())
}

#[test]
fn local_console_can_chat_but_cannot_override_operator_reviews() -> Result<()> {
    let caller = access()?.view_for_subject(None);
    assert!(caller.allows(access::ACTION_AGENT_VIEW));
    assert!(caller.allows(access::ACTION_AGENT_SEND));
    for action in [
        access::ACTION_AGENT_TOOL_GRANTS_MANAGE,
        access::ACTION_GATING_DECIDE,
        access::ACTION_SCHEDULE_MANAGE,
        access::ACTION_AGENT_RESPAWN,
        access::ACTION_AGENT_IDENTITY_MANAGE,
        access::ACTION_ACCESS_ADMIN,
        access::ACTION_RUNTIME_ADMIN,
        access::ACTION_MOBPACK_DEPLOY,
    ] {
        assert!(!caller.allows(action), "{action}");
    }
    Ok(())
}
