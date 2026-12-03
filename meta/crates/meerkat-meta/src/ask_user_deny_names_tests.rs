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
use meerkat_core::alert_user::ALERT_USER_TOOL;
use meerkat_core::ops::DeclaredToolRestriction;
use meerkat_core::service::{
    CreateSessionRequest, DeferredPromptPolicy, InitialTurnPolicy, SessionBuildOptions,
};
use meerkat_core::{
    AgentToolDispatcher, ToolCallView, ToolDef, ToolDispatchOutcome, ToolError,
    ToolVocabularySource,
};
use serde_json::json;

use super::{ASK_USER_TOOL, AskUserSlot, STOCK_MEMBER_TOOLS};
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
/// declared restriction and its host tools, with `mounted` beside them when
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
        meerkat::BuildAgentError::Config(format!("no directory for the row's sessions: {error}"))
    })?;
    meerkat::AgentFactory::new(sessions.path().join("sessions"))
        .build_agent(
            meerkat::AgentBuildConfig {
                llm_client_override: Some(Arc::new(meerkat_client::TestClient::default())),
                host_tools,
                declared_tool_restriction: build.declared_tool_restriction,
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
/// identity tools, beside the stock tools (`ask_user` and `alert_user`), as
/// names of its host tools, and no other name.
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
/// the names the host declares are the stock tools' and the identity tools'
/// and no more.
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
        // Each stock tool is offered unless the profile denies it by name,
        // and a deny of one leaves the other offered.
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
