//! What a store-owned agent's own tool choice does not reach: the members
//! built from it or beside it. An agent's row may switch a tool family on
//! for that one agent, or add single tools, whatever its profile gives;
//! each build of the agent's own member takes it from the row. A helper
//! the agent delegates to, a fork of the agent and a temporary-council
//! branch of the agent are other members: each is built with what its own
//! profile gives. A helper's ceiling is its parent's visible tools without
//! the ones the parent has by its row alone.
//!
//! End to end over the production session service with the real agent mob
//! tools. One mob holds two store-owned agents of one profile: `chosen`,
//! whose row holds a tool choice (the shell family switched on, or one
//! built-in tool added), and `plain`, whose row holds no choice. Each row builds the same descendant of both and reads the tools
//! each one's model is offered on its first request. An agent delegates
//! and forks in its own model turn; the council is convened on its
//! convener's agent tool surface. Only the LLM is scripted.
//!
//! Each row has a twin: the same scene, with the tools the choice gives
//! added to the descendant's by the fixture, as a build that took its
//! parent's choice would be offered. The guard passes the descendant as it
//! is built and reports its twin.
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use meerkat_client::LlmRequest;
use meerkat_core::agent::AgentToolDispatcher;
use meerkat_core::types::ToolCallView;
use meerkat_core::{ContentInput, HandlingMode, Message};
use meerkat_mob::{
    AgentIdentity, BoundedResultSpec, CreatedIdentityRequest, CreatedIdentitySpec,
    IdentityChangeConsentInput, IdentityChangeOutcome, IdentityChangeRequesterInput,
    IdentityOperation, IdentityPolicyOutcome, IdentityToolChoiceGate, IdentityToolFamily,
    IdentityToolOverrides, IdentityToolSwitch, MobDefinition, MobId, MobRuntimeMode,
    MobSessionService, ProfileBinding, ProfileName, StoreOwnedIdentityCreate,
    StoreOwnedIdentityUpdate, WorkOrigin, WorkSpec,
};
use meerkat_mob_mcp::{AgentMobToolSurface, MobMcpState};
use support::{ScriptedCouncilClient, ScriptedTurn, last_user_text, participant_profile};

/// The agents' profile: the agent mob tools, and no shell family.
const AGENT: &str = "agent";
/// A profile with the shell family on, so the definition offers the family
/// and a row may switch it on.
const OPERATOR: &str = "operator";

/// The agent whose row holds the tool choice.
const CHOSEN: &str = "chosen";

/// The built-in tool a row adds by itself in the single tool's rows.
const ADDED_TOOL: &str = "datetime";

/// A row's choice of the whole shell family.
fn the_shell_family() -> IdentityToolOverrides {
    IdentityToolOverrides::from_families([(IdentityToolFamily::Shell, IdentityToolSwitch::Enable)])
}

/// A row's choice of one built-in tool, added by itself: the agents'
/// profile has the built-in tools off.
fn one_builtin_tool() -> IdentityToolOverrides {
    IdentityToolOverrides::default().with_tools([ADDED_TOOL])
}
/// The agent of the same profile whose row holds no choice.
const PLAIN: &str = "plain";
/// The agent that convenes the council of the two.
const CONVENER: &str = "convener";

/// An agent's own turn: `AGENT-TURN-4D <name> <act>`.
const AGENT_TURN: &str = "AGENT-TURN-4D";
/// The task of the helper an agent delegates to, followed by the agent.
const HELPER_TASK: &str = "HELPER-TASK-4D-OF-";
/// The task of an agent's fork, followed by the agent.
const FORK_TASK: &str = "FORK-TASK-4D-OF-";
/// The id of the one call an agent's turn makes.
const ACT: &str = "call-act";
/// The id of the call that creates the mob an agent's turn spawns into.
const CREATE: &str = "call-create";
/// The kind a spawn's refusal carries when its tool ceiling is not known.
const CEILING_NOT_KNOWN: &str = "spawn_tool_ceiling_not_known";

/// What a row does right before one agent's turn makes its one call: the
/// agent's name and the step, run once.
type BeforeTheAct = Arc<Mutex<Option<(String, Box<dyn FnOnce() + Send>)>>>;

/// The tools each session's model was offered on its first request, by who
/// it is: an agent by its name, a helper as `helper-of-<agent>`, a fork as
/// `fork-of-<agent>`, a council branch as `council-<role>`.
type Offered = Arc<Mutex<BTreeMap<String, BTreeSet<String>>>>;

/// The result of the call `id` in `messages`, once it is there.
fn result_of(messages: &[Message], id: &str) -> Option<String> {
    messages
        .iter()
        .filter_map(|message| match message {
            Message::ToolResults { results, .. } => Some(results),
            _ => None,
        })
        .flatten()
        .find(|result| result.tool_use_id == id)
        .map(meerkat_core::types::ToolResult::text_content)
}

/// What each agent's one call answered, by the agent's name.
type Answered = Arc<Mutex<BTreeMap<String, String>>>;

/// The one call of an agent's turn whose act is `act`.
fn act_of(agent: &str, act: &str) -> Option<ScriptedTurn> {
    let (name, args) = match act {
        // No `tooling`: the helper's tools are the call's default.
        "delegate" => (
            "delegate",
            serde_json::json!({
                "task": format!("{HELPER_TASK}{agent}"),
                "member_id": format!("helper-of-{agent}"),
                "result_label": "helper_result",
                "max_text_bytes": 4096,
            }),
        ),
        // An inline profile that names the family the choice gives.
        "delegate-profile" => (
            "delegate",
            serde_json::json!({
                "task": format!("{HELPER_TASK}{agent}"),
                "member_id": format!("helper-of-{agent}"),
                "result_label": "helper_result",
                "max_text_bytes": 4096,
                "tooling": {
                    "mode": "profile",
                    "source": {
                        "type": "inline",
                        "model": "claude-haiku-4-5-20251001",
                        "tools": {"comms": true, "shell": true},
                    },
                },
            }),
        ),
        "fork" => (
            "fork_off",
            serde_json::json!({
                "member_id": format!("fork-of-{agent}"),
                "task": format!("{FORK_TASK}{agent}"),
            }),
        ),
        _ => return None,
    };
    Some(ScriptedTurn::ToolCall {
        id: ACT.to_string(),
        name: name.to_string(),
        args,
    })
}

/// Every session shares one scripted client. Each request is told apart by
/// its last user message, and a council branch by its round prompt; the
/// tools of each session's first request are recorded. An agent's turn
/// makes its one call and then answers; every other turn answers. The act
/// `spawn-with-tooling` first creates a mob of the agent's own, named by
/// the turn's third word, and then makes its one call: a spawn into that
/// mob under the agent's own tools as the ceiling.
fn script(
    offered: Offered,
    answered: Answered,
    before_the_act: BeforeTheAct,
) -> impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static {
    move |request| {
        let last = last_user_text(request);
        let record = |who: String| {
            offered.lock().unwrap().entry(who).or_insert_with(|| {
                request
                    .tools
                    .iter()
                    .map(|tool| tool.name.to_string())
                    .collect()
            });
        };
        if let Some(at) = last.find(AGENT_TURN) {
            let mut words = last[at + AGENT_TURN.len()..].split_whitespace();
            let agent = words.next().unwrap_or_default().to_string();
            let act = words.next().unwrap_or_default();
            let own_mob = words.next().unwrap_or_default();
            record(agent.clone());
            if let Some(result) = result_of(&request.messages, ACT) {
                answered.lock().unwrap().insert(agent, result);
                return ScriptedTurn::Text("done".to_string());
            }
            let the_act = if act == "spawn-with-tooling" {
                match result_of(&request.messages, CREATE) {
                    None => {
                        return ScriptedTurn::ToolCall {
                            id: CREATE.to_string(),
                            name: "mob_create".to_string(),
                            args: serde_json::json!({"definition": {
                                "id": own_mob,
                                "profiles": {"worker": {
                                    "model": "claude-haiku-4-5-20251001",
                                    "tools": {"comms": true},
                                }},
                            }}),
                        };
                    }
                    Some(created) => {
                        answered
                            .lock()
                            .unwrap()
                            .insert(format!("{agent} created"), created);
                        Some(ScriptedTurn::ToolCall {
                            id: ACT.to_string(),
                            name: "mob_spawn_member".to_string(),
                            args: serde_json::json!({
                                "mob_id": own_mob,
                                "profile": "worker",
                                "member_id": format!("spawned-by-{agent}"),
                                "tooling": {"mode": "inherit_parent"},
                            }),
                        })
                    }
                }
            } else {
                act_of(&agent, act)
            };
            let Some(the_act) = the_act else {
                return ScriptedTurn::Text("done".to_string());
            };
            let step = {
                let mut before = before_the_act.lock().unwrap();
                match before.take() {
                    Some((of, step)) if of == agent => Some(step),
                    other => {
                        *before = other;
                        None
                    }
                }
            };
            if let Some(step) = step {
                step();
            }
            return the_act;
        }
        if let Some(at) = last.find(HELPER_TASK) {
            let agent = last[at + HELPER_TASK.len()..]
                .split_whitespace()
                .next()
                .unwrap_or_default();
            record(format!("helper-of-{agent}"));
        } else if let Some(at) = last.find(FORK_TASK) {
            let agent = last[at + FORK_TASK.len()..]
                .split_whitespace()
                .next()
                .unwrap_or_default();
            record(format!("fork-of-{agent}"));
        } else if let Some(role) = support::role_in_request(request) {
            record(format!("council-{role}"));
        }
        ScriptedTurn::Text("done".to_string())
    }
}

/// The scene's definition: the agents' profile mounts the agent mob tools
/// and leaves the shell family and the built-in tools off; the operator
/// profile is the agents' with the shell family on.
fn definition(mob_id: &MobId) -> MobDefinition {
    let mut agent = participant_profile("an agent");
    agent.tools.mob = true;
    // The rows drive each agent's own turn from outside the mob.
    agent.external_addressable = true;
    agent.runtime_mode = MobRuntimeMode::TurnDriven;
    assert!(!agent.tools.shell && !agent.tools.builtins && agent.tools.deny.is_empty());
    let mut operator = agent.clone();
    operator.tools.shell = true;
    let mut definition = MobDefinition::explicit(mob_id.clone());
    definition.profiles = BTreeMap::from([
        (
            ProfileName::from(AGENT),
            ProfileBinding::Inline(Box::new(agent)),
        ),
        (
            ProfileName::from(OPERATOR),
            ProfileBinding::Inline(Box::new(operator)),
        ),
    ]);
    definition
}

/// One mob with the three store-owned agents, over the production
/// composition.
struct Scene {
    state: Arc<MobMcpState>,
    mob_id: MobId,
    offered: Offered,
    answered: Answered,
    before_the_act: BeforeTheAct,
    temp: tempfile::TempDir,
}

impl Scene {
    /// The scene in which `chosen`'s row holds `choice`.
    async fn new(choice: IdentityToolOverrides) -> Self {
        Self::over(choice, false).await
    }

    /// [`Self::new`] on a host that keeps each mob in a store file of its
    /// own, so a row can leave an agent's stored row as another build
    /// would have written it.
    async fn on_stored_mobs(choice: IdentityToolOverrides) -> Self {
        Self::over(choice, true).await
    }

    async fn over(choice: IdentityToolOverrides, stored_mobs: bool) -> Self {
        let temp = tempfile::tempdir().expect("temp dir");
        let mob_id = MobId::from(format!("choice-{}", uuid::Uuid::new_v4().simple()));
        let offered = Offered::default();
        let answered = Answered::default();
        let before_the_act = BeforeTheAct::default();
        let client = Arc::new(ScriptedCouncilClient::new(script(
            Arc::clone(&offered),
            Arc::clone(&answered),
            Arc::clone(&before_the_act),
        )));
        let mob_root = stored_mobs.then(|| temp.path().join("mob-stores"));
        // A helper under the delegate call's default tooling is built with
        // every family open, the WorkGraph family among them: the host
        // gives it the namespace that family asks for.
        let state = support::agent_mob_tools_state(temp.path(), client, |state| {
            let state = state.with_workgraph_service(Some(meerkat::WorkGraphService::new(
                Arc::new(meerkat::MemoryWorkGraphStore::new()),
            )));
            match mob_root {
                Some(root) => state.with_persistent_storage_root(Some(root)),
                None => state,
            }
        });
        state
            .mob_create_definition(definition(&mob_id))
            .await
            .expect("create the mob");
        let handle = state.handle_for(&mob_id).await.expect("mob handle");
        let chosen = CreatedIdentitySpec::new(CHOSEN, AGENT).with_tool_overrides(choice);
        let operation = "create-the-agents";
        let create = StoreOwnedIdentityCreate::new(
            IdentityOperation::new(
                operation,
                meerkat_core::approval::decision::Sha256Digest::of(operation.as_bytes())
                    .as_str()
                    .to_string(),
            ),
            IdentityChangeRequesterInput::host("console"),
            [
                chosen,
                CreatedIdentitySpec::new(PLAIN, AGENT),
                CreatedIdentitySpec::new(CONVENER, AGENT),
            ]
            .into_iter()
            .map(CreatedIdentityRequest::new)
            .collect(),
        )
        // The rows store a choice: what is built of it is their subject.
        .with_tool_choice_gate(IdentityToolChoiceGate::opened_for_a_test_target());
        let created = handle
            .create_store_owned_identities(
                create,
                IdentityChangeConsentInput::Policy(IdentityPolicyOutcome::Allow),
            )
            .await
            .expect("the create runs");
        assert!(
            matches!(created.change, IdentityChangeOutcome::Committed { .. }),
            "the create committed: {created:?}"
        );
        for agent in [CHOSEN, PLAIN, CONVENER] {
            handle
                .ensure_member_live(&AgentIdentity::from(agent))
                .await
                .unwrap_or_else(|error| panic!("the build of {agent} failed: {error}"));
        }
        Self {
            state,
            mob_id,
            offered,
            answered,
            before_the_act,
            temp,
        }
    }

    /// Run `agent`'s own turn with `act` to its end.
    async fn turn(&self, agent: &str, act: &str) {
        let handle = self
            .state
            .handle_for(&self.mob_id)
            .await
            .expect("mob handle");
        let spec = BoundedResultSpec::new("turn", 4096).expect("bounded result spec");
        let work = handle
            .start_work_for_identity_bounded(
                AgentIdentity::from(agent),
                WorkSpec::new(
                    ContentInput::Text(format!("{AGENT_TURN} {agent} {act}")),
                    WorkOrigin::Internal,
                ),
                HandlingMode::Queue,
                spec.clone(),
            )
            .await
            .unwrap_or_else(|error| panic!("the turn of {agent} starts: {error}"));
        match tokio::time::timeout(Duration::from_mins(2), work.wait_bounded(spec)).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => panic!("the turn of {agent} failed: {error}"),
            Err(elapsed) => panic!("the turn of {agent} did not complete: {elapsed}"),
        }
    }

    /// The tools `agent`'s live session mounts now, as its last build left
    /// them.
    async fn mounted(&self, agent: &str) -> BTreeSet<String> {
        let handle = self
            .state
            .handle_for(&self.mob_id)
            .await
            .expect("mob handle");
        let session = handle
            .resolve_bridge_session_id(&AgentIdentity::from(agent))
            .await
            .unwrap_or_else(|| panic!("{agent} holds a session"));
        MobSessionService::live_visible_tool_defs(self.state.session_service().as_ref(), &session)
            .await
            .expect("read the live session's tools")
            .unwrap_or_else(|| panic!("the live session of {agent} reports its tools"))
            .into_iter()
            .map(|tool| tool.name.as_str().to_string())
            .collect()
    }

    /// `chosen`'s row hands `choice` back: its host updates the agent's
    /// spec to the one with no tool choice.
    async fn hand_back(&self, choice: IdentityToolOverrides) {
        let handle = self
            .state
            .handle_for(&self.mob_id)
            .await
            .expect("mob handle");
        let held = CreatedIdentitySpec::new(CHOSEN, AGENT).with_tool_overrides(choice);
        let operation = "hand-the-choice-back";
        let update = StoreOwnedIdentityUpdate::new(
            IdentityOperation::new(
                operation,
                meerkat_core::approval::decision::Sha256Digest::of(operation.as_bytes())
                    .as_str()
                    .to_string(),
            ),
            IdentityChangeRequesterInput::host("console"),
            CreatedIdentitySpec::new(CHOSEN, AGENT),
            held.spec_digest().expect("the digest of the agent's spec"),
        )
        .with_tool_choice_gate(IdentityToolChoiceGate::opened_for_a_test_target());
        let updated = handle
            .update_store_owned_identity(
                update,
                IdentityChangeConsentInput::Policy(IdentityPolicyOutcome::Allow),
            )
            .await
            .expect("the update runs");
        assert!(
            matches!(updated.change, IdentityChangeOutcome::Committed { .. }),
            "the update committed: {updated:?}"
        );
    }

    /// `agent`'s next build: its member is respawned on its own session
    /// and woken.
    async fn built_again(&self, agent: &str) {
        let handle = self
            .state
            .handle_for(&self.mob_id)
            .await
            .expect("mob handle");
        handle
            .respawn(AgentIdentity::from(agent), None)
            .await
            .unwrap_or_else(|error| panic!("the respawn of {agent} failed: {error}"));
        handle
            .ensure_member_live(&AgentIdentity::from(agent))
            .await
            .unwrap_or_else(|error| panic!("the next build of {agent} failed: {error}"));
    }

    /// Resolve only this scene's created mob. Never pick another database
    /// by guessing how a mob id is encoded in its filename.
    fn store_file(&self) -> std::path::PathBuf {
        let store = self
            .state
            .persistent_mob_store_path(&self.mob_id)
            .expect("the stored-mob scene has a persistent root")
            .canonicalize()
            .expect("the created mob has a store file");
        let root = self
            .temp
            .path()
            .join("mob-stores")
            .canonicalize()
            .expect("the fixture's mob store root exists");
        assert!(
            store.starts_with(root) && store.is_file(),
            "not this fixture's mob store"
        );
        store
    }

    /// Right before `agent`'s turn makes its one call, its stored row is
    /// left as one this build cannot read: the member is live and built,
    /// and what its row gives it is no longer known.
    fn row_unreadable_before_the_act_of(&self, agent: &str) {
        let store = self.store_file();
        let mob_id = self.mob_id.to_string();
        let identity = agent.to_string();
        *self.before_the_act.lock().unwrap() = Some((
            agent.to_string(),
            Box::new(move || {
                meerkat_mob::leave_identity_row_unreadable_for_test(&store, &mob_id, &identity)
                    .expect("leave the agent's row unreadable");
            }),
        ));
    }

    /// What `agent`'s one call answered.
    fn answer_of(&self, agent: &str) -> String {
        let answered = self.answered.lock().expect("the scripted answers");
        answered
            .get(agent)
            .cloned()
            .unwrap_or_else(|| panic!("the call of {agent} answered nothing: {answered:?}"))
    }

    /// Read the roster of the mob the scripted create was meant to establish.
    /// A failed create or lookup is not evidence that the spawn left it empty.
    async fn members_of(&self, mob_id: &MobId) -> BTreeSet<String> {
        self.state
            .handle_for(mob_id)
            .await
            .unwrap_or_else(|error| panic!("the created mob {mob_id} must be readable: {error}"))
            .list_members()
            .await
            .into_iter()
            .map(|member| member.agent_identity.to_string())
            .collect()
    }

    /// Whether a session known as `who` was built and ran: its model made
    /// a request.
    fn made_a_request(&self, who: &str) -> bool {
        self.offered.lock().unwrap().contains_key(who)
    }

    /// The convener convenes a council of the two agents, one round, on
    /// its own agent tool surface. A convener's authority is its host's to
    /// give: create scope, and manage scope over the mob whose members take
    /// part. The surface is bound to the convener's session the way the
    /// agent loop binds every dispatcher.
    async fn convene(&self) {
        let handle = self
            .state
            .handle_for(&self.mob_id)
            .await
            .expect("mob handle");
        let session = handle
            .resolve_bridge_session_id(&AgentIdentity::from(CONVENER))
            .await
            .expect("the convener holds a session");
        let authority =
            meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()
                .expect("generated authority");
        let authority = meerkat_runtime::mob_operator_authority::grant_manage_mob(
            &authority,
            self.mob_id.as_str(),
            handle.live_incarnation(),
        )
        .expect("manage scope over the mob");
        let surface: Arc<dyn AgentToolDispatcher> = Arc::new(AgentMobToolSurface::new(
            Arc::clone(&self.state),
            None,
            authority,
            "claude-sonnet-4-5".to_string(),
            session.clone(),
            None,
            None,
            None,
        ));
        let surface = surface
            .bind_ops_lifecycle(
                Arc::new(meerkat_runtime::ops_lifecycle::RuntimeOpsLifecycleRegistry::new()),
                session,
            )
            .expect("bind ops lifecycle")
            .into_dispatcher();
        let args = serde_json::json!({
            "topic": "Should we ship the migration this week?",
            "participants": [
                {"mob_id": self.mob_id.as_str(), "member_id": CHOSEN, "role": "of-chosen"},
                {"mob_id": self.mob_id.as_str(), "member_id": PLAIN, "role": "of-plain"},
            ],
            "max_rounds": 1,
            "timeout_seconds": 120,
        });
        let raw = serde_json::value::RawValue::from_string(args.to_string()).expect("arguments");
        let started = surface
            .dispatch(ToolCallView {
                id: "convene",
                name: "council",
                args: &raw,
            })
            .await
            .unwrap_or_else(|error| panic!("the council starts: {error}"));
        assert!(
            !started.result.is_error,
            "the council starts: {}",
            started.result.text_content()
        );
    }

    /// The tools `who`'s model was offered on its first request, waiting
    /// for a member that runs detached to make it.
    async fn offered(&self, who: &str) -> BTreeSet<String> {
        let deadline = tokio::time::Instant::now() + Duration::from_mins(2);
        loop {
            if let Some(tools) = self.offered.lock().unwrap().get(who) {
                return tools.clone();
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{who} made no request: {:?}; the agents' calls answered {:?}",
                self.offered.lock().unwrap().keys().collect::<Vec<_>>(),
                self.answered.lock().unwrap()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The tools the choice gives: what `chosen`'s model is offered and
    /// `plain`'s, of the same profile, is not. The scene's precondition is
    /// that the choice is in force for the agent that holds it: the tool
    /// `gives` among them, and nothing its sibling lacks otherwise.
    async fn choice(&self, gives: &str) -> BTreeSet<String> {
        let chosen = self.offered(CHOSEN).await;
        let plain = self.offered(PLAIN).await;
        assert!(
            plain.is_subset(&chosen) && !plain.contains(gives),
            "the agent with no choice is offered what its profile gives: {plain:?}; {chosen:?}"
        );
        let choice: BTreeSet<String> = chosen.difference(&plain).cloned().collect();
        assert!(
            choice.contains(gives),
            "the agent's own build takes its row's choice: {chosen:?}"
        );
        choice
    }

    async fn teardown(self) {
        let _ = self.state.mob_destroy(&self.mob_id).await;
    }
}

/// The guard: a descendant of an agent that holds a tool choice is built
/// without it. `descendant` is what its model is offered, `of_plain` what
/// the same descendant of the agent with no choice is offered (what the
/// descendant's own profile gives), and `choice` the tools the choice gives
/// the agent itself. It reports a descendant offered any tool of the
/// choice, and one whose tools differ from its profile's.
fn built_without_the_parents_choice(
    descendant: &BTreeSet<String>,
    of_plain: &BTreeSet<String>,
    choice: &BTreeSet<String>,
) -> Result<(), String> {
    let taken: Vec<&String> = descendant.intersection(choice).collect();
    if !taken.is_empty() {
        return Err(format!(
            "the descendant is offered {taken:?}, which only its parent's choice gives"
        ));
    }
    if descendant != of_plain {
        return Err(format!(
            "the descendant's tools are not its own profile's: {descendant:?}, not {of_plain:?}"
        ));
    }
    Ok(())
}

/// `descendant` with the tools of `choice` added: what a build that took
/// its parent's choice would be offered. The twins' one difference.
fn with_the_choice(descendant: &BTreeSet<String>, choice: &BTreeSet<String>) -> BTreeSet<String> {
    descendant.union(choice).cloned().collect()
}

/// What the guard reports of a twin under `choice`.
fn reported(choice: &BTreeSet<String>) -> Result<(), String> {
    Err(format!(
        "the descendant is offered {:?}, which only its parent's choice gives",
        choice.iter().collect::<Vec<_>>()
    ))
}

/// The scene, under the row's `choice` (which gives the tool `gives`),
/// after both agents built `act`'s descendant: the tools of the descendant
/// of `chosen`, of the descendant of `plain`, and of the choice.
async fn descendants_of_both(
    choice: IdentityToolOverrides,
    gives: &str,
    act: &str,
    kind: &str,
) -> (Scene, BTreeSet<String>, BTreeSet<String>, BTreeSet<String>) {
    let scene = Scene::new(choice).await;
    scene.turn(CHOSEN, act).await;
    scene.turn(PLAIN, act).await;
    let choice = scene.choice(gives).await;
    let of_chosen = scene.offered(&format!("{kind}-of-{CHOSEN}")).await;
    let of_plain = scene.offered(&format!("{kind}-of-{PLAIN}")).await;
    (scene, of_chosen, of_plain, choice)
}

/// The scene after the convener's council of both agents began its round:
/// the tools of the branch of `chosen`, of the branch of `plain`, and of
/// the choice.
async fn council_branches_of_both() -> (Scene, BTreeSet<String>, BTreeSet<String>, BTreeSet<String>)
{
    let scene = Scene::new(the_shell_family()).await;
    // Each agent's own turn: what its own build is offered.
    scene.turn(CHOSEN, "none").await;
    scene.turn(PLAIN, "none").await;
    let choice = scene.choice("shell").await;
    scene.convene().await;
    let of_chosen = scene.offered("council-of-chosen").await;
    let of_plain = scene.offered("council-of-plain").await;
    (scene, of_chosen, of_plain, choice)
}

/// Row: a helper an agent delegates to is built without the agent's tool
/// choice. Both agents delegate with the call's default tooling, under
/// which a helper is offered its parent's visible tools: the helper of the
/// agent whose row switches the shell family on is offered what the helper
/// of its sibling is, and no tool of the choice. The ceiling is what the
/// parent's profile gives: what the profile gives (the agent mob tools,
/// the comms tools) stays with both helpers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delegate_helper_is_built_without_its_parents_tool_choice() {
    let (scene, of_chosen, of_plain, choice) =
        descendants_of_both(the_shell_family(), "shell", "delegate", "helper").await;
    assert_eq!(
        built_without_the_parents_choice(&of_chosen, &of_plain, &choice),
        Ok(())
    );
    assert!(
        of_chosen.contains("send_message"),
        "the helper keeps what its parent's profile gives: {of_chosen:?}"
    );
    scene.teardown().await;
}

/// The twin of the helper's row: the same scene, the helper's tools with
/// the choice's added. The guard reports it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delegate_helper_that_takes_its_parents_tool_choice_is_reported() {
    let (scene, of_chosen, of_plain, choice) =
        descendants_of_both(the_shell_family(), "shell", "delegate", "helper").await;
    assert_eq!(
        built_without_the_parents_choice(&with_the_choice(&of_chosen, &choice), &of_plain, &choice),
        reported(&choice)
    );
    scene.teardown().await;
}

/// Row: a helper of an agent whose row adds one built-in tool by itself is
/// built without it. The agents' profile has the built-in tools off; the
/// agent's own model is offered the one added tool and no other of the
/// family. Both agents delegate with the call's default tooling: the
/// helper of the agent with the added tool is offered what the helper of
/// its sibling is, and not the added tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delegate_helper_is_built_without_a_single_tool_its_parent_added() {
    let (scene, of_chosen, of_plain, choice) =
        descendants_of_both(one_builtin_tool(), ADDED_TOOL, "delegate", "helper").await;
    assert_eq!(
        choice,
        BTreeSet::from([ADDED_TOOL.to_string()]),
        "the row adds the one tool to its agent, and no other of the family"
    );
    assert_eq!(
        built_without_the_parents_choice(&of_chosen, &of_plain, &choice),
        Ok(())
    );
    scene.teardown().await;
}

/// The twin of the single tool's row: the same scene, the helper's tools
/// with the added tool. The guard reports it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delegate_helper_that_takes_a_single_tool_its_parent_added_is_reported() {
    let (scene, of_chosen, of_plain, choice) =
        descendants_of_both(one_builtin_tool(), ADDED_TOOL, "delegate", "helper").await;
    assert_eq!(
        built_without_the_parents_choice(&with_the_choice(&of_chosen, &choice), &of_plain, &choice),
        reported(&choice)
    );
    scene.teardown().await;
}

/// Row: a helper of an agent that handed a tool back is built without the
/// tool. Save the edit while the parent is already running on its old
/// build. The model saw the added tool, but its delegate must receive
/// only the tools that the sibling's delegate receives.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delegate_helper_is_built_without_a_tool_its_parent_handed_back() {
    let scene = Scene::new(one_builtin_tool()).await;
    let built_with = scene.mounted(CHOSEN).await;
    assert!(
        built_with.contains(ADDED_TOOL),
        "the agent is built with the tool its row adds: {built_with:?}"
    );
    // An idle edit releases the build. Stop this turn after the model sees
    // its tools but before its delegate call can reach the dispatcher.
    let (entered, ready) = tokio::sync::oneshot::channel();
    let (resume, saved) = std::sync::mpsc::channel();
    *scene.before_the_act.lock().unwrap() = Some((
        CHOSEN.to_string(),
        Box::new(move || {
            entered.send(()).expect("the editor is waiting");
            tokio::task::block_in_place(|| {
                saved
                    .recv_timeout(Duration::from_mins(2))
                    .expect("the edit committed");
            });
        }),
    ));
    let edit = async {
        tokio::time::timeout(Duration::from_mins(2), ready)
            .await
            .expect("the delegate call starts")
            .expect("the parent reached the delegate call");
        scene.hand_back(one_builtin_tool()).await;
        resume.send(()).expect("the parent is waiting");
    };
    tokio::join!(scene.turn(CHOSEN, "delegate"), edit);
    scene.turn(PLAIN, "delegate").await;
    // What the agent's model is offered in the turn it delegates in.
    let still_held = scene.choice(ADDED_TOOL).await;
    let of_chosen = scene.offered(&format!("helper-of-{CHOSEN}")).await;
    let of_plain = scene.offered(&format!("helper-of-{PLAIN}")).await;
    assert_eq!(
        built_without_the_parents_choice(&of_chosen, &of_plain, &still_held),
        Ok(())
    );
    scene.teardown().await;
}

/// Row: after its next build an agent that handed a tool back is without
/// it, and so is a helper it delegates to then. The agent's row adds one
/// built-in tool and its member is built with it; the row hands the tool
/// back and the member is built again. Its model is offered what its
/// sibling's is, and its helper what its sibling's helper is: neither the
/// tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_its_next_build_an_agent_and_its_helper_are_without_a_tool_it_handed_back() {
    let scene = Scene::new(one_builtin_tool()).await;
    let built_with = scene.mounted(CHOSEN).await;
    assert!(
        built_with.contains(ADDED_TOOL),
        "the agent is built with the tool its row adds: {built_with:?}"
    );
    scene.hand_back(one_builtin_tool()).await;
    scene.built_again(CHOSEN).await;
    scene.turn(CHOSEN, "delegate").await;
    scene.turn(PLAIN, "delegate").await;
    let chosen = scene.offered(CHOSEN).await;
    assert_eq!(
        chosen,
        scene.offered(PLAIN).await,
        "after its next build the agent is offered what its profile gives"
    );
    assert!(!chosen.contains(ADDED_TOOL), "{chosen:?}");
    let of_chosen = scene.offered(&format!("helper-of-{CHOSEN}")).await;
    assert_eq!(
        of_chosen,
        scene.offered(&format!("helper-of-{PLAIN}")).await,
        "the helper is offered what its sibling's helper is"
    );
    assert!(!of_chosen.contains(ADDED_TOOL), "{of_chosen:?}");
    scene.teardown().await;
}

/// The kind a refused call's answer carries, where it carries one.
fn refusal_kind(answer: &str) -> Option<String> {
    let answer: serde_json::Value = serde_json::from_str(answer).ok()?;
    answer["data"]["kind"].as_str().map(str::to_string)
}

/// Row: a delegate is refused while the delegating agent's row cannot be
/// read. A helper's ceiling is its parent's visible tools without what the
/// parent's row gives it; while the row is one this build cannot read,
/// that is not known. The sibling delegates first: its helper is seated
/// and runs. The agent's stored row is then left unreadable right before
/// its turn calls `delegate`: the call is refused with the kind that says
/// the ceiling is not known, and no helper makes a model request for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delegate_is_refused_while_the_agents_row_cannot_be_read() {
    let scene = Scene::on_stored_mobs(the_shell_family()).await;
    scene.turn(PLAIN, "delegate").await;
    assert!(
        scene.made_a_request(&format!("helper-of-{PLAIN}")),
        "the sibling's helper is seated and runs: {}",
        scene.answer_of(PLAIN)
    );
    scene.row_unreadable_before_the_act_of(CHOSEN);
    scene.turn(CHOSEN, "delegate").await;
    let answer = scene.answer_of(CHOSEN);
    assert_eq!(
        refusal_kind(&answer).as_deref(),
        Some(CEILING_NOT_KNOWN),
        "{answer}"
    );
    assert!(
        !scene.made_a_request(&format!("helper-of-{CHOSEN}")),
        "no helper ran a model request for the refused call"
    );
    scene.teardown().await;
}

/// Row: a spawn under the spawning agent's own tools is refused while the
/// agent's row cannot be read. Each agent creates a mob of its own and
/// spawns a member into it with its own visible tools as the member's
/// ceiling. The sibling's spawn seats its member. The agent's stored row
/// is left unreadable right before its turn calls the spawn: the call is
/// refused with the kind that says the ceiling is not known, and its mob
/// holds no member.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_spawn_under_the_agents_own_tools_is_refused_while_its_row_cannot_be_read() {
    let scene = Scene::on_stored_mobs(the_shell_family()).await;
    let own_mob =
        |agent: &str| MobId::from(format!("own-{agent}-{}", uuid::Uuid::new_v4().simple()));
    let of_plain = own_mob(PLAIN);
    scene
        .turn(PLAIN, &format!("spawn-with-tooling {of_plain}"))
        .await;
    assert_eq!(
        scene.members_of(&of_plain).await,
        BTreeSet::from([format!("spawned-by-{PLAIN}")]),
        "the sibling's spawn seats its member: {}",
        scene.answer_of(PLAIN)
    );
    let of_chosen = own_mob(CHOSEN);
    scene.row_unreadable_before_the_act_of(CHOSEN);
    scene
        .turn(CHOSEN, &format!("spawn-with-tooling {of_chosen}"))
        .await;
    let answer = scene.answer_of(CHOSEN);
    assert_eq!(
        refusal_kind(&answer).as_deref(),
        Some(CEILING_NOT_KNOWN),
        "{answer}"
    );
    assert_eq!(
        scene.members_of(&of_chosen).await,
        BTreeSet::new(),
        "the refused spawn seats no member"
    );
    scene.teardown().await;
}

/// Row: a helper an agent delegates to on an inline profile that names
/// the shell family is built without the agent's tool choice. The family
/// is off in both agents' profile, so a helper's profile that names it
/// mounts it and the helper is not offered it, under the ceiling of what
/// its parent's profile gives: the helper of the agent whose row switches
/// the family on is offered what the helper of its sibling is, and no tool
/// of the choice.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delegate_helper_on_an_inline_profile_is_built_without_its_parents_tool_choice() {
    let (scene, of_chosen, of_plain, choice) =
        descendants_of_both(the_shell_family(), "shell", "delegate-profile", "helper").await;
    assert_eq!(
        built_without_the_parents_choice(&of_chosen, &of_plain, &choice),
        Ok(())
    );
    scene.teardown().await;
}

/// The twin of the row of the helper on an inline profile: the same scene,
/// the helper's tools with the choice's added. The guard reports it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delegate_helper_on_an_inline_profile_that_takes_its_parents_tool_choice_is_reported() {
    let (scene, of_chosen, of_plain, choice) =
        descendants_of_both(the_shell_family(), "shell", "delegate-profile", "helper").await;
    assert_eq!(
        built_without_the_parents_choice(&with_the_choice(&of_chosen, &choice), &of_plain, &choice),
        reported(&choice)
    );
    scene.teardown().await;
}

/// Row: a fork of an agent is built without the agent's tool choice. Both
/// agents fork themselves: the fork of the agent whose row switches the
/// shell family on is offered what the fork of its sibling is, and no tool
/// of the choice.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fork_is_built_without_its_sources_tool_choice() {
    let (scene, of_chosen, of_plain, choice) =
        descendants_of_both(the_shell_family(), "shell", "fork", "fork").await;
    assert_eq!(
        built_without_the_parents_choice(&of_chosen, &of_plain, &choice),
        Ok(())
    );
    scene.teardown().await;
}

/// The twin of the fork's row: the same scene, the fork's tools with the
/// choice's added. The guard reports it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fork_that_takes_its_sources_tool_choice_is_reported() {
    let (scene, of_chosen, of_plain, choice) =
        descendants_of_both(the_shell_family(), "shell", "fork", "fork").await;
    assert_eq!(
        built_without_the_parents_choice(&with_the_choice(&of_chosen, &choice), &of_plain, &choice),
        reported(&choice)
    );
    scene.teardown().await;
}

/// Row: a fork of an agent whose row adds one built-in tool by itself is
/// built without it. The agents' profile has the built-in tools off; the
/// agent's own model is offered the one added tool and no other of the
/// family. Both agents fork themselves in their own turn: the fork of the
/// agent with the added tool is offered what the fork of its sibling is,
/// and neither the added tool nor any other tool of that family.
///
/// What it guards: `fork_off` seats the fork on the forking member's role,
/// with the profile snapshot its roster entry holds (none for a member
/// seated on its role's profile) and no inherited tool filter, so the
/// fork's build reads its role's profile and no row. A snapshot that held
/// the row's tools would hand them to every fork.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fork_is_built_without_a_single_tool_its_source_added() {
    let (scene, of_chosen, of_plain, choice) =
        descendants_of_both(one_builtin_tool(), ADDED_TOOL, "fork", "fork").await;
    assert_eq!(
        choice,
        BTreeSet::from([ADDED_TOOL.to_string()]),
        "the row adds the one tool to its agent, and no other of the family"
    );
    assert_eq!(
        built_without_the_parents_choice(&of_chosen, &of_plain, &choice),
        Ok(())
    );
    let of_the_family: Vec<&String> = of_chosen
        .iter()
        .filter(|name| {
            ["tasks", "utility"].iter().any(|vocabulary| {
                meerkat::tool_family_names(vocabulary)
                    .is_some_and(|names| names.contains(&name.as_str()))
            })
        })
        .collect();
    assert!(
        of_the_family.is_empty(),
        "the fork is offered no tool of the built-in family: {of_the_family:?}"
    );
    scene.teardown().await;
}

/// Row: a temporary-council branch of an agent is built without the
/// agent's tool choice. A third agent convenes a council of the two: the
/// branch of the agent whose row switches the shell family on is offered
/// what the branch of its sibling is, and no tool of the choice.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_council_participant_is_built_without_its_sources_tool_choice() {
    let (scene, of_chosen, of_plain, choice) = council_branches_of_both().await;
    assert_eq!(
        built_without_the_parents_choice(&of_chosen, &of_plain, &choice),
        Ok(())
    );
    scene.teardown().await;
}

/// The twin of the council participant's row: the same scene, the branch's
/// tools with the choice's added. The guard reports it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_council_participant_that_takes_its_sources_tool_choice_is_reported() {
    let (scene, of_chosen, of_plain, choice) = council_branches_of_both().await;
    assert_eq!(
        built_without_the_parents_choice(&with_the_choice(&of_chosen, &choice), &of_plain, &choice),
        reported(&choice)
    );
    scene.teardown().await;
}
