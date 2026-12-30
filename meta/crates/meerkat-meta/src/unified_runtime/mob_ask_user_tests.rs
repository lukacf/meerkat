//! The question a member of a second mob asks a person, in a real turn.
//!
//! The fixture is the launch of the agent memory rows
//! ([`super::mob_memory_tests`]): a launch that composes an identity plane
//! for its launch mob and for a second mob of its host, with an agent of
//! ONE name, `desk`, in each. The row gives the launch what a gateway with
//! a Console gives it: durable decisions in a state directory and a Console
//! on which a person decides, so the launch mob's agent can ask a person.
//! The members' model calls the `ask_user` tool its member's build carries.

#![allow(clippy::expect_used)]

use std::sync::{Arc, Mutex, PoisonError};

use meerkat_core::ask_user::ASK_USER_TOOL;

use super::mob_memory_tests::{
    DESK, config_of_the_launch, desk, launch_with_memory, with_a_second_mob,
};
use crate::console_schedules::{ConsoleScheduleDoor, ConsoleScheduledSend};
use crate::durable_decisions::RuntimeDecisions;

/// What the row sends the launch mob's `desk` to make it ask.
const ASK_OF_THE_LAUNCH_DESK: &str = "ASK-LAUNCH-DESK: ask which day to release.";
/// What the row sends the second mob's `desk` to make it ask.
const ASK_OF_THE_SECOND_DESK: &str = "ASK-SECOND-DESK: ask which day to release.";
/// The file of the durable decisions under a state directory.
const DECISIONS_FILE: &str = "approval_decisions.sqlite3";

/// The id of the tool call the model makes for the ask `ask`.
fn call_id_of(ask: &str) -> String {
    format!(
        "call-{}",
        ask.split(':').next().unwrap_or_default().to_lowercase()
    )
}

/// A Console send path that sends nothing: installed, it says the launch
/// serves a Console on which a person decides.
struct APersonDecides;

#[async_trait::async_trait]
impl ConsoleScheduleDoor for APersonDecides {
    fn takes_a_persons_decision(&self) -> bool {
        true
    }

    fn refuses_every_caller(&self) -> bool {
        false
    }

    async fn send(
        &self,
        _send: &ConsoleScheduledSend,
        _delivery_key: &str,
        _fire: Option<crate::schedule_wiring::ConsoleFireOf>,
    ) -> Result<(), String> {
        Ok(())
    }
}

/// A members' model that calls its member's `ask_user` tool once for the
/// newest ask its conversation holds ([`ASK_OF_THE_LAUNCH_DESK`],
/// [`ASK_OF_THE_SECOND_DESK`]) and answers every other request in text. It
/// keeps every request it was sent, rendered.
#[derive(Clone, Default)]
struct AsksAPerson {
    asked: Arc<Mutex<Vec<String>>>,
}

impl AsksAPerson {
    /// The first request whose messages hold every one of `needles`, once
    /// there is one, or none after thirty seconds.
    async fn request_with(&self, needles: &[&str]) -> Option<String> {
        for _ in 0..300 {
            let found = self
                .asked
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .find(|request| needles.iter().all(|needle| request.contains(needle)))
                .cloned();
            if found.is_some() {
                return found;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        None
    }
}

#[async_trait::async_trait]
impl meerkat_client::LlmClient for AsksAPerson {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a meerkat_client::LlmRequest,
    ) -> meerkat_client::types::LlmStream<'a> {
        // The newest ask of the conversation, called for once: a request
        // after the call carries the call, by its id, after the ask.
        let rendered = serde_json::to_string(&request.messages).unwrap_or_default();
        let call = [ASK_OF_THE_LAUNCH_DESK, ASK_OF_THE_SECOND_DESK]
            .into_iter()
            .filter_map(|ask| rendered.rfind(ask).map(|at| (at, ask)))
            .max_by_key(|(at, _)| *at)
            .and_then(|(at, ask)| {
                let after = rendered.get(at..).unwrap_or_default();
                (!after.contains(&call_id_of(ask))).then(|| call_id_of(ask))
            });
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(rendered);
        let (lead, stop_reason) = match call {
            Some(id) => (
                meerkat_client::LlmEvent::ToolCallComplete {
                    id,
                    name: ASK_USER_TOOL.to_string(),
                    args: serde_json::json!({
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
                    }),
                    meta: None,
                },
                meerkat_core::StopReason::ToolUse,
            ),
            None => (
                meerkat_client::LlmEvent::TextDelta {
                    delta: "noted".to_string(),
                    meta: None,
                },
                meerkat_core::StopReason::EndTurn,
            ),
        };
        let [usage, done] = crate::mob_handle_runtime::test_llm_usage::usage_then_done(
            request,
            meerkat_core::Provider::OpenAI,
            stop_reason,
        );
        Box::pin(futures::stream::iter(vec![Ok(lead), Ok(usage), Ok(done)]))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

/// On a host of two mobs whose launch mob's agents can ask a person, an
/// agent of the second mob that calls `ask_user` in a turn is answered, in
/// that turn, that no person can be asked: an answer could not be routed
/// back to a member of that mob. Nothing is held for it, under its name or
/// any other, and no decision store is written. The launch mob's agent of
/// the same name, asked after it, is asked, and the one set held is its
/// own. Each turn is sent through its mob's own identity runtime, and the
/// tool each model calls is the one its member's build carries.
#[tokio::test]
async fn a_second_mobs_agent_that_asks_a_person_in_a_turn_is_answered_that_none_can_be_asked() {
    let temp = tempfile::tempdir().expect("tempdir");
    let model = AsksAPerson::default();
    let of_the_members = model.clone();
    let mut kept = with_a_second_mob(
        launch_with_memory(&temp, config_of_the_launch(), move |spec| {
            spec.with_options(crate::mob_handle_runtime::MobBootstrapOptions {
                allow_ephemeral_sessions: false,
                notify_orchestrator_on_resume: true,
                default_llm_client: Some(Arc::new(of_the_members)),
            })
        })
        .await,
    )
    .await;
    // What a gateway with a Console gives its launch: a Console on which a
    // person decides, and durable decisions in its state directory. The
    // runtime fills its one question surface from them, for its launch mob.
    let state_dir = temp.path().join("decisions");
    std::fs::create_dir_all(&state_dir).expect("the state directory");
    kept.host
        .console_schedule_doors()
        .install(Arc::new(APersonDecides));
    let decisions = RuntimeDecisions::in_state_dir(
        &state_dir,
        meerkat_core::RealmId::parse("team").expect("realm"),
        crate::durable_decisions::DecisionIngressDeclarations::default(),
        Arc::new(
            crate::runtime::SqliteMetadataStore::open(state_dir.join("metadata.sqlite3"))
                .expect("a metadata store in the state directory"),
        ),
        kept.host.mob_handle().mob_id().to_string(),
        true,
    );
    kept.host.set_durable_decisions(decisions.clone());
    let text = |content: &str| meerkat_core::ContentInput::Text(content.to_string());
    let held = || {
        crate::ask_user::open_question_sets(&decisions)
            .expect("the open question sets read")
            .iter()
            .map(|set| set.asker().to_string())
            .collect::<Vec<_>>()
    };

    let second_context = kept.second_context().await;
    assert!(
        second_context.is_some(),
        "the second mob of the host has an identity plane"
    );
    if let Some(second_context) = second_context {
        let to_the_second_desk = second_context
            .runtime
            .send(&desk(), &text(ASK_OF_THE_SECOND_DESK))
            .await;
        assert!(
            to_the_second_desk.is_ok(),
            "the send to the second mob's agent: {:?}",
            to_the_second_desk.as_ref().err()
        );
    }
    let answered_the_second_desk = model
        .request_with(&[
            &call_id_of(ASK_OF_THE_SECOND_DESK),
            r#"\"outcome\":\"no_human_surface\""#,
        ])
        .await;
    assert!(
        answered_the_second_desk.is_some(),
        "the second mob's agent's call is answered, in its turn, that no person can be asked"
    );
    assert_eq!(
        held(),
        Vec::<String>::new(),
        "no question set is held for the second mob's agent, under any name"
    );
    assert!(
        !state_dir.join(DECISIONS_FILE).exists(),
        "the call of the second mob's agent writes no decision store"
    );

    let to_the_launch_desk = kept
        .launch_context
        .runtime
        .send(&desk(), &text(ASK_OF_THE_LAUNCH_DESK))
        .await;
    assert!(
        to_the_launch_desk.is_ok(),
        "the send to the launch mob's agent: {:?}",
        to_the_launch_desk.as_ref().err()
    );
    let answered_the_launch_desk = model
        .request_with(&[
            &call_id_of(ASK_OF_THE_LAUNCH_DESK),
            r#"\"outcome\":\"asked\""#,
        ])
        .await;
    assert!(
        answered_the_launch_desk.is_some(),
        "the launch mob's agent of the same name is asked: its launch has a person to ask"
    );
    assert_eq!(
        held(),
        vec![DESK.to_string()],
        "one set is held: the launch mob's agent's"
    );
    kept.shut_down().await;
}

// ---- The names a deny list may name on every member build ----

mod deny_names_tests {
    //! Rows for the names a profile's `tools.deny` may list on every member
    //! build, whether or not the build carries a tool of that name: the stock
    //! tools (`ask_user` and `alert_user`) and the eight identity tools.
    //!
    //! The identity tools are offered to a member only while the host's
    //! identity surface is mounted on its session, so a member build can come
    //! without them. The rows build such a request, pass it through the hook
    //! every member build passes (`AskUserSlot::mount`), and hand what the hook
    //! left to Core's factory, which judges the deny list. The profile, the mob
    //! and the member are made up for the rows.

    #![allow(clippy::panic)]

    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::{Arc, Mutex, PoisonError};

    use async_trait::async_trait;
    use meerkat_core::ops::DeclaredToolRestriction;
    use meerkat_core::service::{
        CreateSessionRequest, DeferredPromptPolicy, InitialTurnPolicy, SessionBuildOptions,
    };
    use meerkat_core::tool_grant::{GrantGateRefusal, GrantGatedTools};
    use meerkat_core::{
        AgentToolDispatcher, ToolCallView, ToolDef, ToolDispatchOutcome, ToolError,
        ToolVocabularySource,
    };
    use serde_json::json;

    use meerkat_core::alert_user::ALERT_USER_TOOL;
    use meerkat_core::ask_user::ASK_USER_TOOL;

    use crate::ask_user::{AskUserSlot, STOCK_MEMBER_TOOLS};
    use crate::identity_creation::IDENTITY_TOOLS;

    /// What a mob profile that denies `names` declares for its members' builds,
    /// before any host adds its own names.
    fn a_profile_that_denies(names: &[&str]) -> DeclaredToolRestriction {
        DeclaredToolRestriction {
            declared_by: "profile 'worker'".to_string(),
            enabled_families: vec!["comms".to_string()],
            read_only: false,
            deny: names.iter().copied().collect(),
            vocabulary: BTreeMap::new(),
            deferred_mcp_servers: BTreeSet::new(),
        }
    }

    /// A create request with build options: of a mob member when `member`, and
    /// with `restriction` as its declared tool restriction.
    fn a_build_request(
        member: bool,
        restriction: Option<DeclaredToolRestriction>,
    ) -> CreateSessionRequest {
        CreateSessionRequest {
            model: "claude-sonnet-4-5".to_owned(),
            prompt: "".into(),
            injected_context: Vec::new(),
            system_prompt: meerkat_core::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: InitialTurnPolicy::Defer,
            deferred_prompt_policy: DeferredPromptPolicy::Discard,
            build: Some(SessionBuildOptions {
                mob_member_binding: member.then(|| meerkat_core::MobMemberBinding {
                    mob_id: "team".to_owned(),
                    role: "worker".to_owned(),
                    member: "worker-1".to_owned(),
                }),
                declared_tool_restriction: restriction,
                ..Default::default()
            }),
            labels: None,
        }
    }

    /// The request of a member of a profile that denies `denied`, as the hook
    /// every member build passes leaves it.
    fn a_member_build_after_the_hook(denied: &[&str]) -> CreateSessionRequest {
        let mut req = a_build_request(true, Some(a_profile_that_denies(denied)));
        AskUserSlot::default().mount(&mut req);
        req
    }

    /// The names `req`'s declared restriction holds as its host tools names.
    fn host_tools_names(req: &CreateSessionRequest) -> BTreeSet<String> {
        req.build
            .as_ref()
            .and_then(|build| build.declared_tool_restriction.as_ref())
            .and_then(|restriction| restriction.vocabulary.get(&ToolVocabularySource::HostTools))
            .map(|names| {
                names
                    .0
                    .iter()
                    .map(|name| name.as_str().to_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Take the identity tools' names out of `req`'s host tools names: the
    /// declaration with the stock names alone.
    fn with_the_stock_names_alone(mut req: CreateSessionRequest) -> CreateSessionRequest {
        if let Some(names) = req
            .build
            .as_mut()
            .and_then(|build| build.declared_tool_restriction.as_mut())
            .and_then(|restriction| {
                restriction
                    .vocabulary
                    .get_mut(&ToolVocabularySource::HostTools)
            })
        {
            names
                .0
                .retain(|name| STOCK_MEMBER_TOOLS.contains(&name.as_str()));
        }
        req
    }

    /// Tools of the build's host by name, standing in for tools mounted on a
    /// build; each call that reaches one is recorded.
    struct ToolsByName {
        tools: Arc<[Arc<ToolDef>]>,
        reached: Arc<Mutex<Vec<String>>>,
    }

    impl ToolsByName {
        fn new(names: &[&str]) -> Self {
            Self {
                tools: names
                    .iter()
                    .map(|name| {
                        Arc::new(ToolDef::new(
                            *name,
                            format!("{name}, a stand-in"),
                            json!({ "type": "object" }),
                        ))
                    })
                    .collect(),
                reached: Arc::default(),
            }
        }
    }

    #[async_trait]
    impl AgentToolDispatcher for ToolsByName {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::clone(&self.tools)
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            self.reached
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(call.name.to_string());
            Ok(ToolDispatchOutcome::from(meerkat_core::ToolResult::new(
                call.id.to_string(),
                "ok".to_string(),
                false,
            )))
        }
    }

    /// Build an agent with Core's factory from what the hook left on `req`: its
    /// declared restriction, its grant gate (the own entries and the
    /// where-mounted ones) and its host tools, with `mounted` beside them when
    /// given, and no other tool of the host.
    async fn built_by_the_factory(
        req: CreateSessionRequest,
        mounted: Option<Arc<dyn AgentToolDispatcher>>,
    ) -> Result<meerkat::DynAgent, meerkat::BuildAgentError> {
        let build = req.build.unwrap_or_default();
        let host_tools = match (build.host_tools, mounted) {
            (Some(of_the_hook), Some(mounted)) => {
                Some(Arc::new(meerkat_core::DynamicToolComposite::new(vec![
                    of_the_hook,
                    mounted,
                ])) as Arc<dyn AgentToolDispatcher>)
            }
            (of_the_hook, mounted) => of_the_hook.or(mounted),
        };
        let sessions = tempfile::tempdir().map_err(|error| {
            meerkat::BuildAgentError::Config(format!(
                "no directory for the row's sessions: {error}"
            ))
        })?;
        meerkat::AgentFactory::new(sessions.path().join("sessions"))
            .build_agent(
                meerkat::AgentBuildConfig {
                    llm_client_override: Some(Arc::new(meerkat_client::TestClient::default())),
                    host_tools,
                    declared_tool_restriction: build.declared_tool_restriction,
                    grant_gated_tools: build.grant_gated_tools,
                    grant_gated_tools_where_mounted: build.grant_gated_tools_where_mounted,
                    ..meerkat::AgentBuildConfig::new("claude-sonnet-4-5")
                },
                &meerkat_core::Config::default(),
            )
            .await
    }

    /// The names of the tools `agent` offers.
    fn offered(agent: &meerkat::DynAgent) -> BTreeSet<String> {
        agent
            .tool_scope()
            .visible_tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect()
    }

    /// What a build offers and what it lets be called.
    #[derive(Debug, PartialEq, Eq)]
    struct Permissions {
        /// The names of the tools the build offers.
        offered: BTreeSet<String>,
        /// For each stand-in tool, whether a call of it is let through.
        callable: BTreeMap<String, bool>,
        /// The calls that reached a stand-in tool, in order.
        reached: Vec<String>,
    }

    /// Build `req` with the stand-in tools `mounted` beside the hook's host
    /// tools, call each of them once and read what the build offered, let
    /// through and let reach a tool.
    async fn permissions_of(req: CreateSessionRequest, mounted: &[&str]) -> Permissions {
        let tools = Arc::new(ToolsByName::new(mounted));
        let reached = Arc::clone(&tools.reached);
        let mut agent = match built_by_the_factory(req, Some(tools)).await {
            Ok(agent) => agent,
            Err(error) => panic!("the build with {mounted:?} mounted was refused: {error}"),
        };
        let offered = offered(&agent);
        let mut callable = BTreeMap::new();
        for name in mounted {
            let outcome = match agent
                .dispatch_external_tool_call(meerkat_core::ToolCall::new(
                    format!("call-{name}"),
                    (*name).to_string(),
                    json!({}),
                ))
                .await
            {
                Ok(outcome) => outcome,
                Err(error) => panic!("the call of `{name}` was no tool result: {error:?}"),
            };
            callable.insert((*name).to_string(), !outcome.result.is_error);
        }
        let reached = reached
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Permissions {
            offered,
            callable,
            reached,
        }
    }

    /// Every member build with a declared restriction is told the eight
    /// identity tools, beside the stock tools (`ask_user` and `alert_user`),
    /// as names of its host tools, and no other name.
    #[test]
    fn a_member_build_is_told_the_identity_tools_as_host_tools_names() {
        let told = host_tools_names(&a_member_build_after_the_hook(&["identity_archive"]));
        assert!(told.contains(ASK_USER_TOOL), "{told:?}");
        assert!(told.contains(ALERT_USER_TOOL), "{told:?}");
        for name in STOCK_MEMBER_TOOLS.into_iter().chain(IDENTITY_TOOLS) {
            assert!(
                told.contains(name),
                "a member build is not told `{name}`: {told:?}"
            );
        }
        assert_eq!(
            told.len(),
            STOCK_MEMBER_TOOLS.len() + IDENTITY_TOOLS.len(),
            "{told:?}"
        );
    }

    /// A build that is no member build is told nothing, as before: its declared
    /// restriction is its own.
    #[test]
    fn a_build_of_no_member_is_told_no_name() {
        let mut req = a_build_request(false, Some(a_profile_that_denies(&["identity_archive"])));
        AskUserSlot::default().mount(&mut req);
        let told = host_tools_names(&req);
        assert!(told.is_empty(), "{told:?}");
    }

    /// A member build that carries no identity tool takes a deny of each of the
    /// eight: the entries are inert there, and the build offers no tool of
    /// those names.
    #[tokio::test]
    async fn a_member_build_without_the_identity_tools_takes_a_deny_of_each() {
        for denied in [&["identity_archive"][..], &IDENTITY_TOOLS[..]] {
            let req = a_member_build_after_the_hook(denied);
            let agent = match built_by_the_factory(req, None).await {
                Ok(agent) => agent,
                Err(error) => panic!(
                    "a member build without the identity tools refused a deny of {denied:?}: {error}"
                ),
            };
            let offered = offered(&agent);
            for name in IDENTITY_TOOLS {
                assert!(
                    !offered.contains(name),
                    "the row's build carries `{name}`: {offered:?}"
                );
            }
        }
    }

    /// The same build still refuses a deny of a name that is in no vocabulary:
    /// the names the host declares are the stock tools' and the identity
    /// tools' and no more.
    #[tokio::test]
    async fn a_member_build_still_refuses_a_deny_of_a_name_nothing_declares() {
        let req = a_member_build_after_the_hook(&["identity_archived"]);
        match built_by_the_factory(req, None).await {
            Err(meerkat::BuildAgentError::DeclaredToolUnknown(unknown)) => {
                assert_eq!(unknown.tool, "identity_archived");
            }
            Err(other) => panic!("expected the unknown deny name to be refused, got: {other}"),
            Ok(_) => panic!("a deny of a name in no vocabulary built"),
        }
    }

    /// The control: declaring the eight names changes nothing a member is
    /// offered or may call, and nothing a deny does. A build with tools of two
    /// identity tool names and of another name mounted is built twice for each
    /// deny list, once with the hook's declaration and once with the stock
    /// names alone. Both builds offer the same tools, let the same calls
    /// through and let the same calls reach a tool; a denied name is neither
    /// offered nor callable in either, and every other mounted name is both.
    #[tokio::test]
    async fn declaring_the_names_changes_no_offered_or_callable_tool_and_no_denys_effect() {
        const MOUNTED: [&str; 3] = ["identity_archive", "identity_list", "notes_probe"];
        let deny_lists: [&[&str]; 7] = [
            &[],
            &["notes_probe"],
            &["identity_archive"],
            &["identity_archive", "identity_list"],
            &[ASK_USER_TOOL],
            &[ALERT_USER_TOOL],
            &[ASK_USER_TOOL, ALERT_USER_TOOL],
        ];
        for denied in deny_lists {
            let declared = permissions_of(a_member_build_after_the_hook(denied), &MOUNTED).await;
            let stock_alone = permissions_of(
                with_the_stock_names_alone(a_member_build_after_the_hook(denied)),
                &MOUNTED,
            )
            .await;
            assert_eq!(
                declared, stock_alone,
                "declaring the identity tools' names changed a build that denies {denied:?}"
            );
            for name in MOUNTED {
                let is_denied = denied.contains(&name);
                assert_eq!(
                    declared.offered.contains(name),
                    !is_denied,
                    "`{name}` under a deny of {denied:?}: {:?}",
                    declared.offered
                );
                assert_eq!(
                    declared.callable.get(name),
                    Some(&!is_denied),
                    "`{name}` under a deny of {denied:?}"
                );
            }
            let let_through: Vec<String> = MOUNTED
                .iter()
                .filter(|name| !denied.contains(*name))
                .map(|name| (*name).to_string())
                .collect();
            assert_eq!(declared.reached, let_through, "under a deny of {denied:?}");
            // Each stock tool is offered unless the profile denies it by
            // name, and a deny of one leaves the other offered.
            for stock in STOCK_MEMBER_TOOLS {
                assert_eq!(
                    declared.offered.contains(stock),
                    !denied.contains(&stock),
                    "`{stock}` under a deny of {denied:?}: {:?}",
                    declared.offered
                );
            }
        }
    }

    // -----------------------------------------------------------------
    // The same build and a grant gate that names an identity tool.
    //
    // A member's own gate refuses its build for a gated tool name that the
    // build mounts nowhere: such a name is one an operator got wrong. An
    // identity tool is no such name, and a member build can come without it
    // (the top of this module says when). The hook therefore hands Core each
    // identity tool name of the own gate as an entry the gate installs where
    // the build mounts it, which never refuses the build and gates the tool
    // from the moment it appears. Every other name stays an own entry.
    // -----------------------------------------------------------------

    /// A grant gate of the individually gated tools `names`.
    fn a_gate_of(names: &[&str]) -> GrantGatedTools {
        GrantGatedTools {
            tools: names.iter().copied().collect(),
            ..GrantGatedTools::default()
        }
    }

    /// The names of the individually gated tools of `gate`, sorted.
    fn gated_tool_names(gate: Option<&GrantGatedTools>) -> Vec<String> {
        let mut names: Vec<String> = gate
            .map(|gate| {
                gate.tools
                    .iter()
                    .map(|name| name.as_str().to_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// A build request whose own gate is `own` and whose role entries are
    /// `role`: of a mob member when `member`, with `restriction` as its
    /// declared tool restriction, as the hook every member build passes
    /// leaves it.
    fn a_gated_build_after_the_hook(
        member: bool,
        restriction: Option<DeclaredToolRestriction>,
        own: GrantGatedTools,
        role: Option<GrantGatedTools>,
    ) -> CreateSessionRequest {
        let mut req = a_build_request(member, restriction);
        if let Some(build) = req.build.as_mut() {
            build.grant_gated_tools = Some(own);
            build.grant_gated_tools_where_mounted = role;
        }
        AskUserSlot::default().mount(&mut req);
        req
    }

    /// The build options the hook left on `req`.
    fn build_of(req: &CreateSessionRequest) -> &SessionBuildOptions {
        match req.build.as_ref() {
            Some(build) => build,
            None => panic!("the row's request has no build options"),
        }
    }

    /// The hook moves each identity tool name of a member build's own gate to
    /// the build's where-mounted entries, beside what the member's role put
    /// there, and leaves every other entry of both gates where it was.
    #[test]
    fn a_member_builds_own_gate_of_an_identity_tool_becomes_a_where_mounted_entry() {
        let mut own = a_gate_of(&["identity_archive", "identity_list", "notes_probe"]);
        own.families.insert("shell".to_owned());
        own.mcp_servers.insert("records".to_owned());
        let mut role = a_gate_of(&["role_probe"]);
        role.families.insert("schedule".to_owned());
        let req = a_gated_build_after_the_hook(true, None, own, Some(role));
        let build = build_of(&req);

        assert_eq!(
            gated_tool_names(build.grant_gated_tools.as_ref()),
            ["notes_probe"],
            "the own gate after the hook"
        );
        assert_eq!(
            gated_tool_names(build.grant_gated_tools_where_mounted.as_ref()),
            ["identity_archive", "identity_list", "role_probe"],
            "the where-mounted entries after the hook"
        );
        let Some(own) = build.grant_gated_tools.as_ref() else {
            panic!("the hook took the own gate away");
        };
        assert!(own.families.contains("shell"), "{own:?}");
        assert!(own.mcp_servers.contains("records"), "{own:?}");
        assert!(!own.unconfigured_mcp_servers, "{own:?}");
        let Some(role) = build.grant_gated_tools_where_mounted.as_ref() else {
            panic!("the hook took the role entries away");
        };
        assert!(role.families.contains("schedule"), "{role:?}");
        assert!(role.mcp_servers.is_empty(), "{role:?}");
        assert!(!role.unconfigured_mcp_servers, "{role:?}");
    }

    /// All eight identity tool names move, and a member build whose role put
    /// no entry on it gets its where-mounted entries from the hook. The own
    /// gate the hook emptied stays set: a member build always names its gate,
    /// and a build that named none would be given the gate its session
    /// recorded as its own.
    #[test]
    fn every_identity_tool_name_of_the_own_gate_moves() {
        let req = a_gated_build_after_the_hook(true, None, a_gate_of(&IDENTITY_TOOLS), None);
        let build = build_of(&req);
        assert_eq!(
            build.grant_gated_tools.as_ref(),
            Some(&GrantGatedTools::default()),
            "the own gate after the hook: emptied, and still set"
        );
        let mut expected: Vec<String> = IDENTITY_TOOLS
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        expected.sort();
        assert_eq!(
            gated_tool_names(build.grant_gated_tools_where_mounted.as_ref()),
            expected
        );
    }

    /// A gate that names no identity tool is left as it is: the hook makes no
    /// where-mounted entry for it, and a stock tool's name stays an own entry.
    #[test]
    fn a_gate_that_names_no_identity_tool_is_left_as_it_is() {
        let own = a_gate_of(&["notes_probe", ASK_USER_TOOL, ALERT_USER_TOOL]);
        let req = a_gated_build_after_the_hook(true, None, own.clone(), None);
        let build = build_of(&req);
        assert_eq!(build.grant_gated_tools.as_ref(), Some(&own));
        assert!(
            build.grant_gated_tools_where_mounted.is_none(),
            "{:?}",
            build.grant_gated_tools_where_mounted
        );
    }

    /// A build that is no member build keeps its gate whole: an identity tool
    /// name stays an own entry there.
    #[test]
    fn a_build_of_no_member_keeps_its_gate() {
        let own = a_gate_of(&["identity_archive", "notes_probe"]);
        let req = a_gated_build_after_the_hook(false, None, own.clone(), None);
        let build = build_of(&req);
        assert_eq!(build.grant_gated_tools.as_ref(), Some(&own));
        assert!(
            build.grant_gated_tools_where_mounted.is_none(),
            "{:?}",
            build.grant_gated_tools_where_mounted
        );
    }

    /// A member build that carries no identity tool is not refused for a gate
    /// of each of the eight. The row's factory has no runtime, so the gate it
    /// resolved cannot be installed and the build ends there, with the gate's
    /// own answer for that: the names were judged and found gateable, and
    /// what is missing is the grant service a runtime carries.
    #[tokio::test]
    async fn a_member_build_without_the_identity_tools_takes_a_gate_of_each() {
        for gated in [&["identity_archive"][..], &IDENTITY_TOOLS[..]] {
            let req = a_gated_build_after_the_hook(true, None, a_gate_of(gated), None);
            match built_by_the_factory(req, None).await {
                Err(meerkat::BuildAgentError::GrantGate(GrantGateRefusal::NoGrantService)) => {}
                Err(other) => panic!(
                    "a member build without the identity tools refused a gate of {gated:?}: {other}"
                ),
                Ok(_) => panic!("a build without a runtime installed a gate of {gated:?}"),
            }
        }
    }

    /// The refusal of a gate of `gated` by a member build that carries none of
    /// its names: the name the gate was refused for.
    async fn the_name_a_gate_is_refused_for(gated: &[&str]) -> String {
        let req = a_gated_build_after_the_hook(true, None, a_gate_of(gated), None);
        match built_by_the_factory(req, None).await {
            Err(meerkat::BuildAgentError::GrantGate(GrantGateRefusal::UnknownTool { tool })) => {
                tool
            }
            Err(other) => {
                panic!(
                    "expected the gate of {gated:?} to be refused for an unknown name, got: {other}"
                )
            }
            Ok(_) => panic!("a gate of {gated:?} built"),
        }
    }

    /// The same build still refuses a gate of a name that nothing provides: a
    /// misspelt identity tool name, and a name of no vocabulary. The names
    /// the hook hands over are the eight identity tools' and no more.
    #[tokio::test]
    async fn a_member_build_still_refuses_a_gate_of_a_name_nothing_provides() {
        assert_eq!(
            the_name_a_gate_is_refused_for(&["identity_archived"]).await,
            "identity_archived"
        );
        assert_eq!(
            the_name_a_gate_is_refused_for(&["notes_probe"]).await,
            "notes_probe"
        );
    }

    /// A gate that names identity tools and a misspelt name beside them is
    /// refused for the misspelt name, never for an identity tool: the
    /// identity tool that sorts before it does not hide it.
    #[tokio::test]
    async fn a_misspelt_name_beside_identity_tools_is_the_name_the_gate_refuses() {
        assert_eq!(
            the_name_a_gate_is_refused_for(&[
                "identity_archive",
                "identity_archived",
                "identity_list"
            ])
            .await,
            "identity_archived"
        );
    }

    /// A profile that denies an identity tool and gates it too: the deny
    /// wins. The build is not refused for the pair, with the tool mounted or
    /// without it; the tool is not offered, and a call of it is refused by
    /// the deny before it reaches the tool.
    #[tokio::test]
    async fn a_deny_of_a_gated_identity_tool_wins() {
        let a_build = || {
            a_gated_build_after_the_hook(
                true,
                Some(a_profile_that_denies(&["identity_archive"])),
                a_gate_of(&["identity_archive"]),
                None,
            )
        };

        let agent = match built_by_the_factory(a_build(), None).await {
            Ok(agent) => agent,
            Err(error) => panic!("the build without the tool was refused: {error}"),
        };
        assert!(
            !offered(&agent).contains("identity_archive"),
            "{:?}",
            offered(&agent)
        );

        let tools = Arc::new(ToolsByName::new(&["identity_archive", "notes_probe"]));
        let reached = Arc::clone(&tools.reached);
        let mut agent = match built_by_the_factory(a_build(), Some(tools)).await {
            Ok(agent) => agent,
            Err(error) => panic!("the build with the tool mounted was refused: {error}"),
        };
        let offered = offered(&agent);
        assert!(!offered.contains("identity_archive"), "{offered:?}");
        assert!(offered.contains("notes_probe"), "{offered:?}");
        let outcome = match agent
            .dispatch_external_tool_call(meerkat_core::ToolCall::new(
                "call-identity_archive".to_string(),
                "identity_archive".to_string(),
                json!({}),
            ))
            .await
        {
            Ok(outcome) => outcome,
            Err(error) => panic!("the call of the denied tool was no tool result: {error:?}"),
        };
        assert!(
            outcome.result.is_error,
            "the call of a denied and gated tool was let through: {:?}",
            outcome.result
        );
        let answered = format!("{:?}", outcome.result);
        assert!(
            answered.contains("access_denied"),
            "the refusal of the call is not the deny's: {answered}"
        );
        assert!(
            reached
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_empty(),
            "the denied call reached the tool"
        );
    }
}

/// Rows of a destroy of a mob of the host whose request is abandoned while
/// the host releases what it kept for the mob.
///
/// The fixture is the launch of the agent memory rows with its second mob,
/// which is the mob the rows destroy, on a launch that records its storage
/// layout (so each mob it hosts has a directory of its own for its stores)
/// and binds the release of a hosted mob's memory, as a gateway does. A
/// third mob is built by the mob set while the task that follows the set is
/// held, and a destroy asks for no pass, so the first pass after the third
/// mob's build is the one the destroy's release makes. That pass is stood
/// still between taking the third mob's wiring and putting its entry in,
/// and the destroy's request is dropped there.
mod a_destroy_that_is_abandoned {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    use meerkat_mob::MobId;

    use super::super::mob_entries_tests::{set_of, shut_down};
    use super::super::mob_memory_tests::{
        KeptMemory, config_of_the_launch, definition_keeping_memory, launch_with_memory,
        with_a_second_mob,
    };
    use crate::hosted_mob_state::BLOBS;
    use crate::memory::sqlite_store::HOSTED_MOBS_DIR;
    use crate::rpc::mob_addressing::MobRefusalDoor;
    use crate::rpc::mob_hosting::{MOBS_DESTROY, handle_mob_hosting_method};
    use crate::storage_layout::MetaStorageLayout;

    /// How long a row waits for a step of the host before it says that the
    /// step did not come.
    const A_STEP: Duration = Duration::from_mins(1);

    /// What a row reads after the abandoned destroy.
    struct Abandoned {
        kept: KeptMemory,
        /// The mob the destroy named.
        destroyed: MobId,
        /// The mob whose entry the destroy's release was making.
        built: MobId,
        /// The topology state file beside the destroyed mob's store, when
        /// the mob had a store file.
        state_of_the_destroyed: Option<PathBuf>,
        /// The blob store of the destroyed mob, in the mob's own directory:
        /// one of the stores that go with a mob.
        blobs_of_the_destroyed: PathBuf,
        /// The directory of the destroyed mob's memory.
        memory_of_the_destroyed: PathBuf,
    }

    /// The destroy of the second mob, dropped while its release's pass
    /// stands between taking the third mob's wiring and putting its entry
    /// in; then the standstill ended, and the table's tasks at rest.
    async fn a_destroy_dropped_in_its_release(temp: &tempfile::TempDir) -> Abandoned {
        let state_dir = temp.path().join("state");
        std::fs::create_dir_all(&state_dir).expect("the launch's state directory");
        let layout = MetaStorageLayout::with_injected_roots(state_dir, None);
        let kept = with_a_second_mob(
            launch_with_memory(temp, config_of_the_launch(), move |spec| {
                spec.with_meta_storage_layout(layout)
            })
            .await,
        )
        .await;
        let destroyed = kept.second_id.clone();
        let table = Arc::clone(kept.host.other_mobs());
        assert!(
            kept.second_context().await.is_some(),
            "the second mob resolves before its destroy"
        );
        assert!(
            table.entry_in_tests(&destroyed).is_some(),
            "the second mob has its entry before its destroy"
        );

        // What the host keeps for the second mob: a topology state file
        // beside its store when it has a store file, the stores in its own
        // directory, and its memory directory.
        let set = set_of(&kept.host);
        let state_of_the_destroyed =
            super::super::mob_topology::state_path_of(&set, &kept.second_handle().await);
        if let Some(state) = &state_of_the_destroyed
            && !state.exists()
        {
            std::fs::write(state, b"{}").expect("a topology state file beside the store");
        }
        let blobs_of_the_destroyed = kept
            .host
            .mob_runtime()
            .hosted_mob_state()
            .and_then(|state| state.path_of(&destroyed, &BLOBS))
            .expect("the launch keeps a directory for the stores of each mob it hosts");
        std::fs::create_dir_all(&blobs_of_the_destroyed).expect("the mob's blob store");
        std::fs::write(blobs_of_the_destroyed.join("a-blob"), b"kept for the mob")
            .expect("a file in the mob's blob store");
        let memory_of_the_destroyed = kept.of_the_second().root().to_path_buf();
        assert_eq!(
            memory_of_the_destroyed,
            temp.path()
                .join("agent-memory")
                .join(HOSTED_MOBS_DIR)
                .join(destroyed.as_str()),
            "the second mob's memory is its own directory"
        );
        assert!(
            memory_of_the_destroyed.exists(),
            "the second mob's memory directory stands before the destroy"
        );
        // What a gateway that keeps memory for the mobs it hosts gives its
        // runtime: the release of a hosted mob's memory, over the launch's
        // own store.
        kept.host
            .mob_runtime()
            .mob_memory_release()
            .bind(Arc::new(kept.of_the_launch.clone()));

        // From here a pass runs only when a request asks for one.
        table.hold_the_follower_in_tests().await;
        table.destroys_ask_for_no_pass_in_tests();
        let of_the_built = definition_keeping_memory("built");
        let built = of_the_built.id.clone();
        Box::pin(set.mob_create_definition(of_the_built))
            .await
            .expect("the mob set builds a third mob for the host");
        assert!(
            table.entry_in_tests(&built).is_none(),
            "no pass made the third mob's entry yet"
        );

        table.stand_the_next_pass_still_in_tests();
        let resolver = kept.host.mob_resolver();
        let named = destroyed.clone();
        let destroy = tokio::spawn(async move {
            handle_mob_hosting_method(
                &resolver,
                MobRefusalDoor::Host,
                MOBS_DESTROY,
                &serde_json::json!({ "mob_id": named.as_str() }),
            )
            .await
        });
        tokio::time::timeout(A_STEP, table.a_pass_stands_still_in_tests())
            .await
            .expect("the destroy's release makes the pass that takes the third mob's wiring");
        // The request is abandoned: its future is dropped where it waits.
        destroy.abort();
        let _ = destroy.await;
        table.end_the_standstill_in_tests();
        tokio::time::timeout(A_STEP, async {
            while table.pass_tasks_running_in_tests() > 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the table's tasks come to rest");
        Abandoned {
            kept,
            destroyed,
            built,
            state_of_the_destroyed,
            blobs_of_the_destroyed,
            memory_of_the_destroyed,
        }
    }

    /// A destroy that is abandoned while its release makes another mob's
    /// entry leaves that entry made: the table holds it, and a request that
    /// names the mob resolves it.
    #[tokio::test]
    async fn an_abandoned_destroy_leaves_the_entry_it_was_making_made() {
        let temp = tempfile::tempdir().expect("tempdir");
        let abandoned = a_destroy_dropped_in_its_release(&temp).await;
        let table = Arc::clone(abandoned.kept.host.other_mobs());
        assert!(
            table.entry_in_tests(&abandoned.built).is_some(),
            "the table holds the entry of the mob the abandoned destroy's release was making"
        );
        assert!(
            abandoned
                .kept
                .host
                .resolve_mob(Some(&abandoned.built))
                .await
                .is_ok(),
            "a request that names that mob resolves it"
        );
        assert!(
            table.entry_in_tests(&abandoned.destroyed).is_none(),
            "the destroyed mob's entry went"
        );
        shut_down(&abandoned.kept.host, &[&abandoned.built]).await;
    }

    /// A destroy that is abandoned while the host releases what it kept
    /// for the mob has released the mob's memory all the same, and its
    /// topology state file where the mob has a store file: the mob of this
    /// launch has none, so that half is not read here. A repeat of the
    /// destroy finds no mob of the host under the id and releases nothing:
    /// what stands under the id after the first release stays.
    #[tokio::test]
    async fn an_abandoned_destroy_has_released_what_the_host_kept() {
        let temp = tempfile::tempdir().expect("tempdir");
        let abandoned = a_destroy_dropped_in_its_release(&temp).await;
        if let Some(state) = &abandoned.state_of_the_destroyed {
            assert!(
                !state.exists(),
                "the destroyed mob's topology state file is gone"
            );
        }
        assert!(
            !abandoned.memory_of_the_destroyed.exists(),
            "the destroyed mob's memory directory is gone"
        );

        // What stands under the id from here on is not the destroyed mob's.
        std::fs::create_dir_all(&abandoned.memory_of_the_destroyed)
            .expect("a directory under the destroyed mob's id");
        if let Some(state) = &abandoned.state_of_the_destroyed {
            std::fs::write(state, b"{}").expect("a file under the destroyed mob's store name");
        }
        let repeated = handle_mob_hosting_method(
            &abandoned.kept.host.mob_resolver(),
            MobRefusalDoor::Host,
            MOBS_DESTROY,
            &serde_json::json!({ "mob_id": abandoned.destroyed.as_str() }),
        )
        .await;
        assert!(
            repeated.is_err(),
            "a repeat of the destroy finds no mob of the host under the id"
        );
        assert!(
            abandoned.memory_of_the_destroyed.exists(),
            "the repeat releases no memory"
        );
        if let Some(state) = &abandoned.state_of_the_destroyed {
            assert!(state.exists(), "the repeat removes no topology state");
        }
        shut_down(&abandoned.kept.host, &[&abandoned.built]).await;
    }

    /// A destroy that is abandoned while the host releases what it kept
    /// for the mob has released the stores that go with the mob, in the
    /// mob's own directory, all the same.
    #[tokio::test]
    async fn an_abandoned_destroy_has_released_the_stores_that_go_with_the_mob() {
        let temp = tempfile::tempdir().expect("tempdir");
        let abandoned = a_destroy_dropped_in_its_release(&temp).await;
        assert!(
            !abandoned.blobs_of_the_destroyed.exists(),
            "the destroyed mob's blob store is gone"
        );
        shut_down(&abandoned.kept.host, &[&abandoned.built]).await;
    }
}
