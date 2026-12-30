//! A signed-in author's whole instruction through the Console and the
//! durable identity and session stores. Only the fixture starts turns.

#![allow(clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use axum::{Extension, Router};
use meerkat_core::{ContentInput, InstructionContentDigest, Provider, types::HandlingMode};
use meerkat_mob::MobDefinition;
use serde_json::{Value, json};

use super::console_human_admission_tests::{BOB, state};
use super::console_token_lapse_tests::{console_rpc_as, human_claims, now_seconds, token};
use crate::UnifiedRuntime;
use crate::access::{AccessControlConfig, AccessController};
use crate::identity_creation::{IdentityCreationPolicy, IdentityFamilyOptions};
use crate::identity_first::runtime::instruction_origin::InstructionMessageRef;
use crate::identity_first::{AgentIdentity, MutableRosterProvider, TurnOutcome, TurnTracking};
use crate::instruction_archive::Archive;

const NAME: &str = "keeper";
const WORDS: &str = "  Preserve café receipts.\n\nSend the draft for review.  ";
const SAVE: &str = "meta/identity/instruction_original/save";
const READ: &str = "meta/identity/instruction_original/read";
const WITHDRAW: &str = "meta/identity/instruction_original/withdraw";

async fn launch(dir: &std::path::Path) -> UnifiedRuntime {
    let id = uuid::Uuid::new_v4().simple();
    let definition = MobDefinition::from_toml(&format!(
        "[mob]\nid = 'instruction-original-{id}'\n[profiles.worker]\nmodel = 'gpt-5.5'\n\
         runtime_mode = 'turn_driven'\nexternal_addressable = true\n[profiles.worker.tools]\ncomms = true\n"
    )).expect("worker definition");
    let access = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec![BOB.to_owned()],
        ..Default::default()
    })
    .expect("Console access");
    let runtime = Box::pin(
        UnifiedRuntime::builder()
            .definition(definition)
            .persistent_state(dir)
            .continuity_from_state_dir(dir)
            .await
            .expect("identity store")
            .roster_provider(Arc::new(MutableRosterProvider::new(Vec::new())))
            .identity_runtime_instance_id("instruction-original")
            .access_controller(access)
            .default_llm_client(Arc::new(meerkat_client::TestClient::for_provider(
                Provider::OpenAI,
            )))
            .build(),
    )
    .await
    .expect("persistent launch");
    attach_policy(&runtime, json!({"kind": "allow"}));
    runtime
}

fn attach_policy(runtime: &UnifiedRuntime, outcome: Value) {
    let policy = IdentityCreationPolicy::parse(&json!({
        "enabled": true,
        "approval": {"rules": [{
            "change": ["create", "descriptive", "capability"],
            "requester": {"kind": "human"},
            "target": {"profile": ["worker"]},
            "outcome": outcome
        }]}
    }))
    .expect("policy parses")
    .expect("policy enabled");
    assert!(runtime.attach_identity_policy(Arc::new(policy), IdentityFamilyOptions::new()));
}

async fn console(runtime: &UnifiedRuntime, directory: &std::path::Path) -> Router {
    let archive = Archive::open(directory.to_owned(), 3600)
        .await
        .expect("private archive");
    runtime
        .build_console_json_router(state().decisions)
        .layer(Extension(archive))
}

async fn record(app: &Router, bearer: &str) -> Value {
    let response = console_rpc_as(
        app,
        Some(bearer),
        "meta/identity/get",
        json!({"name": NAME}),
    )
    .await;
    assert_eq!(response["result"]["name"], NAME, "{response}");
    response["result"].clone()
}

async fn turn(runtime: &UnifiedRuntime, text: &str) {
    let identities = runtime.identity_runtime().expect("identity runtime");
    let member = AgentIdentity::parse(NAME).expect("valid name");
    let sent = identities
        .runtime()
        .send_with_turn_ticket(
            &member,
            None,
            &ContentInput::Text(text.to_owned()),
            HandlingMode::Queue,
            None,
        )
        .await
        .expect("turn admitted");
    let TurnTracking::Tracked(ticket) = sent.turn else {
        panic!("the worker has a turn-driven session");
    };
    let outcome = identities
        .runtime()
        .wait_for_turn(&member, ticket, Duration::from_secs(30))
        .await;
    assert!(
        matches!(outcome, TurnOutcome::Completed { .. }),
        "{outcome:?}"
    );
}

async fn unavailable(app: &Router, bearer: &str, method: &str, params: &Value) {
    let response = console_rpc_as(app, Some(bearer), method, params.clone()).await;
    assert_eq!(
        response["error"]["data"]["kind"], "instruction_original_unavailable",
        "{response}"
    );
    assert!(response.get("result").is_none());
    assert!(!response.to_string().contains("café"));
}

/// The mob's temporary hold is retryable. The failed save must leave
/// neither an operation nor an archive reservation consuming this request.
async fn refuse_during_hold(app: &Router, author: &str, edit: &Value, before: &Value) {
    const HOLD: &str = "meta/identity/changes_hold";
    let held = console_rpc_as(app, Some(author), HOLD, json!({"held": true})).await;
    assert_eq!(held["result"], json!({"held": true}), "{held}");

    let refused = console_rpc_as(app, Some(author), SAVE, edit.clone()).await;
    assert_eq!(
        refused["error"]["data"]["kind"], "changes_held",
        "{refused}"
    );
    assert_eq!(refused["error"]["data"]["retryable"], true, "{refused}");
    assert!(refused.get("result").is_none());
    let operation = console_rpc_as(
        app,
        Some(author),
        "meta/identity/operation",
        json!({"request_id": edit["request_id"]}),
    )
    .await;
    assert_eq!(operation["result"]["outcome"], "unknown", "{operation}");
    let after = record(app, author).await;
    for field in [
        "spec_digest",
        "spec_revision",
        "instructions",
        "instruction_status",
    ] {
        assert_eq!(
            after.get(field),
            before.get(field),
            "{field} changed during hold"
        );
    }

    let released = console_rpc_as(app, Some(author), HOLD, json!({"held": false})).await;
    assert_eq!(released["result"], json!({"held": false}), "{released}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_author_can_reopen_a_saved_and_applied_original_until_withdrawal() {
    let dir = tempfile::tempdir().expect("temporary host");
    let private = dir.path().join("private");
    let runtime = Box::pin(launch(&dir.path().join("gateway"))).await;
    let app = console(&runtime, &private).await;
    let expiry = Some(now_seconds() + 3600);
    let author = token(human_claims(), expiry);
    let created = console_rpc_as(
        &app,
        Some(&author),
        "meta/identity/create",
        json!({
            "request_id": "create-keeper", "agents": [{"name": NAME, "profile": "worker"}]
        }),
    )
    .await;
    assert_eq!(created["result"]["outcome"], "done", "{created}");
    turn(&runtime, "First turn").await;
    let before = record(&app, &author).await;
    let edit = json!({
        "name": NAME, "request_id": "save-original", "words": WORDS,
        "expected_spec_digest": before["spec_digest"], "include_forks": true
    });
    refuse_during_hold(&app, &author, &edit, &before).await;
    // Retry the exact request, including its request_id and expected digest.
    let saved = console_rpc_as(&app, Some(&author), SAVE, edit.clone()).await;
    assert_eq!(saved["result"]["change"]["outcome"], "done", "{saved}");
    assert_eq!(saved["result"]["original"]["retained"], true, "{saved}");
    let id = saved["result"]["original"]["message_id"]
        .as_str()
        .expect("new original");
    let lookup = json!({"name": NAME, "message_id": id});
    // The native write returns before delivery to the member necessarily
    // finishes. Wait on that session's own recorded revision before running it.
    let pending = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let current = record(&app, &author).await;
            if current["instruction_status"]["recorded_revision"] == 1 {
                break current;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the saved revision reached the existing session");
    assert_eq!(
        pending["instruction_status"]["state"], "pending",
        "{pending}"
    );
    unavailable(&app, &author, READ, &lookup).await;
    let replay = console_rpc_as(&app, Some(&author), SAVE, edit).await;
    assert_eq!(
        replay["error"]["data"]["kind"], "operation_reused",
        "{replay}"
    );
    turn(&runtime, "Apply saved instructions").await;
    let effective = record(&app, &author).await;
    assert_eq!(
        effective["instruction_status"]["state"], "effective",
        "{effective}"
    );
    assert_eq!(effective["instruction_status"]["revision"], 1);
    assert_eq!(effective["spec_revision"], pending["spec_revision"]);
    assert_eq!(
        effective["instruction_status"]["session_id"],
        pending["instruction_status"]["session_id"]
    );

    // A second subject under the same allowed email can see the agent
    // but cannot reopen or withdraw the first subject’s original.
    let mut claims = human_claims();
    claims["sub"] = json!("other-subject");
    let other = token(claims, expiry);
    assert_eq!(
        record(&app, &other).await["spec_revision"],
        effective["spec_revision"]
    );
    unavailable(&app, &other, READ, &lookup).await;
    unavailable(&app, &other, WITHDRAW, &lookup).await;
    // Both callers can observe the pending link. Whichever completes
    // it first, each must independently verify the same saved revision.
    let (read, concurrent) = tokio::join!(
        console_rpc_as(&app, Some(&author), READ, lookup.clone()),
        console_rpc_as(&app, Some(&author), READ, lookup.clone()),
    );
    assert_eq!(concurrent["result"], read["result"], "{concurrent}");
    assert_eq!(read["result"]["words"], WORDS, "{read}");
    let source: InstructionMessageRef =
        serde_json::from_value(read["result"]["source"].clone()).expect("whole source");
    let speaker =
        crate::runtime::console_human_principal("https://trusted.meta.localhost", "oidc-sub-7")
            .expect("qualified author");
    assert_eq!(source.speaker, speaker);
    assert_eq!(source.message_id, id);
    assert_eq!(source.message_revision, "1");
    assert_eq!(source.body_bytes, WORDS.len() as u64);
    assert_eq!(
        source.content_sha256,
        InstructionContentDigest::for_body(WORDS)
    );

    // Use a fresh router and archive reader for the completed link.
    drop(app);
    let app = console(&runtime, &private).await;
    let mut new_login = human_claims();
    new_login["sid"] = json!("next-login");
    let author = token(new_login, expiry);
    let reopened = console_rpc_as(&app, Some(&author), READ, lookup.clone()).await;
    assert_eq!(reopened["result"], read["result"]);

    // The same authenticated author must still be allowed to see the
    // record by the current policy, even after a successful read.
    let access = runtime.access_controller().expect("live policy");
    let (allowed, _) = access.snapshot();
    access
        .replace_config(AccessControlConfig {
            enabled: true,
            admins: vec!["someone-else@example.test".into()],
            ..Default::default()
        })
        .expect("author loses access");
    let denied = console_rpc_as(&app, Some(&author), READ, lookup.clone()).await;
    assert!(denied["error"].is_object(), "{denied}");
    assert!(!denied.to_string().contains("café"));
    access
        .replace_config((*allowed).clone())
        .expect("author regains access");
    let withdrawn = console_rpc_as(&app, Some(&author), WITHDRAW, lookup.clone()).await;
    assert_eq!(withdrawn["result"]["withdrawn"], true, "{withdrawn}");
    unavailable(&app, &author, READ, &lookup).await;
    let current = record(&app, &author).await;
    assert_eq!(current["instructions"], json!([WORDS]));
    assert_eq!(current["spec_revision"], effective["spec_revision"]);

    let ordinary = console_rpc_as(
        &app,
        Some(&author),
        "meta/identity/update",
        json!({
            "name": NAME, "request_id": "ordinary", "expected_spec_digest": current["spec_digest"],
            "set": {"instructions": ["Next brief"]}
        }),
    )
    .await;
    assert_eq!(ordinary["result"]["outcome"], "done", "{ordinary}");
    assert!(ordinary["result"].get("original").is_none());
    assert!(!ordinary.to_string().contains(id));
    capture_cannot_be_held(&runtime, &app, &author).await;
    drop(app);
    let _ = runtime.shutdown().await;
}

async fn capture_cannot_be_held(runtime: &UnifiedRuntime, app: &Router, author: &str) {
    // A selection is for this request only. A change needing approval
    // cannot leave either a held change or a new spec behind.
    attach_policy(
        runtime,
        json!({"kind": "require_approval", "approver": {"id":"owner"}}),
    );
    let latest = record(app, author).await;
    let held = console_rpc_as(
        app,
        Some(author),
        SAVE,
        json!({
            "name": NAME, "request_id": "needs-approval", "words": WORDS,
            "expected_spec_digest": latest["spec_digest"], "include_forks": true
        }),
    )
    .await;
    assert_eq!(held["error"]["data"]["kind"], "unsupported", "{held}");
    let operation = console_rpc_as(
        app,
        Some(author),
        "meta/identity/operation",
        json!({"request_id": "needs-approval"}),
    )
    .await;
    assert_eq!(operation["result"]["outcome"], "unknown", "{operation}");
    assert_eq!(
        record(app, author).await["spec_digest"],
        latest["spec_digest"]
    );
}
