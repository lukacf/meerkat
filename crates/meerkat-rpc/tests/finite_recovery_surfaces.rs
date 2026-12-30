//! Constructed cold-recovery candidates through the real RPC and Mob doors.
//!
//! Finite-routing atoms are not stored in the lifecycle carrier. The scoped
//! hook changes the candidate immediately before the production validator;
//! these rows do not claim that durable bytes can encode that overlap. Normal
//! cold convergence may write before validation. We check that the refused
//! candidate publishes no registration or input and performs no model/tool
//! work, with connected positive controls that actually execute the shell.

#![cfg(all(feature = "mob", any(target_os = "linux", target_os = "macos")))]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use meerkat::{AgentBuildConfig, AgentFactory};
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::{Config, MemoryConfigStore, Message, SessionId, StopReason};
use meerkat_rpc::router::{MethodRouter, NotificationSink};
use meerkat_rpc::session_runtime::SessionRuntime;
use meerkat_runtime::RuntimeStore as _;
use meerkat_runtime::meerkat_machine::dsl::{
    MeerkatMachineAuthority as Authority, MeerkatMachineInput as Input,
    MeerkatMachineMutator as Mutator, MeerkatMachineState as State, TargetReasoningEffortVerdict,
};
use meerkat_runtime::meerkat_machine::recovery_candidate_test_support::RecoveryCandidateHook;
use serde_json::{Value, json};

const MODEL: &str = "claude-sonnet-4-6";
const FINITE_MODEL: &str = "claude-opus-4-8";
const INVARIANT: &str = "finite_pending_switch_excludes_active_turn";
const WAIT: Duration = Duration::from_secs(30);

#[derive(Default)]
struct ProviderProbe {
    requests: AtomicUsize,
    tool_requests: AtomicUsize,
}

#[async_trait]
impl LlmClient for ProviderProbe {
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        let answered = request
            .messages
            .iter()
            .any(|message| matches!(message, Message::ToolResults { .. }));
        let mut events = Vec::new();
        let stop_reason = if answered {
            events.push(Ok(LlmEvent::TextDelta {
                delta: "recovered and served".into(),
                meta: None,
            }));
            StopReason::EndTurn
        } else {
            self.tool_requests.fetch_add(1, Ordering::SeqCst);
            events.push(Ok(LlmEvent::ToolCallComplete {
                id: "finite-recovery-shell".into(),
                name: "shell".into(),
                args: json!({"command":"printf done > tool-was-run","timeout_secs":10}),
                meta: None,
            }));
            StopReason::ToolUse
        };
        events.push(Ok(LlmEvent::UsageUpdate {
            usage: meerkat_core::TurnUsage::host_declared(
                meerkat_core::Provider::Anthropic,
                &request.model,
                meerkat_core::Usage::default(),
            ),
        }));
        events.push(Ok(LlmEvent::Done {
            outcome: LlmDoneOutcome::success(stop_reason),
        }));
        Box::pin(futures::stream::iter(events))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Other
    }
    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

struct Fixture {
    temp: tempfile::TempDir,
    runtime: Arc<SessionRuntime>,
    router: MethodRouter,
    store: Arc<meerkat_runtime::InMemoryRuntimeStore>,
    client: Arc<ProviderProbe>,
    session_id: SessionId,
    mob_id: String,
}

fn runtime(
    root: &std::path::Path,
    sessions: Arc<meerkat_store::MemoryStore>,
    store: Arc<meerkat_runtime::InMemoryRuntimeStore>,
    blobs: Arc<meerkat_store::MemoryBlobStore>,
    client: &Arc<ProviderProbe>,
) -> Arc<SessionRuntime> {
    let project = root.join("project");
    for directory in ["project", "sessions", "runtime", "user", "context"] {
        std::fs::create_dir_all(root.join(directory)).unwrap();
    }
    let factory = AgentFactory::new(root.join("sessions"))
        .project_root(project)
        .runtime_root(root.join("runtime"))
        .user_config_root(root.join("user"))
        .context_root(root.join("context"))
        .shell(true);
    let mut config = Config::default();
    config.shell.program = "sh".into();
    config.shell.security_mode = meerkat_core::types::SecurityMode::Unrestricted;
    let runtime = Arc::new(
        SessionRuntime::new(
            factory,
            config,
            8,
            meerkat::PersistenceBundle::new(sessions, store, blobs).unwrap(),
            NotificationSink::noop(),
        )
        .unwrap(),
    );
    runtime.set_default_llm_client(Some(client.clone()));
    runtime
}

impl Fixture {
    async fn new() -> Self {
        Self::new_seeded(false).await
    }

    async fn new_seeded(mob_member: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let sessions = Arc::new(meerkat_store::MemoryStore::new());
        let store = Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
        let blobs = Arc::new(meerkat_store::MemoryBlobStore::new());
        let client = Arc::new(ProviderProbe::default());
        let seed = runtime(
            temp.path(),
            sessions.clone(),
            store.clone(),
            blobs.clone(),
            &client,
        );
        let mob_id = format!("finite-recovery-{}", SessionId::new());
        let session_id = if mob_member {
            let mob = make_mob(&seed, &client, &mob_id).await;
            mob.spawn_spec(
                meerkat_mob::SpawnMemberSpec::new("worker", "finite-worker")
                    .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven),
            )
            .await
            .unwrap();
            let id = mob
                .resolve_bridge_session_id(&meerkat_mob::AgentIdentity::from("finite-worker"))
                .await
                .unwrap();
            mob.shutdown().await.unwrap();
            drop(mob);
            id
        } else {
            seed.create_or_resume_session_without_turn(
                AgentBuildConfig::new(MODEL),
                None,
                None,
                Default::default(),
            )
            .await
            .expect("seed a committed session without running the provider")
        };
        seed.try_shutdown().await.expect("finish the old runtime");
        drop(seed);
        let runtime = runtime(temp.path(), sessions, store.clone(), blobs, &client);
        let router = MethodRouter::new(
            runtime.clone(),
            Arc::new(MemoryConfigStore::new(
                Config::default(),
                meerkat_models::canonical(),
            )),
            NotificationSink::noop(),
        )
        .unwrap();
        assert_eq!(client.requests.load(Ordering::SeqCst), 0);
        assert!(
            !runtime
                .runtime_adapter()
                .contains_session(&session_id)
                .await
        );
        Self {
            temp,
            runtime,
            router,
            store,
            client,
            session_id,
            mob_id,
        }
    }

    async fn call(&self, method: &str, params: Value) -> Value {
        let request = serde_json::from_value(json!({
            "jsonrpc":"2.0", "id":1, "method":method, "params":params,
        }))
        .unwrap();
        let response = tokio::time::timeout(WAIT, self.router.dispatch(request))
            .await
            .expect("outer request finishes")
            .expect("request has a response");
        serde_json::to_value(response).unwrap()
    }

    async fn turn(&self) -> Value {
        self.call(
            "turn/start",
            json!({"session_id":self.session_id.to_string(),"prompt":"run the fixture tool"}),
        )
        .await
    }

    async fn assert_nothing_admitted_or_executed(&self) {
        assert_eq!(
            self.client.requests.load(Ordering::SeqCst),
            0,
            "no provider stream"
        );
        assert_eq!(
            self.client.tool_requests.load(Ordering::SeqCst),
            0,
            "no tool request"
        );
        assert!(
            !self.temp.path().join("project/tool-was-run").exists(),
            "no shell effect"
        );
        assert!(
            !self
                .runtime
                .runtime_adapter()
                .contains_session(&self.session_id)
                .await,
            "invalid candidate never publishes a registration"
        );
        let inputs = self
            .store
            .load_input_states(&meerkat_runtime::LogicalRuntimeId::for_session(
                &self.session_id,
            ))
            .await
            .unwrap();
        assert!(
            inputs.is_empty(),
            "invalid candidate admits no input: {inputs:?}"
        );
    }

    fn assert_provider_and_tool_ran(&self) {
        assert_eq!(self.client.requests.load(Ordering::SeqCst), 2);
        assert_eq!(self.client.tool_requests.load(Ordering::SeqCst), 1);
        assert_eq!(
            std::fs::read_to_string(self.temp.path().join("project/tool-was-run")).unwrap(),
            "done"
        );
    }

    async fn close(self) {
        drop(self.router);
        tokio::time::timeout(WAIT, self.runtime.try_shutdown())
            .await
            .unwrap()
            .unwrap();
        drop(self.runtime);
        drop(self.temp);
    }

    async fn mob(&self) -> meerkat_mob::MobHandle {
        make_mob(&self.runtime, &self.client, &self.mob_id).await
    }

    fn resume_spec(&self) -> meerkat_mob::SpawnMemberSpec {
        meerkat_mob::SpawnMemberSpec::new("worker", "finite-worker")
            .with_resume_bridge_session_id(self.session_id.clone())
            .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven)
    }

    async fn mob_turn(&self, mob: &meerkat_mob::MobHandle) {
        let member = mob
            .member(&meerkat_mob::AgentIdentity::from("finite-worker"))
            .await
            .unwrap();
        tokio::time::timeout(
            WAIT,
            member.internal_turn("run the fixture tool".to_owned()),
        )
        .await
        .unwrap()
        .unwrap();
        self.assert_provider_and_tool_ran();
    }
}

async fn make_mob(
    runtime: &Arc<SessionRuntime>,
    client: &Arc<ProviderProbe>,
    mob_id: &str,
) -> meerkat_mob::MobHandle {
    let definition: meerkat_mob::MobDefinition = serde_json::from_value(json!({
        "id": mob_id,
        "profiles": {"worker": {
            "model": MODEL, "tools": {"comms": true, "shell": true},
            "runtime_mode": "turn_driven"
        }}
    }))
    .unwrap();
    meerkat_mob::MobBuilder::new(definition, meerkat_mob::MobStorage::in_memory())
        .with_session_service(runtime.session_service())
        .with_default_llm_client(client.clone())
        .create()
        .await
        .unwrap()
}

fn routing_candidate(state: &mut State, remaining: u64, invalid: bool) {
    let mut authority = Authority::recover_from_state(state.clone()).unwrap();
    let mut apply = |input| {
        Mutator::apply(&mut authority, input).unwrap();
    };
    apply(Input::SetModelRoutingBaseline {
        baseline_model: MODEL.into(),
        realtime_capable: false,
    });
    apply(Input::RequestFiniteSwitchTurn {
        request_id: "finite-fixture".into(),
        target_model: FINITE_MODEL.into(),
        turns: remaining,
        target_realtime_capable: false,
        requires_approval: false,
        approval_available: false,
        approval_denied: false,
        approval_reason: None,
        realtime_detach_allowed: false,
        target_carries_transcript: true,
        target_reasoning_effort: Some(TargetReasoningEffortVerdict::NoHeldEffort),
        inspected_current_identity: None,
    });
    apply(Input::AdmitModelRoutingAssistantTurn);
    apply(Input::RequestUntilChangedSwitchTurn {
        request_id: "until-changed-fixture".into(),
        target_model: MODEL.into(),
        target_realtime_capable: false,
        requires_approval: false,
        approval_available: false,
        approval_denied: false,
        approval_reason: None,
        realtime_detach_allowed: false,
        target_carries_transcript: true,
        target_reasoning_effort: Some(TargetReasoningEffortVerdict::NoHeldEffort),
        inspected_current_identity: None,
    });
    *state = authority.state().clone();
    if invalid {
        // The sole corruption: change the legitimate pending until-changed
        // request into a pending finite request beside an active override.
        state.model_routing_pending_switch_turns = Some(remaining);
    }
}

fn assert_receipt(hook: &RecoveryCandidateHook, id: &SessionId, invalid: bool) {
    let receipt = hook
        .observation()
        .expect("actual recovery candidate reached the validator");
    assert_eq!(&receipt.session_id, id);
    eprintln!(
        "actual recovery candidate: session={id} phase={:?} epoch={:?} pending={:?} finite_count={:?} active_override={:?}",
        receipt.before.lifecycle_phase,
        receipt.before.active_runtime_epoch_id,
        receipt.after.model_routing_pending_switch_request_id,
        receipt.after.model_routing_pending_switch_turns,
        receipt.after.model_routing_turn_override_id,
    );
    assert_eq!(receipt.before.session_id, receipt.after.session_id);
    assert_eq!(
        receipt.before.active_runtime_epoch_id,
        receipt.after.active_runtime_epoch_id
    );
    assert_eq!(
        receipt.before.lifecycle_phase,
        receipt.after.lifecycle_phase
    );
    assert!(
        receipt
            .after
            .model_routing_pending_switch_request_id
            .is_some()
    );
    assert!(receipt.after.model_routing_turn_override_id.is_some());
    assert_eq!(
        receipt.after.model_routing_pending_switch_turns.is_some(),
        invalid
    );
}

#[tokio::test]
async fn rpc_refuses_invalid_finite_recovery_before_admission_and_one_shot_retry_serves() {
    for remaining in [1, 2] {
        let fixture = Fixture::new().await;
        let hook = RecoveryCandidateHook::install(fixture.session_id.clone(), move |state| {
            routing_candidate(state, remaining, true);
        })
        .unwrap();
        let answer = fixture.turn().await;
        eprintln!("RPC recovery refusal: {answer}");
        assert_eq!(answer["error"]["code"], -32603, "{answer}");
        assert!(
            answer["error"]["message"]
                .as_str()
                .unwrap()
                .contains(INVARIANT),
            "{answer}"
        );
        assert_receipt(&hook, &fixture.session_id, true);
        fixture.assert_nothing_admitted_or_executed().await;

        // Keep the consumed guard alive. Its fault is one-shot: a real retry
        // recovers the original durable state and reaches the connected spies.
        let retry = fixture.turn().await;
        assert!(retry["error"].is_null(), "{retry}");
        fixture.assert_provider_and_tool_ran();
        assert_receipt(&hook, &fixture.session_id, true);
        drop(hook);
        fixture.close().await;
    }
}

#[tokio::test]
async fn rpc_accepts_until_changed_beside_active_finite_recovery() {
    let fixture = Fixture::new().await;
    let hook = RecoveryCandidateHook::install(fixture.session_id.clone(), |state| {
        routing_candidate(state, 2, false);
    })
    .unwrap();
    let answer = fixture.turn().await;
    assert!(answer["error"].is_null(), "{answer}");
    assert_receipt(&hook, &fixture.session_id, false);
    fixture.assert_provider_and_tool_ran();
    drop(hook);
    fixture.close().await;
}

#[tokio::test]
async fn unused_recovery_hook_is_session_scoped_and_removed_on_drop() {
    let fixture = Fixture::new().await;
    let absent = SessionId::new();
    let hook = RecoveryCandidateHook::install(absent.clone(), |_| {
        panic!("wrong session consumed the hook")
    })
    .unwrap();
    assert!(
        RecoveryCandidateHook::install(absent.clone(), |_| {}).is_err(),
        "duplicate live owner refused"
    );
    let answer = fixture.turn().await;
    assert!(answer["error"].is_null(), "{answer}");
    assert!(hook.observation().is_none());
    fixture.assert_provider_and_tool_ran();
    drop(hook);
    let replacement =
        RecoveryCandidateHook::install(absent, |_| {}).expect("unused drop frees this session key");
    assert!(replacement.observation().is_none());
    drop(replacement);
    fixture.close().await;
}

#[tokio::test]
async fn mob_refuses_invalid_finite_recovery_before_member_admission() {
    for remaining in [1, 2] {
        let fixture = Fixture::new_seeded(true).await;
        let mob = fixture.mob().await;
        let hook = RecoveryCandidateHook::install(fixture.session_id.clone(), move |state| {
            routing_candidate(state, remaining, true);
        })
        .unwrap();
        let refusal = tokio::time::timeout(WAIT, mob.spawn_spec(fixture.resume_spec()))
            .await
            .unwrap()
            .expect_err("Mob resume refuses the invalid candidate");
        eprintln!("Mob recovery refusal: {refusal:?}");
        assert!(refusal.to_string().contains(INVARIANT), "{refusal:?}");
        assert!(
            matches!(refusal, meerkat_mob::MobError::Internal(_)),
            "{refusal:?}"
        );
        assert_receipt(&hook, &fixture.session_id, true);
        fixture.assert_nothing_admitted_or_executed().await;
        assert!(
            mob.get_member(&meerkat_mob::AgentIdentity::from("finite-worker"))
                .await
                .unwrap()
                .is_none(),
            "refused recovery does not admit a Mob member"
        );
        drop(hook);
        tokio::time::timeout(WAIT, mob.shutdown())
            .await
            .unwrap()
            .unwrap();
        drop(mob);
        fixture.close().await;
    }
}

#[tokio::test]
async fn mob_accepts_until_changed_beside_active_finite_recovery_and_runs_real_tool() {
    let fixture = Fixture::new_seeded(true).await;
    let mob = fixture.mob().await;
    let hook = RecoveryCandidateHook::install(fixture.session_id.clone(), |state| {
        routing_candidate(state, 2, false);
    })
    .unwrap();
    tokio::time::timeout(WAIT, mob.spawn_spec(fixture.resume_spec()))
        .await
        .unwrap()
        .unwrap();
    assert_receipt(&hook, &fixture.session_id, false);
    fixture.mob_turn(&mob).await;
    drop(hook);
    tokio::time::timeout(WAIT, mob.shutdown())
        .await
        .unwrap()
        .unwrap();
    drop(mob);
    fixture.close().await;
}
