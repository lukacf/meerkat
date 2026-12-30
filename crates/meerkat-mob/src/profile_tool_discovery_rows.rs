//! A mob profile's `tools.discovery` sub-table, through the member build and
//! the real agent factory: what the model of a member is sent with its
//! requests.
//!
//! `mode = "inline"` sends every tool with every request and mounts no
//! catalog control tool; `inline = [...]` keeps the named tools in every
//! request while the rest of the tools that may wait stay behind the deferred
//! tool catalog. The sub-table changes how a tool is offered and nothing
//! about who may use it, and a profile without it changes nothing.

use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use meerkat_client::{LlmClient, LlmEvent, LlmRequest};
use meerkat_core::types::{ToolCallView, ToolDef, ToolProvenance, ToolResult, ToolSourceKind};
use meerkat_core::{
    AgentToolDispatcher, Message, ToolCatalogCapabilities, ToolCatalogEntry, ToolDispatchOutcome,
    ToolError,
};

use crate::build::{BuildAgentConfigParams, build_agent_config};
use crate::definition::MobDefinition;
use crate::ids::{AgentIdentity, ProfileName};
use crate::profile::Profile;

/// How many definitions this module has made in this process.
static DEFINITIONS: AtomicUsize = AtomicUsize::new(0);

/// A mob id that no other definition of this module has: each member a row
/// builds through the factory then has a comms name of its own.
fn own_mob_id() -> String {
    format!("order-desk-{}", DEFINITIONS.fetch_add(1, Ordering::Relaxed))
}

/// A one-profile definition, in a mob of its own, whose `worker` tools table
/// holds the lines `tools` and whose `tools.discovery` sub-table holds the
/// lines `discovery` (no sub-table when empty).
fn definition(tools: &str, discovery: &str) -> MobDefinition {
    definition_in(&own_mob_id(), tools, discovery)
}

/// The same definition in the mob `mob`: two of them are one mob's definition
/// before and after a change of its `worker` profile.
fn definition_in(mob: &str, tools: &str, discovery: &str) -> MobDefinition {
    let sub_table = if discovery.is_empty() {
        String::new()
    } else {
        format!("\n[profiles.worker.tools.discovery]\n{discovery}\n")
    };
    let toml = format!(
        "[mob]\nid = \"{mob}\"\n\n[profiles.worker]\nmodel = \"claude-sonnet-4-5\"\n\n\
         [profiles.worker.tools]\ncomms = true\n{tools}\n{sub_table}"
    );
    MobDefinition::from_toml(&toml).expect("the definition parses")
}

fn worker(definition: &MobDefinition) -> &Profile {
    definition.profiles[&ProfileName::from("worker")]
        .as_inline()
        .expect("an inline profile")
}

/// The three tools a host hands the member's build. Each may wait behind
/// the deferred catalog.
const LOOKUP: &str = "orders_lookup";
const LOOKUP_DESCRIPTION: &str = "Look up an order by its number";
const REFUND: &str = "orders_refund";
const STOCK: &str = "stock_count";
const DEFERRABLE: [&str; 3] = [LOOKUP, REFUND, STOCK];
/// The deferred catalog's two control tools.
const CONTROL: [&str; 2] = ["tool_catalog_load", "tool_catalog_search"];
/// The member's one tool that never waits.
const STATUS: &str = "desk_status";

/// Tools a host hands the member's build, with an exact catalog. Those of
/// [`HostTools::deferrable`] are each declared as a tool that may wait behind the
/// deferred catalog; the one of [`HostTools::base`] never waits.
struct HostTools {
    tools: Arc<[Arc<ToolDef>]>,
    may_wait: bool,
}

impl HostTools {
    fn source() -> ToolProvenance {
        ToolProvenance {
            kind: ToolSourceKind::Callback,
            source_id: "order-desk-host".into(),
            artifact: None,
        }
    }

    fn tool(name: &str, description: &str) -> Arc<ToolDef> {
        let mut tool = ToolDef::new(name, description, serde_json::json!({"type": "object"}));
        tool.provenance = Some(Self::source());
        Arc::new(tool)
    }

    /// The three tools that may wait.
    fn deferrable() -> Arc<dyn AgentToolDispatcher> {
        Arc::new(Self {
            tools: vec![
                Self::tool(LOOKUP, LOOKUP_DESCRIPTION),
                Self::tool(REFUND, "Refund an order"),
                Self::tool(STOCK, "Count the stock of an item"),
            ]
            .into(),
            may_wait: true,
        })
    }

    /// The one tool that never waits, as the member's external tools. They
    /// are the base of the build's tools, and a base with an exact catalog
    /// is what lets the host's other tools wait: a build with no tool family
    /// and no external tool has an empty base, which reports no exact
    /// catalog, and nothing of such a build waits.
    fn base() -> Arc<dyn AgentToolDispatcher> {
        Arc::new(Self {
            tools: vec![Self::tool(STATUS, "Say whether the desk is open")].into(),
            may_wait: false,
        })
    }
}

#[async_trait]
impl AgentToolDispatcher for HostTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::clone(&self.tools)
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        self.tools
            .iter()
            .map(|tool| {
                if self.may_wait {
                    ToolCatalogEntry::session_deferred(Arc::clone(tool), true, Self::source())
                } else {
                    ToolCatalogEntry::session_inline(Arc::clone(tool), true)
                }
            })
            .collect::<Vec<_>>()
            .into()
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Ok(ToolDispatchOutcome::sync_result(ToolResult::new(
            call.id.to_string(),
            "done".to_string(),
            false,
        )))
    }
}

/// One scripted tool call: its id, the tool and its arguments.
type Call = (&'static str, &'static str, serde_json::Value);

/// A scripted model. Each response takes the next step of the script and
/// makes its tool calls; once the script is used up it answers `done`. It
/// records the tool definitions of every request it is sent.
struct ScriptedModel {
    script: Mutex<VecDeque<Vec<Call>>>,
    seen: Mutex<Vec<Vec<Arc<ToolDef>>>>,
}

impl ScriptedModel {
    fn new(script: Vec<Vec<Call>>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
            seen: Mutex::default(),
        })
    }

    /// The tool definitions of each request so far.
    fn requests(&self) -> Vec<Vec<Arc<ToolDef>>> {
        self.seen.lock().expect("capture lock").clone()
    }
}

#[async_trait]
impl LlmClient for ScriptedModel {
    fn project_replay_messages(
        &self,
        messages: &[Message],
    ) -> Result<Vec<Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, meerkat_client::LlmError>> + Send + 'a>>
    {
        self.seen
            .lock()
            .expect("capture lock")
            .push(request.tools.clone());
        let calls = self
            .script
            .lock()
            .expect("script lock")
            .pop_front()
            .unwrap_or_default();
        let mut events = Vec::new();
        let stop_reason = if calls.is_empty() {
            events.push(LlmEvent::TextDelta {
                delta: "done".into(),
                meta: None,
            });
            meerkat_core::StopReason::EndTurn
        } else {
            for (id, name, args) in calls {
                events.push(LlmEvent::ToolCallComplete {
                    id: id.into(),
                    name: name.into(),
                    args,
                    meta: None,
                });
            }
            meerkat_core::StopReason::ToolUse
        };
        events.push(LlmEvent::UsageUpdate {
            usage: meerkat_core::TurnUsage::host_declared(
                meerkat_core::Provider::Anthropic,
                &request.model,
                meerkat_core::Usage::default(),
            ),
        });
        events.push(LlmEvent::Done {
            outcome: meerkat::LlmDoneOutcome::success(stop_reason),
        });
        Box::pin(futures::stream::iter(events.into_iter().map(Ok)))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Anthropic
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

/// A `worker` member of `definition`, built by the member build and the real
/// factory, whose host hands its build the three deferrable tools as its
/// own, and what its model was sent.
struct Member {
    agent: meerkat::DynAgent,
    model: Arc<ScriptedModel>,
    _root: tempfile::TempDir,
}

impl Member {
    /// A member over the base with an exact catalog (one external tool that
    /// never waits), built from what the mob's member build made.
    async fn of(
        definition: &MobDefinition,
        tool_access_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
        script: Vec<Vec<Call>>,
    ) -> Self {
        Self::built(
            definition,
            tool_access_policy,
            script,
            Some(HostTools::base()),
            |_| {},
        )
        .await
    }

    /// A member whose build is handed `base` as its external tools (with
    /// none, and no tool family on, the build starts from the empty
    /// dispatcher) and is rewritten by `rewrite` after the mob's member
    /// build has made it and before the factory is handed it, as a host's
    /// session hook rewrites a build.
    async fn built(
        definition: &MobDefinition,
        tool_access_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
        script: Vec<Vec<Call>>,
        base: Option<Arc<dyn AgentToolDispatcher>>,
        rewrite: impl FnOnce(&mut meerkat::AgentBuildConfig),
    ) -> Self {
        let root = tempfile::tempdir().expect("a factory root");
        let model = ScriptedModel::new(script);
        let mut build = build_agent_config(BuildAgentConfigParams {
            mob_id: &definition.id,
            profile_name: &ProfileName::from("worker"),
            agent_identity: &AgentIdentity::from("worker-1"),
            profile: worker(definition),
            definition,
            realm_profile_store: None,
            external_tools: base,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("the member's build config");
        build.llm_client_override = Some(model.clone());
        build.host_tools = Some(HostTools::deferrable());
        rewrite(&mut build);
        let agent = meerkat::AgentFactory::new(root.path().join("sessions"))
            .builtins(false)
            .build_agent(build, &meerkat_core::Config::default())
            .await
            .expect("the member builds");
        Self {
            agent,
            model,
            _root: root,
        }
    }

    async fn turn(&mut self) {
        let result = self
            .agent
            .run("inspect tools".to_string().into())
            .await
            .expect("the member runs a turn");
        assert_eq!(result.text, "done");
    }

    /// A turn of a member built on a runtime registration: its run is
    /// stamped as the runtime stamps the run of a content turn.
    async fn turn_on_registration(&mut self) {
        self.agent.set_runtime_execution_kind(Some(
            meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
        ));
        self.turn().await;
    }

    /// The text of the tool result the scripted call `id` was given.
    fn result_of(&self, id: &str) -> String {
        self.agent
            .session()
            .messages()
            .iter()
            .find_map(|message| match message {
                Message::ToolResults { results, .. } => {
                    results.iter().find(|result| result.tool_use_id == id)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("a tool result for {id}"))
            .text_content()
    }
}

/// The tool definitions of the requests of two turns of a `worker` member
/// whose tools table and discovery sub-table hold `tools` and `discovery`,
/// and whose spawn carries `tool_access_policy`.
async fn requests_of(
    tools: &str,
    discovery: &str,
    tool_access_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
) -> Vec<Vec<Arc<ToolDef>>> {
    let mut member = Member::of(
        &definition(tools, discovery),
        tool_access_policy,
        Vec::new(),
    )
    .await;
    member.turn().await;
    member.turn().await;
    let requests = member.model.requests();
    assert_eq!(requests.len(), 2, "one request a turn");
    for request in &requests {
        assert_eq!(
            sent(request, &[STATUS]),
            names(&[STATUS]),
            "`{discovery}`: the tool that never waits is in every request"
        );
    }
    requests
}

/// The names among `wanted` that `request` carries, in the order of `wanted`.
fn sent(request: &[Arc<ToolDef>], wanted: &[&str]) -> Vec<String> {
    wanted
        .iter()
        .filter(|name| request.iter().any(|tool| tool.name == **name))
        .map(|name| (*name).to_string())
        .collect()
}

fn names(wanted: &[&str]) -> Vec<String> {
    wanted.iter().map(|name| (*name).to_string()).collect()
}

fn pin(name: &str) -> String {
    format!("inline = [\"{name}\"]")
}

/// CONTROL. A member of a profile without the sub-table is sent what it was
/// sent: its tools that may wait all wait, and its requests carry the two
/// control tools and none of the three. Mode `deferred` alone states the
/// same for a member whose tools all come with exact catalogs.
#[tokio::test]
async fn a_profile_without_the_sub_table_or_with_mode_deferred_alone_changes_nothing() {
    for discovery in ["", "mode = \"deferred\""] {
        for request in requests_of("", discovery, None).await {
            assert_eq!(
                (sent(&request, &DEFERRABLE), sent(&request, &CONTROL)),
                (Vec::<String>::new(), names(&CONTROL)),
                "`{discovery}`: no deferrable tool, and the two control tools"
            );
        }
    }
}

/// The check on what the model is sent: a pinned tool is in every request,
/// with the definition its source declared, and the tools the profile does
/// not pin still wait behind the catalog, whose control tools the requests
/// carry. Mode `deferred` beside the pin changes nothing here.
#[tokio::test]
async fn a_pinned_tool_is_sent_with_every_request_while_the_rest_waits() {
    for mode in ["", "mode = \"deferred\"\n"] {
        let discovery = format!("{mode}{}", pin(LOOKUP));
        for request in requests_of("", &discovery, None).await {
            assert_eq!(
                (sent(&request, &DEFERRABLE), sent(&request, &CONTROL)),
                (names(&[LOOKUP]), names(&CONTROL)),
                "`{discovery}`: the pinned tool and the two control tools, and no other \
                 deferrable tool"
            );
            let pinned = request
                .iter()
                .find(|tool| tool.name == LOOKUP)
                .expect("the pinned tool's definition");
            assert_eq!(pinned.description, LOOKUP_DESCRIPTION);
            assert_eq!(pinned.input_schema, serde_json::json!({"type": "object"}));
        }
    }
}

/// A profile that pins every tool that could wait leaves nothing behind the
/// catalog: the member is sent all three and no control tool.
#[tokio::test]
async fn a_profile_that_pins_every_deferrable_tool_gets_no_control_tool() {
    let discovery = format!("inline = [\"{LOOKUP}\", \"{REFUND}\", \"{STOCK}\"]");
    for request in requests_of("", &discovery, None).await {
        assert_eq!(
            (sent(&request, &DEFERRABLE), sent(&request, &CONTROL)),
            (names(&DEFERRABLE), Vec::<String>::new()),
            "every deferrable tool inline, and no control tool"
        );
    }
}

/// Mode `inline`: nothing waits. Every request carries all three tools and
/// no control tool, with or without pinned names beside the mode.
#[tokio::test]
async fn mode_inline_sends_every_tool_with_every_request_and_mounts_no_control_tool() {
    for pins in [String::new(), format!("\n{}", pin(LOOKUP))] {
        let discovery = format!("mode = \"inline\"{pins}");
        for request in requests_of("", &discovery, None).await {
            assert_eq!(
                (sent(&request, &DEFERRABLE), sent(&request, &CONTROL)),
                (names(&DEFERRABLE), Vec::<String>::new()),
                "`{discovery}`: every tool, and no control tool"
            );
        }
    }
}

/// CONTROL. The sub-table grants nothing: a tool the member's spawn policy
/// denies is in no request, whether the profile pins it, keeps every tool
/// inline, or says nothing.
#[tokio::test]
async fn a_tool_the_spawn_policy_denies_is_offered_under_no_choice() {
    let denied = || {
        Some(meerkat_core::ops::ToolAccessPolicy::DenyList(
            [LOOKUP].into_iter().collect(),
        ))
    };
    for discovery in [String::new(), pin(LOOKUP), "mode = \"inline\"".to_string()] {
        for request in requests_of("", &discovery, denied()).await {
            assert_eq!(
                sent(&request, &[LOOKUP]),
                Vec::<String>::new(),
                "`{discovery}`: the denied tool is not offered"
            );
        }
    }
}

/// Mode `inline` over a profile that denies one of the tools: the other two
/// are in every request and the denied one is in none.
#[tokio::test]
async fn mode_inline_sends_what_the_profile_allows_and_nothing_it_denies() {
    for request in requests_of(&format!("deny = [\"{REFUND}\"]"), "mode = \"inline\"", None).await {
        assert_eq!(
            (sent(&request, &DEFERRABLE), sent(&request, &CONTROL)),
            (names(&[LOOKUP, STOCK]), Vec::<String>::new()),
            "the two tools the profile allows, and no control tool"
        );
    }
}

/// The build the factory is handed is the one whose choice counts. A host
/// that rewrites a member's build after the mob has made it (a session hook
/// that sets the choice to mode `inline` and switches the mob tools off for
/// that session) gets what the final build says: every tool with every
/// request and no control tool, although the role's profile asked for the
/// deferred catalog and the member's tools all come with exact catalogs and
/// are enough to wait.
#[tokio::test]
async fn a_final_build_that_says_inline_sends_every_tool_whatever_the_profile_asked() {
    let asked_for_deferral = definition("", "mode = \"deferred\"");
    assert!(
        worker(&asked_for_deferral)
            .tools
            .discovery
            .to_build()
            .asks_for_deferral()
    );
    let mut member = Member::built(
        &asked_for_deferral,
        None,
        Vec::new(),
        Some(HostTools::base()),
        |build| {
            assert!(
                build.tool_discovery.asks_for_deferral(),
                "the mob's member build carried the profile's choice"
            );
            build.tool_discovery = meerkat_core::ToolDiscovery::with_mode(Some(
                meerkat_core::ToolDiscoveryMode::Inline,
            ));
            build.override_mob = meerkat_core::ToolCategoryOverride::Disable;
        },
    )
    .await;
    member.turn().await;
    member.turn().await;
    let requests = member.model.requests();
    assert_eq!(requests.len(), 2, "one request a turn");
    for request in &requests {
        assert_eq!(
            (sent(request, &DEFERRABLE), sent(request, &CONTROL)),
            (names(&DEFERRABLE), Vec::<String>::new()),
            "every tool, and no control tool"
        );
        assert_eq!(sent(request, &[STATUS]), names(&[STATUS]));
    }
}

/// A member whose build has no tool family and no external tool starts from
/// an empty base. A host's own tools beside it wait when the profile asks
/// for the deferred catalog; with no choice the member is sent what it is
/// sent without the key: every tool with every request and no control tool.
#[tokio::test]
async fn a_hosts_tools_over_an_empty_base_wait_only_when_the_profile_asks() {
    for (discovery, expected) in [
        ("", (names(&DEFERRABLE), Vec::<String>::new())),
        (
            "mode = \"deferred\"",
            (Vec::<String>::new(), names(&CONTROL)),
        ),
    ] {
        let mut member =
            Member::built(&definition("", discovery), None, Vec::new(), None, |_| {}).await;
        member.turn().await;
        member.turn().await;
        let requests = member.model.requests();
        assert_eq!(requests.len(), 2, "one request a turn");
        for request in &requests {
            assert_eq!(
                (sent(request, &DEFERRABLE), sent(request, &CONTROL)),
                expected,
                "`{discovery}`: what a member with only a host's tools is sent"
            );
            assert_eq!(
                sent(request, &[STATUS]),
                Vec::<String>::new(),
                "`{discovery}`: the member has no external tool"
            );
        }
    }
}

/// CONTROL. A pin that names no tool of the member pins nothing and changes
/// nothing.
#[tokio::test]
async fn a_pin_that_names_no_tool_of_the_member_changes_nothing() {
    for request in requests_of("", &pin("no_such_tool"), None).await {
        assert_eq!(
            (sent(&request, &DEFERRABLE), sent(&request, &CONTROL)),
            (Vec::<String>::new(), names(&CONTROL)),
            "no deferrable tool, and the two control tools"
        );
    }
}

/// CONTROL. Discovery grants no access through the profile either: a name on
/// the profile's deny list is in no request, a search does not answer it and
/// a load of it is refused, with the profile opted into discovery or not.
#[tokio::test]
async fn a_name_on_the_profiles_deny_list_is_absent_from_the_request_the_search_and_the_load() {
    for discovery in ["", "mode = \"deferred\""] {
        let mut member = Member::of(
            &definition(&format!("deny = [\"{REFUND}\"]"), discovery),
            None,
            vec![
                vec![("search-all", "tool_catalog_search", serde_json::json!({}))],
                vec![(
                    "load-denied",
                    "tool_catalog_load",
                    serde_json::json!({ "names": [REFUND] }),
                )],
            ],
        )
        .await;
        member.turn().await;

        let requests = member.model.requests();
        assert_eq!(
            requests.len(),
            3,
            "`{discovery}`: two tool rounds, then the end"
        );
        for request in &requests {
            assert_eq!(
                (sent(request, &DEFERRABLE), sent(request, &CONTROL)),
                (Vec::<String>::new(), names(&CONTROL)),
                "`{discovery}`: no request carries the denied tool, or one that was not loaded"
            );
        }

        let search_text = member.result_of("search-all");
        let search: serde_json::Value =
            serde_json::from_str(&search_text).expect("the search answers JSON");
        let mut found = search["results"]
            .as_array()
            .expect("the search's rows")
            .iter()
            .map(|row| row["name"].as_str().expect("a row's name").to_string())
            .collect::<Vec<_>>();
        found.sort();
        assert_eq!(
            found,
            names(&[LOOKUP, STOCK]),
            "`{discovery}`: a search answers the tools the profile allows: {search_text}"
        );
        assert_eq!(search["total_matches"], 2, "{search_text}");
        assert!(
            !search_text.contains(REFUND),
            "`{discovery}`: the denied tool is not named: {search_text}"
        );

        let load_text = member.result_of("load-denied");
        let load: serde_json::Value =
            serde_json::from_str(&load_text).expect("the load answers JSON");
        assert_eq!(
            load["resolutions"],
            serde_json::json!([
                {"name": REFUND, "accepted": false, "rejected_reason": "not_filterable"}
            ]),
            "`{discovery}`: a load of the denied tool is refused: {load_text}"
        );
        assert_eq!(load["accepted_names"], serde_json::json!([]), "{load_text}");
    }
}

/// A `worker` member is built on a runtime registration under a profile that
/// leaves its tools to wait, loads `orders_lookup` from the catalog and is
/// sent it. Its agent then ends and the registration stays, as a recovery
/// path leaves one. The member is built again in the same process on that
/// registration, from the same session, under a profile whose discovery
/// sub-table now holds `now`. The new build must not be refused, the tool the
/// member loaded must be in its first request, and the registration must
/// still hold the load.
///
/// The rows run the agent themselves, with no runtime loop to record the end
/// of its run, so the registration is still in its Running phase at the
/// second build. The phase does not decide the outcome: the catalog
/// replacements carry one guard list for every phase.
async fn a_member_is_built_again_on_its_registration(now: &str) {
    let mob = own_mob_id();
    let machine = meerkat_runtime::MeerkatMachine::ephemeral();
    let session = meerkat_core::Session::new();
    let bindings = machine
        .prepare_bindings(session.id().clone())
        .await
        .expect("the session's runtime registration");
    let on_registration = |session: meerkat_core::Session| {
        let bindings = bindings.clone();
        move |build: &mut meerkat::AgentBuildConfig| {
            build.resume_session = Some(session);
            build.runtime_build_mode = meerkat_core::RuntimeBuildMode::SessionOwned(bindings);
        }
    };
    let loaded = || {
        bindings
            .tool_visibility_owner()
            .visibility_state()
            .expect("the registration's visibility state")
            .active_requested_deferred_names
    };

    let mut member = Member::built(
        &definition_in(&mob, "", "mode = \"deferred\""),
        None,
        vec![vec![(
            "load",
            "tool_catalog_load",
            serde_json::json!({ "names": [LOOKUP] }),
        )]],
        Some(HostTools::base()),
        on_registration(session),
    )
    .await;
    member.turn_on_registration().await;
    let earlier = member.model.requests();
    assert_eq!(earlier.len(), 2, "the round of the load, then the end");
    assert_eq!(
        (
            sent(&earlier[0], &DEFERRABLE),
            sent(&earlier[1], &DEFERRABLE)
        ),
        (Vec::<String>::new(), names(&[LOOKUP])),
        "the member is sent the tool from the boundary after its load"
    );
    let session = member.agent.session().clone();
    drop(member);
    assert!(loaded().contains(LOOKUP), "the registration holds the load");

    let mut rebuilt = Member::built(
        &definition_in(&mob, "", now),
        None,
        Vec::new(),
        Some(HostTools::base()),
        on_registration(session),
    )
    .await;
    rebuilt.turn_on_registration().await;
    let requests = rebuilt.model.requests();
    assert_eq!(requests.len(), 1, "`{now}`: one request");
    assert_eq!(
        sent(&requests[0], &[LOOKUP]),
        names(&[LOOKUP]),
        "`{now}`: the tool the member loaded is in the first request of its new build"
    );
    assert!(
        loaded().contains(LOOKUP),
        "`{now}`: the registration still holds the load"
    );
}

/// CONTROL. A member built again on its registration under the profile it
/// had keeps the tool it loaded.
#[tokio::test]
async fn a_member_built_again_on_a_kept_registration_keeps_a_loaded_tool_that_still_waits() {
    a_member_is_built_again_on_its_registration("mode = \"deferred\"").await;
}

/// A member built again on its registration under `mode = "inline"` is not
/// refused for the tool it loaded: no tool of the new build waits, and the
/// tool is sent with every request.
#[tokio::test]
async fn a_member_built_again_on_a_kept_registration_under_mode_inline_keeps_a_loaded_tool() {
    a_member_is_built_again_on_its_registration("mode = \"inline\"").await;
}

/// A member built again on its registration under a pin of the tool it loaded
/// is not refused either: the tool no longer waits, and the rest still does.
#[tokio::test]
async fn a_member_built_again_on_a_kept_registration_under_a_pin_keeps_a_loaded_tool() {
    a_member_is_built_again_on_its_registration(&pin(LOOKUP)).await;
}
