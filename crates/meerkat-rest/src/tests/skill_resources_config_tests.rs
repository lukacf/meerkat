//! Skill resources declared through the configuration routes
//! (`[skills.resources]`).
//!
//! `PATCH /config` and `PUT /config` write the section. A session created
//! after the write has the two read-only skill resource tools and reads
//! what is declared under each named key; a session built before it keeps
//! the tools it was built with. A declaration that is wrong without a look
//! at the file system is refused at the write with `400`, by its
//! configuration key, and nothing is written.
//!
//! The rows drive the router in process, composed as the binary composes
//! it, over a realm document on disk.

use super::allowed_origins_tests::{REALM, load_rest_state, send};
use super::*;
use axum::body::Body;
use axum::http::{Request, header};

/// The source id of the fixture's skills repository.
const SOURCE: &str = "dc256086-0d2f-4f61-a307-320d4148107f";
const GUIDE: &str = "# Guide\n\nthe skill's own reference\n";
const CONVENTIONS: &str = "# Conventions\n\nread by two skills\n";
const RESOURCE_TOOLS: [&str; 2] = ["skill_list_resources", "skill_read_resource"];

/// A plugin directory: the skills `alpha` and `beta` in
/// `<plugin>/skills/<skill>/`, each with one reference of its own, and one
/// document beside them.
pub(super) struct Plugin {
    _temp: TempDir,
    root: std::path::PathBuf,
}

impl Plugin {
    pub(super) fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().canonicalize().unwrap().join("plugin");
        for skill in ["alpha", "beta"] {
            let dir = root.join("skills").join(skill);
            std::fs::create_dir_all(dir.join("references")).unwrap();
            std::fs::write(
                dir.join("SKILL.md"),
                format!("---\nname: {skill}\ndescription: {skill}\n---\nBody of {skill}.\n"),
            )
            .unwrap();
            std::fs::write(dir.join("references").join("guide.md"), GUIDE).unwrap();
        }
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("docs").join("conventions.md"), CONVENTIONS).unwrap();
        Self { _temp: temp, root }
    }

    pub(super) fn key(skill: &str) -> Value {
        json!({ "source_uuid": SOURCE, "skill_name": skill })
    }

    /// `alpha` named for its own resources, and the plugin's document
    /// declared for `alpha` and `beta`.
    fn resources(&self) -> Value {
        json!({
            "skills": [Self::key("alpha")],
            "shared_documents": [{
                "plugin_root": self.root,
                "document": "docs/conventions.md",
                "skills": [Self::key("alpha"), Self::key("beta")],
            }],
        })
    }

    /// The plugin's skills as a configured filesystem repository.
    pub(super) fn repository(&self) -> Value {
        json!({
            "name": "team",
            "source_uuid": SOURCE,
            "type": "filesystem",
            "path": self.root.join("skills"),
        })
    }

    /// The `skills` section that configures the plugin's repository and
    /// declares `resources`.
    fn skills_section(&self, resources: Value) -> Value {
        json!({
            "repositories": [self.repository()],
            "resources": resources,
        })
    }
}

/// A model that calls the tool its prompt names: a last user message
/// holding `CALL <tool> <json arguments>` is answered with that tool call,
/// every other request with the text "ok". It records the tool names each
/// request offers and every tool result it is sent.
#[derive(Default)]
pub(super) struct RecordingCallScript {
    offered: std::sync::Mutex<Vec<Vec<String>>>,
    results: std::sync::Mutex<Vec<(bool, String)>>,
}

impl RecordingCallScript {
    /// The tool names of the newest request, sorted.
    fn last_offered(&self) -> Vec<String> {
        let mut offered = self
            .offered
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("a request reached the model");
        offered.sort();
        offered
    }

    /// The newest tool result the model was sent: whether it is an error,
    /// and its text.
    fn last_result(&self) -> (bool, String) {
        self.results
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("the model was sent a tool result")
    }

    /// The newest tool result as the JSON answer of a call that succeeded.
    fn last_answer(&self) -> Value {
        let (is_error, text) = self.last_result();
        assert!(!is_error, "the call must succeed: {text}");
        serde_json::from_str(&text).unwrap_or_else(|error| panic!("JSON answer ({error}): {text}"))
    }
}

#[async_trait]
impl LlmClient for RecordingCallScript {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
        self.offered.lock().unwrap().push(
            request
                .tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect(),
        );
        let asked = match request.messages.last() {
            Some(meerkat_core::Message::User(user)) => {
                let text = user.text_content();
                text.find("CALL ").and_then(|at| {
                    let (name, arguments) = text[at + "CALL ".len()..].split_once(' ')?;
                    let arguments = serde_json::Deserializer::from_str(arguments)
                        .into_iter::<Value>()
                        .next()?
                        .ok()?;
                    Some((name.to_string(), arguments))
                })
            }
            Some(meerkat_core::Message::ToolResults { results, .. }) => {
                self.results.lock().unwrap().extend(
                    results
                        .iter()
                        .map(|result| (result.is_error, result.text_content())),
                );
                None
            }
            _ => None,
        };
        let usage = Ok(LlmEvent::UsageUpdate {
            usage: meerkat_core::TurnUsage::host_declared(
                provider_for_successful_rest_test_model(&request.model),
                &request.model,
                meerkat_core::Usage::default(),
            ),
        });
        let events = match asked {
            Some((name, args)) => vec![
                Ok(LlmEvent::ToolCallComplete {
                    id: format!("call_{name}"),
                    name,
                    args,
                    meta: None,
                }),
                usage,
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(meerkat_core::StopReason::ToolUse),
                }),
            ],
            None => vec![
                Ok(LlmEvent::TextDelta {
                    delta: "ok".to_string(),
                    meta: None,
                }),
                usage,
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                }),
            ],
        };
        Box::pin(stream::iter(events))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Other
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

/// A server state over a realm document on disk whose model is `llm`.
pub(super) async fn rest_state(temp: &TempDir, llm: &Arc<RecordingCallScript>) -> AppState {
    let mut state = load_rest_state(temp, "")
        .await
        .expect("the server state loads");
    state.llm_client_override = Some(llm.clone());
    state
}

pub(super) fn json_request(method: &str, uri: &str, body: &Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

/// The JSON answer of a request that must succeed.
pub(super) async fn ok(state: &AppState, request: Request<Body>) -> Value {
    let answer = send(state, request).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    serde_json::from_str(&answer.body).expect("a JSON answer")
}

async fn get_config(state: &AppState) -> Value {
    ok(
        state,
        Request::builder()
            .method("GET")
            .uri("/config")
            .body(Body::empty())
            .unwrap(),
    )
    .await
}

/// A session created with `prompt` and the builtin tools on, which this
/// server leaves off unless the realm key `tools.builtins_enabled` or the
/// create request turns them on: its id.
async fn create_session(state: &AppState, prompt: String) -> String {
    ok(
        state,
        json_request(
            "POST",
            "/sessions",
            &json!({ "prompt": prompt, "enable_builtins": true }),
        ),
    )
    .await["session_id"]
        .as_str()
        .expect("session id")
        .to_string()
}

/// One more turn of `session` with `prompt`.
async fn continue_session(state: &AppState, session: &str, prompt: String) {
    ok(
        state,
        json_request(
            "POST",
            &format!("/sessions/{session}/messages"),
            &json!({ "session_id": session, "prompt": prompt }),
        ),
    )
    .await;
}

fn list_prompt(skill: &str) -> String {
    format!("CALL skill_list_resources {}", Plugin::key(skill))
}

fn read_prompt(skill: &str, path: &str) -> String {
    format!(
        "CALL skill_read_resource {}",
        json!({ "source_uuid": SOURCE, "skill_name": skill, "path": path })
    )
}

fn offered_resource_tools(offered: &[String]) -> usize {
    RESOURCE_TOOLS
        .iter()
        .filter(|tool| offered.iter().any(|name| name == *tool))
        .count()
}

/// `PATCH /config` declares skill resources, and a session created after
/// it with the builtin tools on has the two skill resource tools and reads
/// what is declared under each named key. A session built before the write
/// keeps the tools it was built with.
#[tokio::test]
async fn patch_config_declares_skill_resources_for_the_sessions_built_after_it() {
    let plugin = Plugin::new();
    let temp = TempDir::new().unwrap();
    let llm = Arc::new(RecordingCallScript::default());
    let state = rest_state(&temp, &llm).await;

    // Before any declaration: no session has either tool.
    let earlier = create_session(&state, list_prompt("alpha")).await;
    let undeclared = llm.last_offered();
    assert!(
        undeclared.iter().any(|tool| tool == "datetime"),
        "the session has the builtin tools: {undeclared:?}"
    );
    assert_eq!(offered_resource_tools(&undeclared), 0, "{undeclared:?}");
    assert!(llm.last_result().0, "an undeclared resource is not listed");

    let written = ok(
        &state,
        json_request(
            "PATCH",
            "/config",
            &json!({ "skills": plugin.skills_section(plugin.resources()) }),
        ),
    )
    .await;
    assert_eq!(
        written["config"]["skills"]["resources"],
        plugin.resources(),
        "the write answers the section as it is stored"
    );
    assert_eq!(
        get_config(&state).await["config"]["skills"]["resources"],
        plugin.resources()
    );

    // A session built after the write: both tools, and nothing else new.
    let session = create_session(&state, list_prompt("alpha")).await;
    let mut expected = undeclared.clone();
    expected.extend(RESOURCE_TOOLS.map(String::from));
    expected.sort();
    assert_eq!(llm.last_offered(), expected);
    assert_eq!(
        llm.last_answer()["artifacts"]
            .as_array()
            .expect("artifacts")
            .iter()
            .map(|artifact| artifact["path"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["references/guide.md", "shared/docs/conventions.md"]
    );
    for (skill, path, content) in [
        ("alpha", "references/guide.md", GUIDE),
        ("alpha", "shared/docs/conventions.md", CONVENTIONS),
        ("beta", "shared/docs/conventions.md", CONVENTIONS),
    ] {
        continue_session(&state, &session, read_prompt(skill, path)).await;
        assert_eq!(
            llm.last_answer()["artifact"]["content"],
            content,
            "{skill} reads {path}"
        );
    }
    // What the declaration does not name stays refused.
    continue_session(&state, &session, read_prompt("beta", "references/guide.md")).await;
    let (is_error, text) = llm.last_result();
    assert!(
        is_error && !text.contains("the skill's own reference"),
        "{text}"
    );

    // The session built before the write keeps the tools it was built
    // with: nothing of a declaration is added to a built session.
    continue_session(&state, &earlier, list_prompt("alpha")).await;
    assert_eq!(llm.last_offered(), undeclared);
    assert!(llm.last_result().0);

    // This server builds its sessions from the realm key
    // `tools.builtins_enabled`, which is off here: a session created with
    // no option of its own has no builtin tool and neither resource tool,
    // though the realm declares.
    ok(
        &state,
        json_request(
            "POST",
            "/sessions",
            &json!({ "prompt": list_prompt("alpha") }),
        ),
    )
    .await;
    let by_default = llm.last_offered();
    assert!(
        !by_default.iter().any(|tool| tool == "datetime"),
        "the server's default has no builtin tools: {by_default:?}"
    );
    assert_eq!(offered_resource_tools(&by_default), 0, "{by_default:?}");
}

/// A declaration that is wrong without a look at the file system is
/// refused at the write with `400`, whose typed details name the
/// configuration key and a reason code, through both routes; the realm
/// document keeps its bytes and the configuration its generation.
#[tokio::test]
async fn config_writes_refuse_a_wrong_skill_resource_declaration_by_its_key() {
    let plugin = Plugin::new();
    let temp = TempDir::new().unwrap();
    let llm = Arc::new(RecordingCallScript::default());
    let state = rest_state(&temp, &llm).await;
    let document = temp.path().join("realms").join(REALM).join("config.toml");
    let before = get_config(&state).await;
    let bytes_before = tokio::fs::read_to_string(&document).await.unwrap();
    let shared = |plugin_root: Value, document: &str, skills: &[&str]| {
        json!({
            "plugin_root": plugin_root,
            "document": document,
            "skills": skills.iter().map(|skill| Plugin::key(skill)).collect::<Vec<_>>(),
        })
    };
    let root = json!(plugin.root);
    let cases = [
        (
            "a plugin root that is not absolute",
            json!({
                "shared_documents": [
                    shared(root.clone(), "docs/conventions.md", &["alpha"]),
                    shared(json!("plugin"), "docs/glossary.md", &["alpha"]),
                ],
            }),
            "skills.resources.shared_documents[1]",
            "plugin_root_not_absolute",
        ),
        (
            "a document path that leaves the plugin root",
            json!({
                "shared_documents": [shared(root.clone(), "../conventions.md", &["alpha"])],
            }),
            "skills.resources.shared_documents[0]",
            "document_path_refused",
        ),
        (
            "a shared document that names no skill",
            json!({
                "shared_documents": [shared(root.clone(), "docs/conventions.md", &[])],
            }),
            "skills.resources.shared_documents[0]",
            "no_skill",
        ),
        (
            "one listed name for two files of a skill",
            json!({
                "shared_documents": [
                    shared(root.clone(), "docs/conventions.md", &["alpha"]),
                    shared(
                        json!(plugin.root.join("skills")),
                        "docs/conventions.md",
                        &["alpha"],
                    ),
                ],
            }),
            "skills.resources.shared_documents[1]",
            "listing_name_taken",
        ),
    ];
    for (case, resources, key, reason) in cases {
        let skills = plugin.skills_section(resources);
        let mut replaced = before["config"].clone();
        replaced["skills"] = skills.clone();
        for (method, body) in [
            ("PATCH", json!({ "skills": skills })),
            ("PUT", json!({ "config": replaced })),
        ] {
            let answer = send(&state, json_request(method, "/config", &body)).await;
            assert_eq!(
                answer.status,
                StatusCode::BAD_REQUEST,
                "{case} through {method}: {}",
                answer.body
            );
            let refusal: Value = serde_json::from_str(&answer.body).expect("a JSON refusal");
            assert_eq!(
                refusal["code"], "CONFIG_WRITE_REFUSED",
                "{case} through {method}: {}",
                answer.body
            );
            assert_eq!(
                refusal["details"],
                json!({
                    "type": "skill_resource_declaration_refused",
                    "key": key,
                    "reason": reason,
                }),
                "{case} through {method}: the typed details name the key and the reason"
            );
            assert!(
                answer.body.contains(key),
                "{case} through {method}: the text names the key: {}",
                answer.body
            );
            assert_eq!(
                tokio::fs::read_to_string(&document).await.unwrap(),
                bytes_before,
                "{case} through {method}: the realm document keeps its bytes"
            );
        }
    }
    let after = get_config(&state).await;
    assert_eq!(
        after, before,
        "a refused write stores nothing and moves no generation"
    );
    assert!(
        after["config"]["skills"].get("resources").is_none(),
        "a config that declares nothing answers no resources member"
    );
}
