//! Rows for a member whose profile denies an identity tool, over a restart
//! of its host.
//!
//! An agent is offered the identity tools only while the host's identity
//! surface is mounted on its session, so a member build can come without
//! them: the build that restores a member that holds a turn the stop of its
//! host kept is one. A deny list may name an identity tool all the same.
//! The member is restored in the session it had, its kept turn runs when
//! the next start comes inside the time the stop kept it for and is settled
//! as expired when it comes later, and the deny holds wherever the tool is
//! mounted. The profile, the mob and the agents are made up for the rows.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use meerkat_mob::MobMemberStatus;

use super::*;

/// The agent of the worker profile, which denies nothing.
const DESK: &str = "desk";
/// The agent of the guarded profile.
const WARDEN: &str = "warden";
/// The identity tool the guarded profile denies.
const DENIED_TOOL: &str = "identity_archive";
/// The word of the turns the first launch's model holds.
const HELD: &str = "a word the first launch never answers";
/// What the second launch's model answers the held word with.
const ANSWERED: &str = "the kept word is answered after the restart";
/// The word of the turn in which the model calls the denied tool.
const CALLS_THE_DENIED_TOOL: &str = "a word that asks for the archive call";
/// How long the stop of a launch keeps a queued turn for, in milliseconds:
/// the stop names no time of its own, so the runtime's fifteen minutes.
const KEPT_FOR_MS: u64 = 15 * 60 * 1000;

/// A mob with two profiles that have mob tools, under the id `id`:
/// `worker`, and `guarded`, which denies one identity tool by name when
/// `denies`.
fn definition_with_a_guarded_profile(id: &str, denies: bool) -> meerkat_mob::MobDefinition {
    let deny = if denies {
        format!("deny = [\"{DENIED_TOOL}\"]\n")
    } else {
        String::new()
    };
    meerkat_mob::MobDefinition::from_toml(&format!(
        "[mob]\nid = \"{id}\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\n\
         [profiles.worker.tools]\ncomms = true\nmob = true\n\n[profiles.guarded]\nmodel = \
         \"gpt-5.5\"\n\n[profiles.guarded.tools]\ncomms = true\nmob = true\n{deny}"
    ))
    .expect("a definition with a guarded profile")
}

/// The row of an agent of the guarded profile a host configures.
fn configured_guarded_agent(name: &str) -> DurableAgentSpec {
    DurableAgentSpec {
        profile: meerkat_mob::ProfileName::from("guarded"),
        ..configured_agent(name)
    }
}

/// The members' model of a launch. One that holds never answers a request
/// that shows [`HELD`] and counts the requests it holds; every other
/// request is answered in text, a request that shows [`HELD`] with
/// [`ANSWERED`]. A request that shows [`CALLS_THE_DENIED_TOOL`] and no tool
/// result yet is answered with one call of [`DENIED_TOOL`]; the model keeps
/// the tools that request offered and the tool results the next one shows.
#[derive(Clone, Default)]
struct ModelOfALaunch {
    holds: bool,
    held: Arc<AtomicUsize>,
    offered_at_the_call: Arc<Mutex<Vec<String>>>,
    answered_the_call: Arc<Mutex<Vec<String>>>,
}

impl ModelOfALaunch {
    fn that_holds() -> Self {
        Self {
            holds: true,
            ..Self::default()
        }
    }

    fn that_answers() -> Self {
        Self::default()
    }

    /// Whether the model holds `turns` requests now, read for up to thirty
    /// seconds.
    async fn holds_turns(&self, turns: usize) -> bool {
        for _ in 0..300 {
            if self.held.load(Ordering::SeqCst) >= turns {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        false
    }

    /// The identity tools the request that showed [`CALLS_THE_DENIED_TOOL`]
    /// offered, and the tool results the model was shown for its call, read
    /// for up to thirty seconds.
    async fn the_call_of_the_denied_tool(&self) -> (BTreeSet<String>, Vec<String>) {
        let read = |kept: &Arc<Mutex<Vec<String>>>| {
            kept.lock().unwrap_or_else(PoisonError::into_inner).clone()
        };
        for _ in 0..300 {
            if !read(&self.answered_the_call).is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let offered = read(&self.offered_at_the_call)
            .into_iter()
            .filter(|tool| crate::identity_creation::is_identity_tool(tool))
            .collect();
        (offered, read(&self.answered_the_call))
    }
}

#[async_trait::async_trait]
impl meerkat_client::LlmClient for ModelOfALaunch {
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
        let shows = |word: &str| {
            request.messages.iter().any(|message| {
                serde_json::to_string(message).is_ok_and(|shown| shown.contains(word))
            })
        };
        let shows_the_held_word = shows(HELD);
        if self.holds && shows_the_held_word {
            self.held.fetch_add(1, Ordering::SeqCst);
            return Box::pin(futures::stream::pending());
        }
        let results: Vec<String> = request
            .messages
            .iter()
            .filter_map(|message| match message {
                meerkat_core::Message::ToolResults { results, .. } => Some(
                    results
                        .iter()
                        .map(meerkat_core::ToolResult::text_content)
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
            .flatten()
            .collect();
        let calls = shows(CALLS_THE_DENIED_TOOL) && results.is_empty();
        if shows(CALLS_THE_DENIED_TOOL) {
            if calls {
                *self
                    .offered_at_the_call
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = request
                    .tools
                    .iter()
                    .map(|tool| tool.name.to_string())
                    .collect();
            } else {
                *self
                    .answered_the_call
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = results;
            }
        }
        let (lead, stop_reason) = if calls {
            (
                meerkat_client::LlmEvent::ToolCallComplete {
                    id: "fc_0".to_string(),
                    name: DENIED_TOOL.to_string(),
                    args: serde_json::json!({"name": "nobody-of-this-name"}),
                    meta: None,
                },
                meerkat_core::StopReason::ToolUse,
            )
        } else {
            let said = if shows_the_held_word {
                ANSWERED
            } else {
                "noted"
            };
            (
                meerkat_client::LlmEvent::TextDelta {
                    delta: said.to_string(),
                    meta: None,
                },
                meerkat_core::StopReason::EndTurn,
            )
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

/// What outlives a launch: the state directory and the stores the
/// sessions, the runtime and the jobs are kept in. Each launch is a launch
/// of its own over them, as a restart of a gateway is, and installs the
/// agent mob tools in the slot of its own session builder, as a gateway
/// does, so a member whose profile has mob tools is built with them.
struct KeptHost {
    dir: tempfile::TempDir,
    runtime_store: Arc<dyn meerkat_runtime::RuntimeStore>,
    blobs: Arc<dyn meerkat_core::BlobStore>,
    sessions: Arc<meerkat_store::MemoryStore>,
    jobs: Arc<dyn meerkat::DetachedJobStore>,
    metadata: Arc<crate::runtime::InMemoryMetadataStore>,
}

/// A launch over the kept state, before anything of its identities is
/// composed: the runtime as the start of its mob left it, the launch's
/// session service, and the receipt of the mob definition update the
/// launch declared, when it declared one.
struct Launched {
    runtime: UnifiedRuntime,
    sessions: Sessions,
    declared: Option<crate::spec_update_ceremony::SpecUpdateReceipt>,
}

impl KeptHost {
    fn new() -> Self {
        use crate::blob_store::{Base64BlobStoreAdapter, ObjectStoreBlobStore};
        Self {
            dir: tempfile::tempdir().expect("a state directory"),
            runtime_store: Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
            blobs: Arc::new(Base64BlobStoreAdapter::new(Arc::new(
                ObjectStoreBlobStore::memory(),
            ))),
            sessions: Arc::new(meerkat_store::MemoryStore::new()),
            jobs: Arc::new(meerkat::MemoryDetachedJobStore::new()),
            metadata: Arc::new(crate::runtime::InMemoryMetadataStore::new()),
        }
    }

    /// A launch over the kept state whose mob is declared as `definition`
    /// and whose members' model is `model`. With `declared_update`, the
    /// launch first declares `definition` as a mob definition update of
    /// the stored one at that expected revision, as the stdio gateway does
    /// for `runtime_options.declare_spec_update`, and resumes over the
    /// store it declared it on. `Err` says why the launch did not come up.
    async fn launch(
        &self,
        definition: &meerkat_mob::MobDefinition,
        model: ModelOfALaunch,
        declared_update: Option<u64>,
    ) -> Result<Launched, String> {
        use crate::mob_handle_runtime::{MobBootstrapOptions, MobBootstrapSpec};

        let machine = Arc::new(
            meerkat_runtime::MeerkatMachine::persistent(
                Arc::clone(&self.runtime_store),
                Arc::clone(&self.blobs),
            )
            .map_err(|error| format!("the runtime machine: {error:?}"))?,
        );
        let mut builder = meerkat::FactoryAgentBuilder::new(
            meerkat::AgentFactory::new(self.dir.path())
                .builtins(false)
                .comms(true),
            meerkat::Config::default(),
        );
        builder.default_detached_job_store = Some(Arc::clone(&self.jobs));
        let mob_tools = Arc::clone(&builder.default_mob_tools);
        let sessions: Arc<meerkat_store::MemoryStore> = Arc::clone(&self.sessions);
        let service = Arc::new(meerkat_session::PersistentSessionService::new(
            builder,
            8,
            sessions,
            Arc::clone(&self.runtime_store),
            Arc::clone(&self.blobs),
        ));
        let layout =
            || crate::MetaStorageLayout::with_injected_roots(self.dir.path().to_path_buf(), None);
        let (spec, declared) = match declared_update {
            None => (
                MobBootstrapSpec::declared(
                    definition.clone(),
                    crate::mob_composition_manifest::declared_mob_store(layout().event_log_db()),
                    service.clone(),
                ),
                None,
            ),
            Some(expected_revision) => {
                let (storage, provenance) =
                    crate::mob_composition_manifest::persistent_mob_storage(
                        layout().event_log_db(),
                    )
                    .map_err(|error| format!("the persistent mob storage: {error}"))?;
                let receipt = crate::spec_update_ceremony::declare_spec_update(
                    &storage,
                    definition.id.as_str(),
                    definition,
                    expected_revision,
                )
                .await
                .map_err(|error| format!("the declared mob definition update: {error}"))?;
                (
                    MobBootstrapSpec::new(definition.clone(), storage, service.clone())
                        .with_mob_storage_provenance(provenance),
                    Some(receipt),
                )
            }
        };
        let spec = spec
            .with_session_runtime_adapter(Arc::clone(&machine))
            .map_err(|error| format!("the launch adopts the runtime machine: {error:?}"))?
            .with_runtime_delivery(crate::MobRuntimeDelivery::new(
                Arc::clone(&self.runtime_store),
                Arc::clone(&self.jobs),
            ))
            .with_agent_mob_tools(mob_tools)
            .map_err(|error| format!("the agent mob tools: {error:?}"))?
            .with_child_mob_storage(crate::ChildMobStorage::Durable(layout()))
            .with_options(MobBootstrapOptions {
                allow_ephemeral_sessions: false,
                notify_orchestrator_on_resume: true,
                default_llm_client: Some(Arc::new(model)),
            });
        let metadata: Arc<crate::runtime::InMemoryMetadataStore> = Arc::clone(&self.metadata);
        let runtime = Box::pin(UnifiedRuntime::bootstrap_with_options(
            spec,
            crate::MetaConfig {
                modules: Vec::new(),
                discovery: crate::DiscoverySpec {
                    namespace: definition.id.to_string(),
                    modules: Vec::new(),
                },
                pre_spawn: Vec::new(),
            },
            Vec::new(),
            Duration::from_secs(10),
            crate::runtime::RuntimeOptions::default(),
            metadata,
        ))
        .await
        .map_err(|error| format!("the runtime's bootstrap: {error:?}"))?;
        Ok(Launched {
            runtime,
            sessions: service,
            declared,
        })
    }
}

/// Compose `host`'s identities as a gateway's launch does: the launch
/// mob's identity context with the agents `configured`, then the rows'
/// policy. `Err` says what the identity bootstrap refused.
async fn identities_composed(
    host: &mut UnifiedRuntime,
    configured: &[DurableAgentSpec],
) -> Result<(), String> {
    let of_the_launch_mob = identity_context(host.mob_runtime(), "default");
    Box::pin(host.install_and_bootstrap_identity_first_context(of_the_launch_mob, configured))
        .await
        .map(|_| ())
        .map_err(|error| format!("{error:?}"))?;
    if !host.attach_identity_policy(
        the_host_changes_workers(),
        crate::identity_creation::IdentityFamilyOptions::new(),
    ) {
        return Err("the launch did not attach its identity policy".to_string());
    }
    Ok(())
}

/// How the launch mob of `host` lists its member of the agent `name`: its
/// status and the error it carries, or `None` when it lists none.
async fn member_of(host: &UnifiedRuntime, name: &str) -> Option<(MobMemberStatus, Option<String>)> {
    host.mob_runtime()
        .handle()
        .list_members_including_retiring()
        .await
        .iter()
        .find(|member| {
            crate::member_comms_id::runtime_alias_str(member.agent_identity.as_str()) == name
        })
        .map(|member| (member.status, member.error.clone()))
}

/// The session the member of the agent `name` of `host`'s launch mob
/// holds.
async fn session_of(host: &UnifiedRuntime, name: &str) -> Result<meerkat_core::SessionId, String> {
    let member = crate::identity_creation::core_member_name(name)
        .ok_or_else(|| "the agent's name is no member name".to_string())?;
    host.mob_runtime()
        .handle()
        .resolve_bridge_session_id(&member)
        .await
        .ok_or_else(|| "the agent's member holds no session".to_string())
}

/// Send `text` to the agent `name` of `host`'s launch mob on a task of its
/// own: the send's answer, when it comes.
async fn sent_on_a_task(
    host: &UnifiedRuntime,
    name: &str,
    text: &str,
) -> Result<tokio::task::JoinHandle<Result<(), String>>, String> {
    let mob = host
        .resolve_mob(None)
        .await
        .map_err(|error| format!("the mob is not served: {error:?}"))?;
    let identities = mob
        .identity_runtime_ref()
        .cloned()
        .ok_or_else(|| "the mob has no identity runtime".to_string())?;
    let agent = crate::identity_first::AgentIdentity::parse(name).expect("identity");
    let content = meerkat_core::ContentInput::Text(text.to_string());
    Ok(tokio::spawn(async move {
        identities
            .send(&agent, &content)
            .await
            .map(|_| ())
            .map_err(|error| format!("the send was refused: {error}"))
    }))
}

/// How the runtime store holds one input of a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum StoredAs {
    /// The input ran to its end.
    Consumed,
    /// The input ended without running: the start came after the time the
    /// stop kept it for.
    Expired,
    /// The input ended in another way.
    EndedOtherwise,
    /// The input has no terminal outcome.
    Open,
}

/// The inputs the runtime store keeps for the session `session`, as the
/// store's own read of a session's inputs gives them, in order: how each is
/// held, and the max age of the mark a stop left on it.
async fn inputs_of(
    stored: &KeptHost,
    session: &meerkat_core::SessionId,
) -> Result<Vec<(StoredAs, Option<u64>)>, String> {
    use meerkat_runtime::{InputAbandonReason, InputTerminalOutcome};

    let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(session);
    let rows = stored
        .runtime_store
        .load_input_states_strict(&runtime_id)
        .await
        .map_err(|error| format!("the session's inputs are not read: {error:?}"))?;
    let mut inputs: Vec<(StoredAs, Option<u64>)> = rows
        .iter()
        .map(|row| {
            let held = match &row.seed.terminal_outcome {
                None => StoredAs::Open,
                Some(InputTerminalOutcome::Consumed) => StoredAs::Consumed,
                Some(InputTerminalOutcome::Abandoned {
                    reason: InputAbandonReason::RequeueExpired,
                }) => StoredAs::Expired,
                Some(_) => StoredAs::EndedOtherwise,
            };
            let mark = row.state.stop_requeue.as_ref().map(|mark| mark.max_age_ms);
            (held, mark)
        })
        .collect();
    inputs.sort_unstable();
    Ok(inputs)
}

/// [`inputs_of`], read until `settled` holds of them, for up to thirty
/// seconds: the last read.
async fn inputs_once(
    stored: &KeptHost,
    session: &meerkat_core::SessionId,
    settled: impl Fn(&[(StoredAs, Option<u64>)]) -> bool,
) -> Result<Vec<(StoredAs, Option<u64>)>, String> {
    let mut inputs = inputs_of(stored, session).await;
    for _ in 0..300 {
        if inputs
            .as_ref()
            .is_ok_and(|inputs| settled(inputs.as_slice()))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        inputs = inputs_of(stored, session).await;
    }
    inputs
}

/// Whether no input of `inputs` is without a terminal outcome.
fn none_is_open(inputs: &[(StoredAs, Option<u64>)]) -> bool {
    inputs.iter().all(|(held, _)| *held != StoredAs::Open)
}

/// When the second launch starts.
#[derive(Clone, Copy, Debug)]
enum Kept {
    /// At once: inside the time the first launch's stop keeps a turn for.
    InsideTheKeptTime,
    /// Fifteen and a half minutes after the stop: past that time.
    PastTheKeptTime,
}

/// When the guarded profile comes to deny the identity tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Denied {
    /// The first launch's definition denies it already.
    FromTheFirstLaunch,
    /// The first launch's definition denies nothing; the second launch
    /// declares a definition of the same mob that denies it, as a mob
    /// definition update.
    SinceTheSecondLaunch,
}

/// The second launch of a row, with its identities composed, and what the
/// first launch left it.
struct Restarted {
    stored: KeptHost,
    host: UnifiedRuntime,
    sessions: Sessions,
    /// The model of the second launch's members.
    model: ModelOfALaunch,
    /// The sessions the desk and the warden held in the first launch.
    held_in: [meerkat_core::SessionId; 2],
}

/// The first launch of a row: both agents wake where the identity tools
/// are mounted, each is sent a word its model never answers, and the launch
/// stops while the model holds both turns. The sessions the desk and the
/// warden held, each with one turn the stop kept for [`KEPT_FOR_MS`].
async fn a_first_launch_stopped_in_two_turns(
    stored: &KeptHost,
    definition: &meerkat_mob::MobDefinition,
    configured: &[DurableAgentSpec],
) -> [meerkat_core::SessionId; 2] {
    let model = ModelOfALaunch::that_holds();
    let mut first = stored
        .launch(definition, model.clone(), None)
        .await
        .expect("the first launch comes up");
    identities_composed(&mut first.runtime, configured)
        .await
        .expect("the first launch composes its identities");
    let all: BTreeSet<String> = crate::identity_creation::IDENTITY_TOOLS
        .iter()
        .copied()
        .map(str::to_owned)
        .collect();
    let offered_to_the_desk: BTreeSet<String> =
        identity_tools_offered_to(&first.runtime, None, DESK)
            .await
            .expect("the desk wakes")
            .into_iter()
            .collect();
    assert_eq!(
        offered_to_the_desk, all,
        "the first launch mounts the identity tools on a woken agent's session"
    );
    identity_tools_offered_to(&first.runtime, None, WARDEN)
        .await
        .expect("the warden wakes");
    let mut held_in = Vec::new();
    let mut sends = Vec::new();
    for name in [DESK, WARDEN] {
        assert_eq!(
            member_of(&first.runtime, name).await,
            Some((MobMemberStatus::Active, None)),
            "the first launch's {name} is an active member once woken"
        );
        held_in.push(
            session_of(&first.runtime, name)
                .await
                .expect("a woken agent's member holds a session"),
        );
        sends.push(
            sent_on_a_task(&first.runtime, name, HELD)
                .await
                .expect("the first launch takes a send"),
        );
    }
    assert!(
        model.holds_turns(2).await,
        "the first launch's model holds the turn of each agent"
    );
    shut_down(&first.runtime, &[]).await;
    drop(first);
    for send in sends {
        let _ = tokio::time::timeout(Duration::from_secs(5), send).await;
    }
    let held_in: [meerkat_core::SessionId; 2] =
        held_in.try_into().expect("the sessions of the two agents");
    for (name, session) in [DESK, WARDEN].into_iter().zip(&held_in) {
        let kept_by_the_stop = |inputs: &[(StoredAs, Option<u64>)]| {
            inputs
                .iter()
                .filter(|(_, mark)| mark.is_some())
                .copied()
                .collect::<Vec<_>>()
        };
        let inputs = inputs_once(stored, session, |inputs| {
            !kept_by_the_stop(inputs).is_empty()
        })
        .await
        .expect("the stopped launch's inputs are read");
        assert_eq!(
            kept_by_the_stop(&inputs),
            [(StoredAs::Open, Some(KEPT_FOR_MS))],
            "the stop kept the {name}'s held turn, for fifteen minutes: {inputs:?}"
        );
    }
    held_in
}

/// A mob of the two agents over a restart: a first launch stopped while
/// each agent holds a turn ([`a_first_launch_stopped_in_two_turns`]), then
/// a second launch over the same state, started as `kept` says, whose
/// guarded profile denies the identity tool as `denied` says, with its
/// identities composed.
async fn a_restart(kept: Kept, denied: Denied) -> Restarted {
    let stored = KeptHost::new();
    let id = format!("mob-family-guarded-{}", uuid::Uuid::new_v4().simple());
    let at_first = definition_with_a_guarded_profile(&id, denied == Denied::FromTheFirstLaunch);
    let at_second = definition_with_a_guarded_profile(&id, true);
    let configured = [configured_agent(DESK), configured_guarded_agent(WARDEN)];
    let held_in = a_first_launch_stopped_in_two_turns(&stored, &at_first, &configured).await;
    if matches!(kept, Kept::PastTheKeptTime) {
        tokio::time::sleep(Duration::from_millis(KEPT_FOR_MS) + Duration::from_secs(30)).await;
    }

    // A deny that comes with the second launch is declared as an update of
    // the stored definition, which is at its first revision. The launch is
    // tried again for a while when the first launch's claim on the state is
    // not yet let go.
    let model = ModelOfALaunch::that_answers();
    let declared_update = (denied == Denied::SinceTheSecondLaunch).then_some(1);
    let mut launched = stored
        .launch(&at_second, model.clone(), declared_update)
        .await;
    for _ in 0..20 {
        if launched.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        launched = stored
            .launch(&at_second, model.clone(), declared_update)
            .await;
    }
    let Launched {
        runtime: mut host,
        sessions,
        declared,
    } = launched.expect("the second launch comes up");
    if denied == Denied::SinceTheSecondLaunch {
        let receipt = declared.expect("the second launch declared the definition update");
        assert_eq!(
            (receipt.previous_revision, receipt.committed_revision),
            (1, 2),
            "the declared update moves the stored definition on by one revision"
        );
        assert_eq!(
            receipt.declared_fields,
            ["profiles.guarded.tools.deny"],
            "the declared update changes the guarded profile's deny list and nothing else"
        );
    }
    identities_composed(&mut host, &configured)
        .await
        .expect("the second launch composes its identities");
    Restarted {
        stored,
        host,
        sessions,
        model,
        held_in,
    }
}

/// What a second launch shows of an agent that held a turn when the first
/// launch stopped.
#[derive(Debug, PartialEq, Eq)]
struct AfterTheRestart {
    /// How the launch mob lists its member: its status and its error.
    member: Option<(MobMemberStatus, Option<String>)>,
    /// Whether the member holds the session it held in the first launch.
    in_the_session_it_had: bool,
    /// Whether that session's transcript shows the word of the kept turn.
    shows_the_kept_word: bool,
    /// Whether that session's transcript shows the kept turn's answer.
    kept_turn_answered: bool,
    /// How the runtime store holds the inputs of the session it had, once
    /// none is without a terminal outcome.
    inputs: Vec<(StoredAs, Option<u64>)>,
}

impl AfterTheRestart {
    /// A member restored inside the time its turn was kept for: active, in
    /// the session it had, its kept turn run and answered.
    fn restored_with_its_turn() -> Self {
        Self {
            member: Some((MobMemberStatus::Active, None)),
            in_the_session_it_had: true,
            shows_the_kept_word: true,
            kept_turn_answered: true,
            inputs: vec![(StoredAs::Consumed, None), (StoredAs::Consumed, None)],
        }
    }

    /// A member restored past the time its turn was kept for: active, in
    /// the session it had, its kept turn never run and settled as expired.
    fn restored_with_its_turn_expired() -> Self {
        Self {
            member: Some((MobMemberStatus::Active, None)),
            in_the_session_it_had: true,
            shows_the_kept_word: false,
            kept_turn_answered: false,
            inputs: vec![
                (StoredAs::Consumed, None),
                (StoredAs::Expired, Some(KEPT_FOR_MS)),
            ],
        }
    }
}

/// What `restarted`'s second launch shows of the agent `name`, which held
/// the session `held_in` in the first: read once the transcript shows the
/// kept turn's answer or twenty seconds passed, and once no input of that
/// session is without a terminal outcome or thirty more passed.
async fn after_the_restart(
    restarted: &Restarted,
    name: &str,
    held_in: &meerkat_core::SessionId,
) -> AfterTheRestart {
    let session = session_of(&restarted.host, name).await;
    let transcript = match &session {
        Ok(session) => transcript_showing(&restarted.sessions, session, ANSWERED).await,
        Err(_) => String::new(),
    };
    let inputs = inputs_once(&restarted.stored, held_in, none_is_open)
        .await
        .expect("the restarted launch's inputs are read");
    AfterTheRestart {
        member: member_of(&restarted.host, name).await,
        in_the_session_it_had: session.as_ref() == Ok(held_in),
        shows_the_kept_word: transcript.contains(HELD),
        kept_turn_answered: transcript.contains(ANSWERED),
        inputs,
    }
}

/// What the deny does where the tool is mounted: the warden is sent a word
/// at which its model calls the denied tool once. The row requires that the
/// model was offered every identity tool but the denied one, and that its
/// call was answered as a call the policy does not allow.
async fn the_deny_holds_at_the_mounted_tool(restarted: &Restarted) {
    let asked = sent_on_a_task(&restarted.host, WARDEN, CALLS_THE_DENIED_TOOL)
        .await
        .expect("the second launch takes a send");
    let (offered, answers) = restarted.model.the_call_of_the_denied_tool().await;
    let _ = tokio::time::timeout(Duration::from_secs(30), asked).await;
    let all_but_the_denied: BTreeSet<String> = crate::identity_creation::IDENTITY_TOOLS
        .iter()
        .copied()
        .filter(|tool| *tool != DENIED_TOOL)
        .map(str::to_owned)
        .collect();
    assert_eq!(
        offered, all_but_the_denied,
        "the warden's model is offered every identity tool but the one its profile denies"
    );
    let answers: Vec<serde_json::Value> = answers
        .iter()
        .map(|answer| serde_json::from_str(answer).unwrap_or(serde_json::Value::Null))
        .collect();
    assert_eq!(
        answers
            .iter()
            .map(|answer| answer["error"].as_str())
            .collect::<Vec<_>>(),
        [Some("access_denied")],
        "the warden's call of the denied tool is answered as not allowed: {answers:?}"
    );
}

/// A profile comes to deny an identity tool while its member holds a turn
/// a stop kept: the deny is declared as a mob definition update at the next
/// start. That start restores the member in the session it had and runs its
/// kept turn, as it does for the member of a profile that denies nothing,
/// and the deny holds at the mounted tool.
#[tokio::test]
async fn a_member_whose_profile_comes_to_deny_an_identity_tool_is_restored_with_its_kept_turn() {
    let restarted = a_restart(Kept::InsideTheKeptTime, Denied::SinceTheSecondLaunch).await;
    for (name, held_in) in [DESK, WARDEN].into_iter().zip(&restarted.held_in) {
        assert_eq!(
            after_the_restart(&restarted, name, held_in).await,
            AfterTheRestart::restored_with_its_turn(),
            "the {name} after the restart"
        );
    }
    the_deny_holds_at_the_mounted_tool(&restarted).await;
    shut_down(&restarted.host, &[]).await;
}

/// A profile denies an identity tool from its member's first build on: the
/// member is built, holds a turn a stop kept, and the next start restores
/// it in the session it had and runs its kept turn; the deny holds at the
/// mounted tool.
#[tokio::test]
async fn a_member_whose_profile_denies_an_identity_tool_from_the_start_is_restored_with_its_kept_turn()
 {
    let restarted = a_restart(Kept::InsideTheKeptTime, Denied::FromTheFirstLaunch).await;
    for (name, held_in) in [DESK, WARDEN].into_iter().zip(&restarted.held_in) {
        assert_eq!(
            after_the_restart(&restarted, name, held_in).await,
            AfterTheRestart::restored_with_its_turn(),
            "the {name} after the restart"
        );
    }
    the_deny_holds_at_the_mounted_tool(&restarted).await;
    shut_down(&restarted.host, &[]).await;
}

/// The Console's same-session respawn (`meta/respawn`) of the member the
/// restart restored, on the running second launch: it answers with the
/// agent's next generation in the session it had, the member stays active
/// in that session, its answered turn stays as it was and no input of the
/// session is run again, and the deny holds at the mounted tool of the
/// respawned member.
#[tokio::test]
async fn a_same_session_respawn_of_the_restored_member_keeps_its_session_and_its_deny() {
    let mut restarted = a_restart(Kept::InsideTheKeptTime, Denied::SinceTheSecondLaunch).await;
    let held_in = restarted.held_in[1].clone();
    let restored = after_the_restart(&restarted, WARDEN, &held_in).await;
    assert_eq!(
        restored,
        AfterTheRestart::restored_with_its_turn(),
        "the warden after the restart"
    );

    let launch_mob = restarted.host.mob_runtime().handle().mob_id().clone();
    let app = console_with_access(&mut restarted.host, &launch_mob);
    let answer = console_rpc(
        &app,
        ADMIN,
        "meta/respawn",
        serde_json::json!({"identity": WARDEN}),
    )
    .await;
    assert_eq!(
        (
            answer["result"]["identity"].as_str(),
            answer["result"]["session_id"].as_str(),
            answer["result"]["generation"].as_u64(),
        ),
        (Some(WARDEN), Some(held_in.to_string().as_str()), Some(1)),
        "the respawn answers with the warden's next generation in the session it had: {answer}"
    );
    assert_eq!(
        after_the_restart(&restarted, WARDEN, &held_in).await,
        restored,
        "the warden after the respawn is as the restart left it"
    );
    the_deny_holds_at_the_mounted_tool(&restarted).await;
    shut_down(&restarted.host, &[]).await;
}

/// A start that comes past the time the stop kept a turn for restores the
/// member whose profile came to deny an identity tool all the same, in the
/// session it had; its kept turn is not run, and the runtime store holds it
/// as abandoned because its requeue expired. The deny holds at the mounted
/// tool.
///
/// Ignored: the row waits fifteen and a half minutes of real time between
/// the stop and the second launch, because the stop's mark holds a wall
/// clock time; run it by name with `--ignored` under a runner that does not
/// end a test at five minutes. When it was run, both agents were listed
/// active in the session they had, neither transcript showed the kept word,
/// and each kept input was read as `Abandoned { reason: RequeueExpired }`
/// with the stop's mark of 900000 ms still on it.
#[tokio::test]
#[ignore = "waits fifteen and a half minutes of real time"]
async fn a_turn_kept_past_its_time_is_settled_expired_and_the_member_that_came_to_deny_is_restored()
{
    let restarted = a_restart(Kept::PastTheKeptTime, Denied::SinceTheSecondLaunch).await;
    for (name, held_in) in [DESK, WARDEN].into_iter().zip(&restarted.held_in) {
        assert_eq!(
            after_the_restart(&restarted, name, held_in).await,
            AfterTheRestart::restored_with_its_turn_expired(),
            "the {name} after the restart"
        );
    }
    the_deny_holds_at_the_mounted_tool(&restarted).await;
    shut_down(&restarted.host, &[]).await;
}

/// A start that comes past the time the stop kept a turn for restores the
/// member whose profile denied an identity tool from its first build on, in
/// the session it had; its kept turn is not run, and the runtime store
/// holds it as abandoned because its requeue expired. The deny holds at the
/// mounted tool.
///
/// Ignored: the row waits fifteen and a half minutes of real time between
/// the stop and the second launch, because the stop's mark holds a wall
/// clock time; run it by name with `--ignored` under a runner that does not
/// end a test at five minutes. When it was run, both agents were listed
/// active in the session they had, neither transcript showed the kept word,
/// and each kept input was read as `Abandoned { reason: RequeueExpired }`
/// with the stop's mark of 900000 ms still on it.
#[tokio::test]
#[ignore = "waits fifteen and a half minutes of real time"]
async fn a_turn_kept_past_its_time_is_settled_expired_and_the_member_that_denied_from_the_start_is_restored()
 {
    let restarted = a_restart(Kept::PastTheKeptTime, Denied::FromTheFirstLaunch).await;
    for (name, held_in) in [DESK, WARDEN].into_iter().zip(&restarted.held_in) {
        assert_eq!(
            after_the_restart(&restarted, name, held_in).await,
            AfterTheRestart::restored_with_its_turn_expired(),
            "the {name} after the restart"
        );
    }
    the_deny_holds_at_the_mounted_tool(&restarted).await;
    shut_down(&restarted.host, &[]).await;
}
