#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! The `ask_user` tool on a real member turn: a scripted model calls the
//! tool, the call returns `asked` at once, the set is listed on the Console
//! and on stdio, a signed-in person answers it through
//! `meta/gating/decide`, and the member's next turn receives the typed
//! result as an `ask_user_result` input. Without a Console the call
//! answers `no_human_surface` and writes nothing. A runtime that holds no
//! set creates no file of the decision store, and the driver of the kind's
//! executor makes no pass before the first set.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::approval::decision::{
    ApproverId, DecisionHoldRequest, DecisionKind, DecisionOperationId, DecisionPhase,
    DecisionPrincipalKey, DecisionRenderer, DecisionRendering, DecisionRequestBody,
    DecisionSubjectKey, Sha256Digest,
};
use meerkat_core::types::StopReason;
use meerkat_core::{PrincipalKind, PrincipalRef, TrustDomainId};
use meerkat_meta::identity_creation::{IdentityCreationPolicy, IdentityFamilyOptions};
use meerkat_meta::identity_first::contracts::RosterProvider;
use meerkat_meta::identity_first::{
    AgentAddressability, AgentIdentity, DurableAgentSpec, RosterContext, RosterError,
};
use meerkat_meta::{
    AuthPolicy, BigQueryNaming, ConsolePolicy, RuntimeDecisionInputs, RuntimeOpsPolicy,
    TrustedOidcRuntimeConfig, UnifiedRuntime, UnifiedRuntimeBuilder, build_runtime_decision_state,
};
use meerkat_mob::{MobDefinition, ProfileName};
use serde_json::{Value, json};
use tower::ServiceExt;

const ISSUER: &str = "https://trusted.meta.localhost";
const PERSON: &str = "person@example.test";
/// Another person who may sign in to the rows' Console.
const OTHER_PERSON: &str = "other@example.test";
const IDENTITY: &str = "agent-a";
/// The name of the side chat [`PERSON`] forks of the agent.
const SIDE_CHAT: &str = "agent-a-side";
/// What the row sends the member to make it ask.
const ASK_NOW: &str = "ASK-NOW-KILO-3: ask which day to release.";
const CALL_ID: &str = "call-ask-1";

static NEXT_MOB: AtomicU64 = AtomicU64::new(0);

fn definition() -> MobDefinition {
    MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "ask-user-member-turn-{}-{}"

[profiles.worker]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
"#,
        std::process::id(),
        NEXT_MOB.fetch_add(1, Ordering::Relaxed)
    ))
    .expect("definition")
}

fn spec() -> DurableAgentSpec {
    DurableAgentSpec {
        identity: AgentIdentity::parse(IDENTITY).unwrap(),
        profile: ProfileName::from("worker"),
        addressability: AgentAddressability::Addressable,
        display_name: None,
        labels: BTreeMap::new(),
        context: None,
        additional_instructions: Vec::new(),
        initial_message: None,
        runtime_mode_override: None,
        backend: None,
        binding: None,
        placement: None,
    }
}

struct OneIdentityRoster;

#[async_trait]
impl RosterProvider for OneIdentityRoster {
    async fn roster(&self, _context: &RosterContext) -> Result<Vec<DurableAgentSpec>, RosterError> {
        Ok(vec![spec()])
    }
}

fn decision_state() -> meerkat_meta::RuntimeDecisionState {
    decision_state_of(ConsolePolicy {
        require_app_auth: true,
        ..ConsolePolicy::default()
    })
}

/// The decision state of a Console under the policy `console`.
fn decision_state_of(console: ConsolePolicy) -> meerkat_meta::RuntimeDecisionState {
    build_runtime_decision_state(RuntimeDecisionInputs {
        bigquery: BigQueryNaming {
            dataset: "ask_dataset".to_string(),
            table: "ask_table".to_string(),
        },
        trusted_meta_toml: r#"
[[modules]]
id = "router"
command = "router-bin"
args = []
restart_policy = "always"
"#
        .to_string(),
        auth: AuthPolicy {
            default_provider: meerkat_meta::AuthProvider::GoogleOAuth,
            email_allowlist: [PERSON.to_string(), OTHER_PERSON.to_string()]
                .into_iter()
                .collect(),
        },
        trusted_oidc: TrustedOidcRuntimeConfig {
            discovery_json: json!({
                "issuer": ISSUER,
                "jwks_uri": format!("{ISSUER}/.well-known/jwks.json"),
            })
            .to_string(),
            jwks_json: r#"{"keys":[{"kid":"kid-current","kty":"oct","alg":"HS256","k":"cGhhc2U3LXRydXN0ZWQtY3VycmVudC1zZWNyZXQ"}]}"#
                .to_string(),
            audience: "meerkat-console".to_string(),
            require_verified_email: false,
            shared_account_tokens: false,
        },
        console,
        ops: RuntimeOpsPolicy::default(),
        release_metadata_json: include_str!("../assets/release-targets.json").to_string(),
    })
    .expect("decision state builds")
}

/// A model that calls `ask_user` when its last message is the row's
/// prompt, and answers `ok` to anything else. It keeps every request's
/// messages and the tools the first request offered.
#[derive(Clone)]
struct AskingModel {
    requests: Arc<Mutex<Vec<String>>>,
    tools: Arc<Mutex<Vec<String>>>,
    /// The id the model's provider gives its tool call.
    call_id: Arc<str>,
    allow_free_text: bool,
}

impl AskingModel {
    fn new() -> Self {
        Self::issuing(CALL_ID)
    }

    /// The model whose provider issues `call_id` for its tool call.
    fn issuing(call_id: &str) -> Self {
        Self {
            requests: Arc::default(),
            tools: Arc::default(),
            call_id: Arc::from(call_id),
            allow_free_text: false,
        }
    }

    /// Explicitly opt this synthetic question producer into written replies.
    fn with_written_replies(mut self) -> Self {
        self.allow_free_text = true;
        self
    }

    /// The first request whose messages hold every one of `needles`, once
    /// there is one.
    async fn request_with(&self, needles: &[&str]) -> String {
        let deadline = tokio::time::Instant::now() + Duration::from_mins(1);
        loop {
            let found = self
                .requests
                .lock()
                .unwrap()
                .iter()
                .find(|request| needles.iter().all(|needle| request.contains(needle)))
                .cloned();
            if let Some(found) = found {
                return found;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "no model request holds {needles:?}: {:?}",
                self.requests.lock().unwrap()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

impl LlmClient for AskingModel {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
        let asks = request.messages.last().is_some_and(|last| {
            serde_json::to_string(last).is_ok_and(|text| text.contains(ASK_NOW))
        });
        {
            let mut tools = self.tools.lock().unwrap();
            if tools.is_empty() {
                *tools = request
                    .tools
                    .iter()
                    .map(|tool| tool.name.to_string())
                    .collect();
            }
        }
        self.requests
            .lock()
            .unwrap()
            .push(serde_json::to_string(&request.messages).expect("request messages serialize"));
        if asks {
            let call_id = self.call_id.to_string();
            let allow_free_text = self.allow_free_text;
            return Box::pin(async_stream::stream! {
                let mut args = json!({
                    "title": "Release plan",
                    "questions": [{
                        "id": "day",
                        "prompt": "Which day?",
                        "choices": [
                            {"id": "mon", "label": "Monday"},
                            {"id": "fri", "label": "Friday"},
                        ],
                        "recommended": "mon",
                    }],
                });
                if allow_free_text {
                    args["questions"][0]["allow_free_text"] = json!(true);
                }
                yield Ok(LlmEvent::ToolCallComplete {
                    id: call_id,
                    name: "ask_user".to_string(),
                    args,
                    meta: None,
                });
                yield Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(StopReason::ToolUse),
                });
            });
        }
        Box::pin(async_stream::stream! {
            yield Ok(LlmEvent::TextDelta {
                delta: "ok".to_string(),
                meta: None,
            });
            yield Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(StopReason::EndTurn),
            });
        })
    }

    fn provider(&self) -> meerkat::Provider {
        meerkat::Provider::OpenAI
    }

    fn health_check<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn Future<Output = Result<(), LlmError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(()) })
    }
}

/// The gateway's runtime on `state`, with one long-term agent whose model
/// is `model`.
async fn runtime(state: &Path, model: &AskingModel) -> UnifiedRuntime {
    runtime_of(definition(), state, model).await
}

/// The gateway's runtime of the mob `definition` on `state`, with one
/// long-term agent whose model is `model`. A runtime restarted on `state`
/// is built with the definition it was first built with.
async fn runtime_of(
    definition: MobDefinition,
    state: &Path,
    model: &AskingModel,
) -> UnifiedRuntime {
    Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(definition)
            .persistent_state(state)
            .continuity_from_state_dir(state)
            .await
            .expect("open the state-dir identity substrate")
            .roster_provider(Arc::new(OneIdentityRoster))
            .identity_runtime_instance_id("ask-user-member-turn")
            .default_llm_client(Arc::new(model.clone()))
            .build(),
    )
    .await
    .expect("runtime builds")
}

/// One Console JSON-RPC call, signed in as [`PERSON`].
async fn console_rpc(app: &axum::Router, method: &str, params: Value) -> Value {
    console_rpc_as(app, PERSON, method, params).await
}

/// One Console JSON-RPC call, signed in as `person`.
async fn console_rpc_as(app: &axum::Router, person: &str, method: &str, params: Value) -> Value {
    let mut jwt_header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
    jwt_header.kid = Some("kid-current".to_string());
    let token = jsonwebtoken::encode(
        &jwt_header,
        &json!({
            "iss": ISSUER,
            "aud": "meerkat-console",
            "sub": person,
            "email": person,
            "provider": "google_oauth",
            "exp": chrono::Utc::now().timestamp() + 300,
        }),
        &jsonwebtoken::EncodingKey::from_secret(b"phase7-trusted-current-secret"),
    )
    .expect("signed fixture token");
    let request = Request::builder()
        .method("POST")
        .uri("/console/rpc")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(
            json!({"jsonrpc": "2.0", "id": "ask", "method": method, "params": params}).to_string(),
        ))
        .expect("rpc request");
    let response = tokio::time::timeout(Duration::from_mins(1), app.clone().oneshot(request))
        .await
        .expect("bounded rpc")
        .expect("rpc response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .expect("rpc body");
    serde_json::from_slice(&body).expect("rpc json")
}

/// One stdio JSON-RPC call.
async fn stdio_rpc(runtime: &UnifiedRuntime, method: &str, params: Value) -> Value {
    let request =
        json!({"jsonrpc": "2.0", "id": "ask", "method": method, "params": params}).to_string();
    let answer = meerkat_meta::rpc::handle_unified_rpc_json(
        runtime,
        &request,
        Duration::from_secs(30),
        None,
        None,
    )
    .await;
    serde_json::from_str(&answer).expect("rpc json")
}

/// Send the member the prompt that makes it ask.
async fn send_ask(runtime: &UnifiedRuntime) {
    runtime
        .identity_runtime()
        .expect("identity runtime installed")
        .send_keyed(
            &AgentIdentity::parse(IDENTITY).unwrap(),
            None,
            &meerkat_core::ContentInput::Text(ASK_NOW.to_string()),
            "ask-now",
        )
        .await
        .expect("the keyed send commits");
}

/// The decision store's files under `state`: the store itself and the lock
/// files of its executors.
fn decision_store_files(state: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(state)
        .expect("read the state directory")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.starts_with("approval_decisions"))
        .collect();
    names.sort();
    names
}

/// Long enough for a pass of the driver of the members' question sets to
/// show, if one were made.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(500)).await;
}

/// The error of `answer` with the pending id it names replaced.
fn refusal_shape(answer: &Value, pending_id: &str) -> Value {
    json!({
        "result": answer["result"],
        "code": answer["error"]["code"],
        "message": answer["error"]["message"]
            .as_str()
            .map(|message| message.replace(pending_id, "<id>")),
        "data": answer["error"]["data"],
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_asks_a_person_and_reads_the_answer_on_its_next_turn() {
    let state = tempfile::tempdir().unwrap();
    let model = AskingModel::new();
    let runtime = runtime(state.path(), &model).await;
    let app = runtime.build_console_json_router(decision_state());

    // Lazy: nothing is opened for a runtime that holds no set yet.
    settle().await;
    let passes_before = runtime.ask_user_driver_passes();
    let files_before = decision_store_files(state.path());
    let listed_before = console_rpc(&app, "meta/gating/questions", json!({})).await;
    let files_after_read = decision_store_files(state.path());

    // The member's turn calls the tool: the call answers `asked` at once.
    send_ask(&runtime).await;
    let asked = model
        .request_with(&[CALL_ID, r#"\"outcome\":\"asked\""#])
        .await;
    let listed = console_rpc(&app, "meta/gating/questions", json!({})).await;
    let stdio_listed = stdio_rpc(&runtime, "meta/gating/questions", json!({})).await;
    let stdio_capabilities = stdio_rpc(&runtime, "meta/capabilities", json!({})).await;
    let set = listed["result"]["question_sets"][0].clone();
    let pending_id = set["pending_id"].as_str().expect("pending id").to_string();

    // On stdio, an open decision of another kind is an unknown pending id.
    let other = runtime
        .decision_owner()
        .hold(
            DecisionHoldRequest::new(
                DecisionKind::new("made_up.kind").expect("kind"),
                DecisionSubjectKey::new("subject").expect("subject"),
                DecisionOperationId::new("operation:made-up").expect("operation"),
                Sha256Digest::of(br#"{"build":7}"#),
                DecisionRequestBody::from_value(&json!({"build": 7})).expect("body"),
                DecisionPrincipalKey::of(
                    &PrincipalRef::in_domain(
                        PrincipalKind::SharedAgent,
                        "builder",
                        TrustDomainId::new("example.org").expect("domain"),
                    )
                    .expect("principal"),
                )
                .expect("key"),
                ApproverId::new("team:owners").expect("approver id"),
                u64::MAX / 2,
                DecisionRendering::new("Release build 7.").expect("rendering"),
                DecisionRenderer::new("render.v1").expect("renderer"),
            ),
            false,
        )
        .expect("hold");
    let other_id = other.decision_id.to_string();
    let unknown_id = format!("decision:{}", "0".repeat(64));
    let stdio_decide = |pending_id: &str, digest: String| {
        json!({
            "pending_id": pending_id,
            "approver_id": "person:host",
            "decision": "approve",
            "presented_digest": digest,
            "answers": [{"question_id": "day", "answer": {"kind": "choice", "choice_id": "mon"}}],
        })
    };
    let stdio_other = stdio_rpc(
        &runtime,
        "meta/gating/decide",
        stdio_decide(&other_id, other.descriptor.subject_digest.to_string()),
    )
    .await;
    let stdio_unknown = stdio_rpc(
        &runtime,
        "meta/gating/decide",
        stdio_decide(&unknown_id, other.descriptor.subject_digest.to_string()),
    )
    .await;
    let other_after = runtime
        .decision_owner()
        .get(&other.decision_id)
        .expect("the other decision");

    // An omitted opt-in stays strict even if the person submits prose: the
    // reply is at fault in that one answer, and the refusal names it.
    let written_refused = console_rpc(
        &app,
        "meta/gating/decide",
        json!({
            "pending_id": pending_id,
            "decision": "approve",
            "presented_digest": set["subject_digest"],
            "answers": [{"question_id": "day", "answer": {
                "kind": "free_text", "text": "Approve Friday instead."
            }}],
        }),
    )
    .await;
    // The embedding host's reply names a choice the question does not have:
    // the same refusal, on its own connection.
    let host_refused = stdio_rpc(
        &runtime,
        "meta/gating/decide",
        json!({
            "pending_id": pending_id,
            "approver_id": "person:host",
            "decision": "approve",
            "presented_digest": set["subject_digest"],
            "answers": [{"question_id": "day", "answer": {"kind": "choice", "choice_id": "sun"}}],
        }),
    )
    .await;
    // Neither attempt ended the request: the same set is listed as it was.
    let listed_after_refusals = console_rpc(&app, "meta/gating/questions", json!({})).await;

    // The person corrects the answer on the same request, on the Console;
    // the member's next turn reads it.
    let decided = console_rpc(
        &app,
        "meta/gating/decide",
        json!({
            "pending_id": pending_id,
            "decision": "approve",
            "presented_digest": set["subject_digest"],
            "answers": [{"question_id": "day", "answer": {"kind": "choice", "choice_id": "fri"}}],
        }),
    )
    .await;
    let told = model
        .request_with(&[
            "ask_user_result\\n",
            r#"\"outcome\":\"answered\""#,
            r#"\"choice_id\":\"fri\""#,
        ])
        .await;
    let listed_after = console_rpc(&app, "meta/gating/questions", json!({})).await;
    let passes_after = runtime.ask_user_driver_passes();
    let tools = model.tools.lock().unwrap().clone();
    runtime.shutdown().await;

    assert_eq!(passes_before, None, "no pass before the first set");
    assert_eq!(
        files_before,
        Vec::<String>::new(),
        "no file of the decision store before the first set"
    );
    assert_eq!(
        listed_before["result"],
        json!({ "question_sets": [] }),
        "{listed_before}"
    );
    assert_eq!(
        files_after_read,
        Vec::<String>::new(),
        "a read creates no file of the decision store"
    );
    assert!(
        tools.iter().any(|tool| tool == "ask_user"),
        "the member's model is offered the tool: {tools:?}"
    );
    // A plain member's first turn: the tools its profile gives it (comms),
    // the handover tool every member that can be compacted has, and Meta's
    // two stock tools (`ask_user` and `alert_user`), nothing else. Mounting
    // them composes no catalog control tools and moves nothing behind the
    // tool catalog.
    let mut offered = tools.clone();
    offered.sort();
    assert_eq!(
        offered,
        vec![
            "acknowledge_arrival",
            "alert_user",
            "ask_user",
            meerkat_core::COMPACTION_HANDOVER_TOOL_NAME,
            "peers",
            "reply_to_peer",
            "send_message",
            "send_request",
            "send_response",
            "send_status",
        ],
        "the member's tool list is its list without the stock tools, plus the two"
    );
    assert!(asked.contains("answer_by"), "{asked}");
    assert_eq!(set["origin"], json!({ "identity": IDENTITY }), "{listed}");
    assert_eq!(set["title"], json!("Release plan"), "{listed}");
    assert_eq!(set["questions"][0]["recommended"], json!("mon"), "{listed}");
    assert_eq!(
        stdio_listed["result"]["question_sets"][0]["pending_id"],
        json!(pending_id),
        "{stdio_listed}"
    );
    assert!(
        stdio_capabilities["result"]["methods"]
            .as_array()
            .is_some_and(|methods| methods.contains(&json!("meta/gating/questions"))),
        "{stdio_capabilities}"
    );
    assert_eq!(
        refusal_shape(&stdio_other, &other_id),
        refusal_shape(&stdio_unknown, &unknown_id),
        "{stdio_other}"
    );
    assert!(stdio_unknown["error"]["code"].is_i64(), "{stdio_unknown}");
    assert_eq!(other_after.state.phase, DecisionPhase::Open);
    assert!(other_after.outcome.is_none());
    assert!(other_after.presentations.is_empty());
    // A reply at fault in one answer is refused with that answer named, on
    // the Console and on stdio, and the set stays open as it was.
    assert!(written_refused["error"].is_object(), "{written_refused}");
    let named = |reason: &str| {
        json!({
            "kind": "decision_field_invalid",
            "field": { "name": "answer", "question_id": "day" },
            "reason": reason,
        })
    };
    assert_eq!(
        (
            &written_refused["error"]["code"],
            &written_refused["error"]["data"]
        ),
        (&json!(-32602), &named("free_text_not_allowed")),
        "the Console names the answer at fault: {written_refused}"
    );
    assert_eq!(
        (
            &host_refused["error"]["code"],
            &host_refused["error"]["data"]
        ),
        (&json!(-32602), &named("unknown_choice")),
        "stdio names the answer at fault: {host_refused}"
    );
    assert_eq!(
        listed_after_refusals["result"]["question_sets"],
        json!([set]),
        "a refused reply leaves the set open as it was: {listed_after_refusals}"
    );
    // The corrected reply is taken on the same request, and the member
    // reads its answer once.
    assert_eq!(
        decided["result"]["pending_id"],
        json!(pending_id),
        "{decided}"
    );
    assert_eq!(decided["result"]["kind"], json!("question_set"));
    assert_eq!(decided["result"]["outcome"], json!("answered"));
    assert!(told.contains(&pending_id), "{told}");
    // The turn that reads the answer holds one result for the set.
    let messages: Vec<meerkat_core::Message> = serde_json::from_str(&told).unwrap();
    let told_of_the_set = messages
        .iter()
        .filter(|message| {
            matches!(
                message,
                meerkat_core::Message::User(input)
                    if input.text_content().contains("ask_user_result\n")
                        && input.text_content().contains(&pending_id)
            )
        })
        .count();
    assert_eq!(
        told_of_the_set, 1,
        "the member is told of the set once: {told}"
    );
    assert!(
        !told.contains("Approve Friday instead.") && !told.contains(r#"\"choice_id\":\"sun\""#),
        "nothing of a refused reply reaches the member: {told}"
    );
    assert_eq!(
        listed_after["result"],
        json!({ "question_sets": [] }),
        "an answered set is no longer listed"
    );
    assert!(
        passes_after.is_some_and(|passes| passes >= 1),
        "{passes_after:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_reads_its_opted_in_written_reply_as_the_actual_text() {
    use meerkat_core::ask_user::{
        AskUserAnswer, AskUserOutcome, AskUserQuestionAnswer, AskUserResult,
    };

    let state = tempfile::tempdir().unwrap();
    let model = AskingModel::new().with_written_replies();
    let runtime = runtime(state.path(), &model).await;
    let app = runtime.build_console_json_router(decision_state());
    send_ask(&runtime).await;
    model
        .request_with(&[CALL_ID, r#"\"outcome\":\"asked\""#])
        .await;
    let listed = console_rpc(&app, "meta/gating/questions", json!({})).await;
    let set = &listed["result"]["question_sets"][0];
    assert_eq!(set["origin"], json!({"identity": IDENTITY}));
    assert_eq!(set["questions"][0]["allow_free_text"], json!(true));
    let pending_id = set["pending_id"].as_str().expect("pending id");
    let text = "  Wednesday, after review.\nKeep the café open.  ";
    let decided = console_rpc(
        &app,
        "meta/gating/decide",
        json!({
            "pending_id": pending_id,
            "decision": "approve",
            "presented_digest": set["subject_digest"],
            "answers": [{"question_id": "day", "answer": {"kind": "free_text", "text": text}}],
        }),
    )
    .await;
    assert_eq!(decided["result"]["outcome"], json!("answered"), "{decided}");
    // This model belongs to the original asking member, not a replacement
    // session or a second member. Inspect the input on its next model turn.
    let told = model
        .request_with(&["ask_user_result\\n", r#"\"outcome\":\"answered\""#])
        .await;
    let messages: Vec<meerkat_core::Message> = serde_json::from_str(&told).unwrap();
    let delivered = messages.iter().find_map(|message| {
        let meerkat_core::Message::User(message) = message else {
            return None;
        };
        let text = message.text_content();
        let (_, body) = text.split_once("ask_user_result\n")?;
        serde_json::Deserializer::from_str(body)
            .into_iter::<AskUserResult>()
            .next()?
            .ok()
    });
    let listed_after = console_rpc(&app, "meta/gating/questions", json!({})).await;
    runtime.shutdown().await;

    assert_eq!(
        delivered,
        Some(AskUserResult::ended(
            AskUserOutcome::Answered,
            pending_id,
            vec![AskUserQuestionAnswer {
                question_id: "day".to_string(),
                answer: AskUserAnswer::FreeText {
                    text: text.trim().to_string(),
                },
            }],
        )),
        "the original member receives the written text, not a choice label: {told}"
    );
    assert_eq!(listed_after["result"], json!({"question_sets": []}));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_a_console_the_call_answers_that_no_person_can_be_asked() {
    let state = tempfile::tempdir().unwrap();
    let model = AskingModel::new();
    let runtime = runtime(state.path(), &model).await;

    send_ask(&runtime).await;
    let answered = model
        .request_with(&[CALL_ID, r#"\"outcome\":\"no_human_surface\""#])
        .await;
    let stdio_listed = stdio_rpc(&runtime, "meta/gating/questions", json!({})).await;
    let files = decision_store_files(state.path());
    settle().await;
    let passes = runtime.ask_user_driver_passes();
    runtime.shutdown().await;

    assert!(!answered.contains(r#"\"request_id\""#), "{answered}");
    assert_eq!(
        stdio_listed["result"],
        json!({ "question_sets": [] }),
        "{stdio_listed}"
    );
    assert_eq!(
        files,
        Vec::<String>::new(),
        "nothing is held: no file of the decision store"
    );
    assert_eq!(passes, None, "no pass is made for the call");
}

/// A Console on which nobody can decide is no human surface: one that can
/// identify no person (it requires no sign-in and has no access
/// controller), and one that takes no changes. The call answers
/// `no_human_surface` there and holds nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_console_nobody_can_decide_on_is_no_human_surface() {
    let mut held = Vec::new();
    for (case, console) in [
        (
            "a Console that can identify no person",
            ConsolePolicy {
                require_app_auth: false,
                ..ConsolePolicy::default()
            },
        ),
        (
            "a Console that takes no changes",
            ConsolePolicy {
                require_app_auth: true,
                read_only: true,
                ..ConsolePolicy::default()
            },
        ),
    ] {
        let state = tempfile::tempdir().unwrap();
        let model = AskingModel::new();
        let runtime = runtime(state.path(), &model).await;
        let _app = runtime.build_console_json_router(decision_state_of(console));
        send_ask(&runtime).await;
        // The call's result, whatever it is.
        let answered = model.request_with(&[CALL_ID, r#"\"outcome\":"#]).await;
        let stdio_listed = stdio_rpc(&runtime, "meta/gating/questions", json!({})).await;
        let files = decision_store_files(state.path());
        runtime.shutdown().await;
        if !answered.contains(r#"\"outcome\":\"no_human_surface\""#)
            || stdio_listed["result"] != json!({ "question_sets": [] })
            || !files.is_empty()
        {
            held.push(format!(
                "{case}: listed {}, files {files:?}",
                stdio_listed["result"]
            ));
        }
    }
    assert!(
        held.is_empty(),
        "a Console nobody can decide on holds no set: {held:#?}"
    );
}

/// The host answers a member's set through the stdio dispatcher: the decide
/// of a question set's id is the question set's, and the member's next turn
/// reads the answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_host_answers_a_members_set_through_the_stdio_dispatcher() {
    let state = tempfile::tempdir().unwrap();
    let model = AskingModel::new();
    let runtime = runtime(state.path(), &model).await;
    let _app = runtime.build_console_json_router(decision_state());

    send_ask(&runtime).await;
    model
        .request_with(&[CALL_ID, r#"\"outcome\":\"asked\""#])
        .await;
    let listed = stdio_rpc(&runtime, "meta/gating/questions", json!({})).await;
    let set = listed["result"]["question_sets"][0].clone();
    let pending_id = set["pending_id"].as_str().expect("pending id").to_string();
    let decided = stdio_rpc(
        &runtime,
        "meta/gating/decide",
        json!({
            "pending_id": pending_id,
            "approver_id": "person:host",
            "decision": "approve",
            "presented_digest": set["subject_digest"],
            "answers": [{"question_id": "day", "answer": {"kind": "choice", "choice_id": "mon"}}],
        }),
    )
    .await;
    // Judged before the member is waited for: an answer that is not the
    // question set's is named here, not as a member that is never told.
    if decided["result"]["kind"] != json!("question_set") {
        runtime.shutdown().await;
        panic!("the stdio decide of a question set's id is the question set's: {decided}");
    }
    let told = model
        .request_with(&[
            "ask_user_result\\n",
            r#"\"outcome\":\"answered\""#,
            r#"\"choice_id\":\"mon\""#,
        ])
        .await;
    let listed_after = stdio_rpc(&runtime, "meta/gating/questions", json!({})).await;
    runtime.shutdown().await;

    assert_eq!(decided["result"]["pending_id"], json!(pending_id));
    assert_eq!(decided["result"]["outcome"], json!("answered"));
    assert!(told.contains(&pending_id), "{told}");
    assert_eq!(
        listed_after["result"],
        json!({ "question_sets": [] }),
        "{listed_after}"
    );
}

/// A member whose provider issues a 2,000-byte tool-call id asks as any
/// member does: the call answers `asked`, the set is listed on the Console
/// with its asker and its questions, a person answers it, and the member's
/// next turn reads the answer under the request id the call was given.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_whose_provider_issues_a_long_tool_call_id_asks_and_reads_the_answer() {
    let state = tempfile::tempdir().unwrap();
    let call_id = format!("call-{}", "x".repeat(1_995));
    assert_eq!(call_id.len(), 2_000);
    let model = AskingModel::issuing(&call_id);
    let runtime = runtime(state.path(), &model).await;
    let app = runtime.build_console_json_router(decision_state());

    send_ask(&runtime).await;
    // The request that carries the call's result, whatever it is: judged
    // here, so a refused call is named and not waited for.
    let result = model.request_with(&[&call_id]).await;
    if !result.contains(r#"\"outcome\":\"asked\""#) {
        runtime.shutdown().await;
        let shown = result.replace(&call_id, "<the 2,000-byte call id>");
        let results = shown
            .rfind("tool_results")
            .map_or(shown.as_str(), |at| &shown[at..]);
        panic!("a call with a long tool-call id answers asked: {results}");
    }
    let listed = console_rpc(&app, "meta/gating/questions", json!({})).await;
    let set = listed["result"]["question_sets"][0].clone();
    let pending_id = set["pending_id"].as_str().expect("pending id").to_string();
    let decided = console_rpc(
        &app,
        "meta/gating/decide",
        json!({
            "pending_id": pending_id,
            "decision": "approve",
            "presented_digest": set["subject_digest"],
            "answers": [{"question_id": "day", "answer": {"kind": "choice", "choice_id": "fri"}}],
        }),
    )
    .await;
    if decided["result"]["kind"] != json!("question_set") {
        runtime.shutdown().await;
        panic!("the decide of the set's id is the question set's: {decided}");
    }
    let told = model
        .request_with(&[
            "ask_user_result\\n",
            r#"\"outcome\":\"answered\""#,
            r#"\"choice_id\":\"fri\""#,
        ])
        .await;
    let listed_after = console_rpc(&app, "meta/gating/questions", json!({})).await;
    runtime.shutdown().await;

    assert!(result.contains(&pending_id), "the call was given the id");
    assert_eq!(
        listed["result"]["question_sets"].as_array().map(Vec::len),
        Some(1),
        "{listed}"
    );
    assert_eq!(set["origin"], json!({ "identity": IDENTITY }), "{listed}");
    assert_eq!(set["title"], json!("Release plan"), "{listed}");
    assert_eq!(set["questions"][0]["id"], json!("day"), "{listed}");
    assert_eq!(decided["result"]["pending_id"], json!(pending_id));
    assert_eq!(decided["result"]["outcome"], json!("answered"));
    assert!(
        told.contains(&pending_id),
        "the member reads the request id"
    );
    assert_eq!(
        listed_after["result"],
        json!({ "question_sets": [] }),
        "an answered set is no longer listed"
    );
}

/// Send the member `text` as an input of its own, under `key`.
async fn send_text(runtime: &UnifiedRuntime, text: &str, key: &str) {
    runtime
        .identity_runtime()
        .expect("identity runtime installed")
        .send_keyed(
            &AgentIdentity::parse(IDENTITY).unwrap(),
            None,
            &meerkat_core::ContentInput::Text(text.to_string()),
            key,
        )
        .await
        .expect("the keyed send commits");
}

/// A long-term agent has the tool again after its runtime restarts: the
/// build that resumes its session on the restarted runtime offers its model
/// the tools it offered before the restart, `ask_user` among them. The
/// tool is a dispatcher of the host's process, which no session record
/// carries: the host mounts it on every build, a resume included.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_is_offered_the_tool_again_after_its_runtime_restarts() {
    const BEFORE: &str = "BEFORE-RESTART-MIKE-5: say ok.";
    const AFTER: &str = "AFTER-RESTART-MIKE-5: say ok.";
    let state = tempfile::tempdir().unwrap();
    // One mob for both runtimes: a restart keeps the mob's definition.
    let mob = definition();

    let before = AskingModel::new();
    let first = runtime_of(mob.clone(), state.path(), &before).await;
    send_text(&first, BEFORE, "before-restart").await;
    before.request_with(&[BEFORE]).await;
    let mut offered_before = before.tools.lock().unwrap().clone();
    offered_before.sort();
    first.shutdown().await;
    drop(first);

    let after = AskingModel::new();
    let second = runtime_of(mob, state.path(), &after).await;
    send_text(&second, AFTER, "after-restart").await;
    let resumed = after.request_with(&[AFTER]).await;
    let mut offered_after = after.tools.lock().unwrap().clone();
    offered_after.sort();
    second.shutdown().await;

    assert!(
        resumed.contains(BEFORE),
        "the restarted runtime resumed the member's session, with its turn from before the \
         restart: {resumed}"
    );
    assert!(
        offered_before.iter().any(|tool| tool == "ask_user"),
        "the member is offered the tool before the restart: {offered_before:?}"
    );
    assert_eq!(
        offered_after, offered_before,
        "the resumed member is offered the tools it was offered before the restart"
    );
}

/// The launch's identity policy of the row below: the stdio host may create
/// an agent of the profile `worker`, at once.
fn the_host_creates_workers() -> Arc<IdentityCreationPolicy> {
    Arc::new(
        IdentityCreationPolicy::parse(&json!({
            "enabled": true,
            "peers": {"default": "allow"},
            "approval": {"rules": [{
                "change": ["create"],
                "requester": {"kind": "host"},
                "target": {"profile": ["worker"]},
                "outcome": {"kind": "allow"},
            }]},
        }))
        .expect("the policy parses")
        .expect("the policy is enabled"),
    )
}

/// A question set is its asking member's, and so is what becomes of it. A
/// person forks a side chat of the agent, private to them, and the side
/// chat's own turn asks a question. The person closes the side chat, and
/// the stdio host creates a long-term agent under the side chat's name.
/// The set was withdrawn when its asker ended: no other person is listed it
/// or answers it, its notice is settled as failed for good, and the model of
/// the agent that holds the name now is sent nothing of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_created_under_an_ended_private_side_chats_name_is_sent_nothing_of_its_question_set()
 {
    const FIRST_TURN: &str = "FIRST-TURN-OSCAR-2: say ok.";
    let state = tempfile::tempdir().unwrap();
    let model = AskingModel::new();
    let runtime = runtime(state.path(), &model).await;
    assert!(
        runtime.attach_identity_policy(the_host_creates_workers(), IdentityFamilyOptions::new()),
        "the runtime serves identities and takes the policy"
    );
    let app = runtime.build_console_json_router(decision_state());
    let questions = |person: &'static str| {
        let app = app.clone();
        async move { console_rpc_as(&app, person, "meta/gating/questions", json!({})).await }
    };

    // The agent's first turn gives it a conversation to fork.
    send_text(&runtime, FIRST_TURN, "first-turn").await;
    model.request_with(&[FIRST_TURN]).await;
    let mut forked = Value::Null;
    for _ in 0..100 {
        forked = console_rpc(
            &app,
            "meta/fork_member",
            json!({"source_member_id": IDENTITY, "agent_identity": SIDE_CHAT}),
        )
        .await;
        if forked["error"].is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(
        forked["error"].is_null(),
        "the person forks a side chat: {forked}"
    );

    // The side chat's own turn asks.
    let sent = console_rpc(
        &app,
        "meta/console/send",
        json!({
            "identity": SIDE_CHAT,
            "content": ASK_NOW,
            "origin": "console:row",
            "idempotency_key": "the-side-chat-asks",
        }),
    )
    .await;
    assert!(
        sent["error"].is_null(),
        "the person sends to the side chat: {sent}"
    );
    model
        .request_with(&[CALL_ID, r#"\"outcome\":\"asked\""#])
        .await;
    let owners_list = questions(PERSON).await;
    let set = owners_list["result"]["question_sets"][0].clone();
    let pending_id = set["pending_id"]
        .as_str()
        .unwrap_or_else(|| panic!("the owner is listed the set: {owners_list}"))
        .to_string();
    let others_list_while_it_lives = questions(OTHER_PERSON).await;

    // The owner closes the side chat; the host creates an agent under its
    // name; another person then reads the questions and tries to answer.
    let retired = console_rpc(&app, "meta/retire_member", json!({"member_id": SIDE_CHAT})).await;
    assert!(
        retired["error"].is_null(),
        "the owner closes the side chat: {retired}"
    );
    tokio::time::sleep(Duration::from_secs(3)).await;
    let created = stdio_rpc(
        &runtime,
        "meta/identity/create",
        json!({
            "request_id": "an-agent-under-the-name",
            "agents": [{"name": SIDE_CHAT, "profile": "worker"}],
        }),
    )
    .await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let others_list_after = questions(OTHER_PERSON).await;
    let others_answer = console_rpc_as(
        &app,
        OTHER_PERSON,
        "meta/gating/decide",
        json!({
            "pending_id": pending_id,
            "decision": "approve",
            "presented_digest": set["subject_digest"],
            "answers": [{"question_id": "day", "answer": {"kind": "choice", "choice_id": "fri"}}],
        }),
    )
    .await;

    // What becomes of the set's notice: wait until a model is sent the
    // set's result, or the notice is settled as failed.
    let decision_id =
        meerkat_core::approval::decision::DecisionId::new(pending_id.clone()).expect("decision id");
    let stored = || {
        runtime
            .decision_owner()
            .get(&decision_id)
            .expect("the set's decision")
    };
    let deadline = tokio::time::Instant::now() + Duration::from_mins(1);
    let (sent_to_a_model, notice) = loop {
        let sent_to_a_model = model
            .requests
            .lock()
            .unwrap()
            .iter()
            .find(|request| request.contains("ask_user_result\\n") && request.contains(&pending_id))
            .cloned();
        // The notice's state, as the decision's wire form spells it.
        let notice = serde_json::to_value(
            meerkat_runtime::decision::wire::wire_decision(&stored(), false).notice,
        )
        .expect("the notice state");
        if sent_to_a_model.is_some()
            || notice == json!("failed")
            || tokio::time::Instant::now() >= deadline
        {
            break (sent_to_a_model, notice);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    let phase = stored().state.phase;
    runtime.shutdown().await;

    assert_eq!(
        set["origin"],
        json!({ "identity": SIDE_CHAT }),
        "{owners_list}"
    );
    assert_eq!(
        others_list_while_it_lives["result"],
        json!({ "question_sets": [] }),
        "the side chat's set is its owner's while it lives"
    );
    assert_eq!(
        sent_to_a_model, None,
        "no model is sent the result of the ended side chat's set (the agent under the name: \
         {created}; the other person's answer: {others_answer}; the notice: {notice})"
    );
    assert_eq!(
        phase,
        DecisionPhase::Withdrawn,
        "the set was withdrawn when its asker ended"
    );
    assert_eq!(
        notice,
        json!("failed"),
        "the set's notice is settled as failed"
    );
    assert_eq!(
        others_list_after["result"],
        json!({ "question_sets": [] }),
        "no other person is listed the set once another member holds the name"
    );
    assert!(
        !others_answer["error"].is_null(),
        "no other person answers the set: {others_answer}"
    );
}
