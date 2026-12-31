//! Signed Console requests over an actual graph and its paired register.
#![allow(clippy::expect_used)]

use super::*;
use crate::console_work_grants::with_test_grants;
use crate::http_console::{
    console_human_admission_tests::state,
    console_json_router_with_state,
    console_token_lapse_tests::{console_rpc, human_claims, token},
};
use crate::mob_composition_manifest::CompositionAuthority;
use crate::workgraph_wiring::WorkGraphStores;
use meerkat::{AgentFactory, Config, build_ephemeral_service};
use meerkat_mob::{MobDefinition, MobStorage};

// Routers in parallel tests register their supervisor in the same process.
fn ledger_mob() -> String {
    format!("ledger-tests-{}", uuid::Uuid::new_v4().simple())
}

const CREATE: &str = "meta/workgraph/decisions/create";
const UPDATE: &str = "meta/workgraph/decisions/update";
const DELETE: &str = "meta/workgraph/decisions/delete";

async fn console(
    mob: &str,
    authority: CompositionAuthority,
    enabled: bool,
) -> (tempfile::TempDir, axum::Router) {
    console_with_stores(mob, authority, enabled, WorkGraphStores::ephemeral()).await
}

async fn console_with_stores(
    mob: &str,
    authority: CompositionAuthority,
    enabled: bool,
    stores: WorkGraphStores,
) -> (tempfile::TempDir, axum::Router) {
    let dir = tempfile::tempdir().expect("sessions");
    let sessions = build_ephemeral_service(
        AgentFactory::new(dir.path()).comms(true),
        Config::default(),
        4,
    );
    let definition = MobDefinition::from_toml(&format!(
        "[mob]\nid = \"{mob}\"\n[profiles.worker]\nmodel = \"gpt-5.5\"\n[profiles.worker.tools]\ncomms = true\n"
    )).expect("definition");
    let graph = stores.service(mob);
    let spec =
        crate::MobBootstrapSpec::new(definition, MobStorage::in_memory(), Arc::new(sessions))
            .with_options(crate::MobBootstrapOptions {
                allow_ephemeral_sessions: true,
                notify_orchestrator_on_resume: true,
                default_llm_client: Some(Arc::new(meerkat_client::TestClient::default())),
            })
            .with_composition_authority(authority)
            .with_workgraph_service(Some(graph.clone()))
            .with_gateway_work_register(Some(stores.register()), enabled);
    let runtime = MobRuntime::bootstrap(spec).await.expect("runtime");
    let mut state = state();
    state.runtime = Some(runtime);
    state.workgraph = Some(graph);
    (dir, console_json_router_with_state(state))
}

fn signed_in() -> String {
    token(
        human_claims(),
        Some(chrono::Utc::now().timestamp() as u64 + 3600),
    )
}

async fn result(app: &axum::Router, method: &str, params: Value) -> Value {
    let response = console_rpc(app, &signed_in(), method, params).await;
    assert!(response["error"].is_null(), "{method}: {response}");
    response["result"].clone()
}

#[tokio::test]
async fn candidates_and_unbound_registers_refuse_the_whole_family() {
    for (authority, enabled, kind) in [
        (
            CompositionAuthority::NonAuthoritative,
            true,
            "candidate_launch",
        ),
        (
            CompositionAuthority::Authoritative,
            false,
            "register_unavailable",
        ),
    ] {
        let (_dir, app) = with_test_grants("[]", console(&ledger_mob(), authority, enabled)).await;
        for method in METHODS {
            let answer = console_rpc(&app, &signed_in(), method, json!({})).await;
            assert_eq!(answer["error"]["data"]["kind"], kind, "{method}: {answer}");
        }
    }
}

#[tokio::test]
async fn signed_in_person_searches_replaces_revokes_and_deletes_a_native_decision() {
    let mob = ledger_mob();
    let (_dir, app) = console(&mob, CompositionAuthority::Authoritative, true).await;
    for invalid in [
        json!({"realm_id":"other"}),
        json!({"namespace":"not-the-default"}),
        json!({"limit":101}),
        json!({"cursor":"!"}),
        json!({"state":"unknown"}),
        json!({"principal":"someone-else"}),
    ] {
        let answer = console_rpc(&app, &signed_in(), LIST, invalid).await;
        assert_eq!(answer["error"]["code"], -32602, "{answer}");
    }
    let item = result(&app, "meta/workgraph/create", json!({"title":"Release"})).await;
    let item = item.get("item").unwrap_or(&item);
    let work = &item["id"];
    let grants = json!([{
        "issuer":"https://trusted.meta.localhost","subject":"oidc-sub-7",
        "mob_id":mob, "work_id":work, "scope":["release"], "duration":"standing", "reference":"release-1",
        "review_at":"2100-01-01T00:00:00Z"
    }]);
    let claim = json!({"id":work,"expected_revision":item["revision"],"as_decider":true});
    with_test_grants("[]", async {
        let refusal = console_rpc(&app, &signed_in(), "meta/workgraph/claim", claim.clone()).await;
        assert_eq!(refusal["error"]["code"], -32030, "{refusal}");
    })
    .await;
    with_test_grants(&grants.to_string(), async {
        let before = result(&app, LIST, json!({})).await;
        let grant = &before["grants"][0];
        assert_eq!(grant["work"], *work, "{before}");
        assert_eq!(grant["claim"], "available");
        assert_eq!(grant["revision"], item["revision"]);
        assert_eq!(grant["duration"], "standing");
        assert_eq!(grant["review_at"], "2100-01-01T00:00:00Z");
        let expected = &grant["grant_revision"];
        assert!(expected.is_string());
        result(&app, "meta/workgraph/claim", claim).await;
        let held = result(&app, LIST, json!({})).await;
        assert_eq!(held["grants"][0]["claim"], "held_by_you");
        assert_eq!(held["grants"][0]["grant_revision"], *expected);
        let draft = json!({
            "expected_grant":expected,
            "work_id":work, "input_key":"draft1", "scope":["release"], "question":"Release to staging?",
            "verdict":"approved","statement":"Publish to staging", "reason":"Passed review"
        });
        let mut prior = grants.clone();
        prior[0]["duration"] = json!("once");
        let earlier = with_test_grants(&prior.to_string(), result(&app, LIST, json!({}))).await;
        assert_eq!(earlier["grants"][0]["duration"], "once");
        let mut stale_draft = draft.clone();
        stale_draft["expected_grant"] = earlier["grants"][0]["grant_revision"].clone();
        let refused = console_rpc(&app, &signed_in(), CREATE, stale_draft).await;
        assert_eq!(refused["error"]["data"]["kind"], "grant_changed", "{refused}");
        let made = result(&app, CREATE, draft.clone()).await;
        assert_eq!(made["outcome"], "committed", "{made}");
        let replay = result(&app, CREATE, draft).await;
        assert_eq!(replay["outcome"], "replayed", "{replay}");
        let page = result(&app, LIST, json!({"query":"STAGING"})).await;
        assert_eq!(page["can_create"], true, "{page}");
        let first = &page["decisions"][0];
        assert_eq!(first["work"], *work, "{page}");
        assert_eq!(first["can_revoke"], true, "{page}");
        assert_eq!(first["origin"], "person");
        assert_eq!(first["duration"], "standing");
        assert_eq!(first["can_spend"], false);
        assert_eq!(first["review_at"], grant["review_at"]);
        assert_eq!(page["grants"][0]["responsibility"], first["responsibility"]);
        assert_eq!(page["grants"][0]["responsibility_version"], first["version"]);
        let edit = json!({
            "expected_grant":expected,
            "responsibility_id":first["responsibility"], "ruling_id":first["id"],
            "expected_version":first["version"], "input_key":"edit1", "verdict":"rejected",
            "statement":"Wait for signoff"
        });
        let edited = result(&app, UPDATE, edit.clone()).await;
        assert_eq!(result(&app, UPDATE, edit).await["outcome"], "replayed");
        assert_eq!(edited["outcome"], "committed", "{edited}");
        let page = result(&app, LIST, json!({"limit":1})).await;
        assert_eq!(page["decisions"][0]["state"], "superseded", "{page}");
        assert!(page["next_cursor"].is_string());
        let next = result(&app, LIST, json!({"cursor":page["next_cursor"],"limit":1})).await;
        assert!(next["next_cursor"].is_null(), "{next}");
        let second = &next["decisions"][0];
        assert_eq!(second["supersedes"], first["id"], "{next}");
        let revoke = json!({
            "expected_grant":expected,
            "responsibility":second["responsibility"], "ruling":second["id"],
            "expected_version":second["version"],"reason":"Scope changed"
        });
        let mut other = human_claims();
        other["sub"] = json!("another-sub-with-the-same-email");
        let outsider = token(other, Some(chrono::Utc::now().timestamp() as u64 + 3600));
        let hidden = console_rpc(&app, &outsider, LIST, json!({"limit":1})).await;
        assert_eq!(hidden["result"]["decisions"], json!([]), "{hidden}");
        assert!(hidden["result"]["next_cursor"].is_null());
        assert!(hidden["result"].get("grants").is_none());
        with_test_grants("[]", async {
            let page = result(&app, LIST, json!({"state":"operative"})).await;
            assert_eq!(page["decisions"][0]["can_revoke"], false, "{page}");
            let refusal = console_rpc(&app, &signed_in(), REVOKE, revoke.clone()).await;
            assert_eq!(refusal["error"]["code"], -32030, "{refusal}");
        }).await;
        let mut stale = revoke.clone();
        stale["expected_version"] = first["version"].clone();
        let refusal = console_rpc(&app, &signed_in(), REVOKE, stale).await;
        assert_eq!(refusal["error"]["code"], -32064, "{refusal}");
        assert_eq!(result(&app, REVOKE, revoke.clone()).await, json!({"revoked":true}));
        assert_eq!(result(&app, REVOKE, revoke).await, json!({"revoked":true}));
        let page = result(&app, LIST, json!({"state":"revoked","query":"scope changed"})).await;
        let revoked = &page["decisions"][0];
        assert_eq!(revoked["revoked_by"], first["decider"], "{page}");
        assert_eq!(revoked["can_revoke"], false);
        let deletion = json!({
            "expected_grant":expected,
            "responsibility_id":revoked["responsibility"], "ruling_id":revoked["id"],
            "expected_version":revoked["version"], "input_key":"delete1","reason":"Archived"
        });
        let deleted = result(&app, DELETE, deletion.clone()).await;
        assert_eq!(deleted["outcome"], "committed", "{deleted}");
        assert_eq!(result(&app, DELETE, deletion).await["outcome"], "replayed");
        let page = result(&app, LIST, json!({"state":"deleted"})).await;
        assert_eq!(page["decisions"][0]["revocation_reason"], "Scope changed", "{page}");
        assert_eq!(page["decisions"][0]["deletion_reason"], "Archived");
    }).await;
}

#[tokio::test]
async fn a_configured_console_can_read_with_member_tools_disabled() {
    let mob = ledger_mob();
    let grants = json!([{
        "issuer":"https://trusted.meta.localhost","subject":"oidc-sub-7","mob_id":mob,
        "work_id":"work_1","scope":["release"],"duration":"standing","reference":"test"
    }]);
    with_test_grants(&grants.to_string(), async {
        let (_dir, app) = console(&mob, CompositionAuthority::Authoritative, false).await;
        let page = result(&app, LIST, json!({})).await;
        // A host declaration for absent work exposes neither its id nor
        // the grant through the preflight list.
        assert_eq!(page["can_create"], false);
        assert!(page.get("grants").is_none());
        assert_eq!(page["decisions"], json!([]));
    })
    .await;
}

#[test]
fn a_queued_commit_is_denied_if_the_live_access_policy_changed() {
    use crate::access::{AccessControlConfig, AccessController};
    use crate::http_console::{
        ConsoleAbsentNames, ConsoleSendGovernance,
        console_human_admission_tests::{BOB, authenticate},
    };
    let mut state = state();
    let policy = |admin: &str| AccessControlConfig {
        enabled: true,
        admins: vec![admin.to_string()],
        ..AccessControlConfig::default()
    };
    let access = AccessController::new(policy(BOB)).expect("access");
    state.access = Some(access.clone());
    let auth = authenticate(&state, human_claims()).expect("login");
    let person = ConsoleApprovalDecider::of(
        &ConsoleSendGovernance::for_request(&state, &auth),
        auth.principal.as_deref(),
        Some(&auth.audience),
        &ConsoleAbsentNames::default(),
    )
    .expect("verified person");
    let fence = decision_fence(Arc::new(person), None);
    let mut count = 0;
    assert_eq!(fence(&mut || count += 1), WorkOrderHoldAnswer::Held);
    access
        .replace_config(policy("another@example.test"))
        .expect("new policy");
    assert_eq!(fence(&mut || count += 1), WorkOrderHoldAnswer::NotCurrent);
    assert_eq!(count, 1);
}

#[tokio::test]
async fn signed_in_decider_records_one_use_with_current_terms_and_can_retry() {
    const SPEND: &str = "meta/workgraph/decisions/spend";
    let mob = ledger_mob();
    let (_dir, app) = console(&mob, CompositionAuthority::Authoritative, true).await;
    let created = result(&app, "meta/workgraph/create", json!({"title":"Transfer"})).await;
    let item = &created["item"];
    let grants = json!([{
        "issuer":"https://trusted.meta.localhost","subject":"oidc-sub-7",
        "mob_id":mob,"work_id":item["id"],"scope":["transfer"],"duration":"once","reference":"transfer-1"
    }]);
    with_test_grants(&grants.to_string(), async {
        result(
            &app,
            "meta/workgraph/claim",
            json!({
                "id":item["id"],"expected_revision":item["revision"],"as_decider":true,
            }),
        )
        .await;
        let list = result(&app, LIST, json!({})).await;
        let grant = &list["grants"][0]["grant_revision"];
        result(
            &app,
            CREATE,
            json!({
                "work_id":item["id"], "input_key":"one-time-draft", "expected_grant":grant,
                "scope":["transfer"], "question":"Transfer once?", "verdict":"approved",
                "statement":"Approve a single transfer"
            }),
        )
        .await;
        let list = result(&app, LIST, json!({})).await;
        let row = &list["decisions"][0];
        assert_eq!(row["can_spend"], true, "{list}");
        let mut input = json!({
            "responsibility_id":row["responsibility"], "ruling_id":row["id"],
            "expected_version":row["version"], "input_key":"record-use",
            "expected_grant":grant, "action_id":"transfer-123"
        });
        for (field, value) in [
            ("expected_grant", json!("prior-terms")),
            ("action_id", json!(" ")),
            ("action_id", json!("x".repeat(257))),
        ] {
            let mut bad = input.clone();
            bad[field] = value;
            let error = console_rpc(&app, &signed_in(), SPEND, bad).await;
            assert!(error["error"].is_object(), "{error}");
        }
        with_test_grants("[]", async {
            let error = console_rpc(&app, &signed_in(), SPEND, input.clone()).await;
            assert_eq!(error["error"]["code"], -32030, "{error}");
        })
        .await;
        let committed = result(&app, SPEND, input.clone()).await;
        assert_eq!(committed["outcome"], "committed", "{committed}");
        assert_eq!(committed["receipt"]["step"], "spend");
        assert_eq!(
            result(&app, SPEND, input.clone()).await["outcome"],
            "replayed"
        );
        let list = result(&app, LIST, json!({"state":"spent"})).await;
        let spent = &list["decisions"][0];
        assert_eq!(spent["spent_action_id"], "transfer-123", "{list}");
        assert_eq!(spent["spent_by"], row["decider"]);
        assert_eq!(spent["can_spend"], false);
        input["expected_version"] = spent["version"].clone();
        input["input_key"] = json!("record-again");
        input["action_id"] = json!("transfer-124");
        let second = console_rpc(&app, &signed_in(), SPEND, input).await;
        assert_eq!(
            second["error"]["data"]["kind"], "ruling_not_operative",
            "{second}"
        );
    })
    .await;
}

#[tokio::test]
async fn operative_page_skips_withdrawn_history_without_hiding_grants_or_leaking_a_cursor() {
    let mob = ledger_mob();
    let db = tempfile::tempdir().expect("graph directory");
    let stores = WorkGraphStores::open(db.path()).expect("graph");
    let (_dir, app) =
        console_with_stores(&mob, CompositionAuthority::Authoritative, true, stores).await;
    let mut grants = Vec::new();
    let mut live = Vec::new();
    for i in 0..3 {
        let created = result(
            &app,
            "meta/workgraph/create",
            json!({"title":format!("Release {i}")}),
        )
        .await;
        let item = &created["item"];
        let grant = json!({
            "issuer":"https://trusted.meta.localhost","subject":"oidc-sub-7",
            "mob_id":mob, "work_id":item["id"], "scope":["release"], "duration":"standing", "reference":format!("release-{i}")
        });
        with_test_grants(&json!([grant]).to_string(), async {
            result(&app, "meta/workgraph/claim", json!({
                "id":item["id"], "expected_revision":item["revision"], "as_decider":true
            })).await;
            let made = result(&app, CREATE, json!({
                "work_id":item["id"], "input_key":format!("draft-{i}"), "scope":["release"], "question":"Release now?",
                "verdict":"approved","statement": format!("Release {i}")
            })).await;
            let receipt = &made["receipt"];
            if i == 0 {
                result(&app, REVOKE, json!({
                    "responsibility":receipt["responsibility_id"], "ruling":receipt["ruling_id"],
                    "expected_version":receipt["responsibility_version"], "reason":"Replaced"
                })).await;
            } else {
                live.push(receipt["ruling_id"].clone());
            }
        }).await;
        grants.push(grant);
    }
    with_test_grants("[]", async {
        let page = result(&app, LIST, json!({"state":"operative"})).await;
        assert_eq!(
            page["decisions"].as_array().expect("rows").len(),
            live.len()
        );
        assert!(page["next_cursor"].is_null());
        assert_eq!(page["can_create"], false);
        assert!(page.get("grants").is_none());
    })
    .await;
    with_test_grants(&json!(grants).to_string(), async {
        let first = result(&app, LIST, json!({"state":"operative","limit":1})).await;
        let cursor = &first["next_cursor"];
        assert!(cursor.is_string());
        let second = result(
            &app,
            LIST,
            json!({"state":"operative","limit":1,"cursor":cursor}),
        )
        .await;
        let a = &first["decisions"][0];
        let b = &second["decisions"][0];
        assert_ne!(a["id"], b["id"]);
        assert!(live.contains(&a["id"]) && live.contains(&b["id"]));
        assert!(second["next_cursor"].is_null());
        for page in [&first, &second] {
            let offered = page["grants"].as_array().expect("grants");
            assert_eq!(offered.len(), grants.len());
            assert!(
                offered
                    .iter()
                    .all(|g| g["responsibility_version"].is_number())
            );
        }
        let mut other = human_claims();
        other["sub"] = json!("another-person");
        let outsider = token(other, Some(chrono::Utc::now().timestamp() as u64 + 3600));
        let hidden = console_rpc(
            &app,
            &outsider,
            LIST,
            json!({"state":"operative","cursor":cursor}),
        )
        .await;
        assert_eq!(hidden["result"]["decisions"], json!([]), "{hidden}");
        assert!(hidden["result"]["next_cursor"].is_null());
        assert!(hidden["result"].get("grants").is_none());
    })
    .await;
}
