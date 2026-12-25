#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! A change of an agent's instructions reaches the agent as one appended
//! system instruction at its next run, and nothing rewrites what its
//! conversation already holds.
//!
//! An agent's instructions are part of its spec: a configured agent's come
//! from the host's roster, a store-owned agent's from its row in the mob's
//! identity store. A session's first build puts them into its first prompt,
//! and a resume authors nothing. The identity runtime therefore keeps one
//! operator instruction record per agent whose instructions changed, in the
//! platform's reserved namespace, and Meerkat's mob delivers it: recorded in
//! the agent's session without waking it, applied at the agent's next run
//! start as one appended System entry.
//!
//! Each row boots the gateway's runtime composition on a temporary state
//! directory (persistent stores, the state directory's identity substrate, a
//! roster the row can edit) with a model that records every request it is
//! sent, and reads the agent's durable transcript after each step.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use meerkat_client::{LlmError, LlmEvent, LlmRequest};
use meerkat_contracts::{
    WireInstructionPendingReason, WireInstructionSlotState, WireMemberInstructionSlot,
};
use meerkat_core::Message;
use meerkat_core::types::StopReason;
use meerkat_meta::UnifiedRuntimeBuilder;
use meerkat_meta::identity_creation::{
    IdentityCreationPolicy, IdentityFamilyOptions, InstructionNextSessionReason,
    InstructionOutcome, InstructionsChanged,
};
use meerkat_meta::identity_first::{
    AgentAddressability, AgentIdentity, BoundGovernedInput, DurableAgentSpec, GovernedBindContext,
    GovernedBindError, GovernedBindRefusal, GovernedInputBinder, GovernedInputError,
    GovernedSettlement, IdentityRuntimeError, MutableRosterProvider,
};
use meerkat_mob::{MobDefinition, ProfileName};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

#[path = "support/custody_wait.rs"]
mod custody_wait;
#[path = "meta_instruction_append/instruction_origin.rs"]
mod instruction_origin;
#[path = "support/llm_usage.rs"]
mod llm_usage;

/// The agent the host's configuration declares.
const CONFIGURED: &str = "host-a";
/// The agent a row creates at run time, store-owned.
const CREATED: &str = "keeper";
/// The namespace of the records the identity runtime keeps.
const NAMESPACE: &str = "meerkat.identity.instructions";
/// The first line of an operator instruction entry row.
const ENTRY_HEADER: &str = "[meerkat-operator-instructions-v1]";
/// What a record that carries a text starts with.
const TEXT_PREAMBLE: &str = "This is the current, complete text of your standing instructions \
for this role. It replaces every earlier version of them in this conversation, including the \
version in your first prompt. The rest of your system prompt is unchanged.";
/// The whole body of a record that carries no text.
const WITHDRAWN_BODY: &str = "Your standing instructions for this role have been withdrawn. \
Every earlier version of them in this conversation, including the version in your first prompt, \
no longer applies. The rest of your system prompt is unchanged.";
/// A turn whose content holds this waits for the row's release.
const HOLD: &str = "HOLD-THIS-RUN";
/// A turn whose content holds this calls `fork_off` once.
const FORK_OFF: &str = "CALL-FORK-OFF";
/// The member a `fork_off` call names, and the task it hands it.
const FORK_CHILD: &str = "fork-child";
const FORK_TASK: &str = "FORK-TASK-MARKER: carry on";
/// Bounds a failure only; a passing row never waits for it.
const TURN_BOUND: Duration = Duration::from_secs(90);

static NEXT_MOB: AtomicU64 = AtomicU64::new(0);

fn definition(mob_id: &str) -> MobDefinition {
    MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "{mob_id}"

[profiles.worker]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true

[profiles.prefix]
model = "gemini-3.5-flash"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.prefix.tools]
comms = true

[profiles.forker]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.forker.tools]
comms = true
mob = true
"#
    ))
    .expect("parse the definition")
}

fn fresh_mob_id() -> String {
    format!(
        "meta-instruction-append-{}-{}",
        std::process::id(),
        NEXT_MOB.fetch_add(1, Ordering::Relaxed)
    )
}

fn text(sections: &[&str]) -> Vec<String> {
    sections.iter().map(ToString::to_string).collect()
}

/// The change of `identity`'s instructions from `previous` to `current`, as
/// an update's commit states it.
fn changed(identity: &str, previous: Vec<String>, current: Vec<String>) -> InstructionsChanged {
    InstructionsChanged::between(identity, previous, current).expect("the two texts differ")
}

/// The configured agent's spec with `instructions`, on `profile`.
fn spec_on(profile: &str, instructions: &[&str]) -> DurableAgentSpec {
    DurableAgentSpec {
        identity: AgentIdentity::parse(CONFIGURED).unwrap(),
        profile: ProfileName::from(profile),
        addressability: AgentAddressability::Addressable,
        display_name: None,
        labels: BTreeMap::new(),
        context: None,
        additional_instructions: text(instructions),
        initial_message: None,
        runtime_mode_override: None,
        backend: None,
        binding: None,
        placement: None,
    }
}

fn configured_spec(instructions: &[&str]) -> DurableAgentSpec {
    spec_on("worker", instructions)
}

/// The store-owned agent's spec with `instructions`.
fn created_spec(instructions: &[&str]) -> meerkat_mob::CreatedIdentitySpec {
    created_spec_on("worker", instructions)
}

/// The store-owned agent's spec with `instructions`, on `profile`.
fn created_spec_on(profile: &str, instructions: &[&str]) -> meerkat_mob::CreatedIdentitySpec {
    meerkat_mob::CreatedIdentitySpec::new(CREATED, profile)
        .with_additional_instructions(text(instructions))
}

fn controller() -> meerkat_core::ControllerModelSelection {
    meerkat_core::ControllerModelSelection::new(
        meerkat_core::SessionLlmIdentity {
            model: "gpt-5.5".into(),
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        },
        serde_json::from_value(
            serde_json::json!({"realm": "meta-instruction-append", "account": "recording"}),
        )
        .expect("nonsecret identity of the fixture transport"),
        "recording-profile".into(),
        "recording-transport".into(),
    )
}

/// The members' model: each request's last message (past Core's system
/// notices) is sent on the row's channel, each whole request is kept, and
/// every request answers. A request whose last message holds [`HOLD`] waits
/// until the row releases it; one that holds [`FORK_OFF`] answers with that
/// tool call once.
#[derive(Clone)]
struct RecordingClient {
    asked: mpsc::UnboundedSender<String>,
    requests: Arc<Mutex<Vec<Value>>>,
    released: watch::Receiver<bool>,
}

impl meerkat_client::LlmClient for RecordingClient {
    fn controller_model_selection(&self) -> Option<meerkat_core::ControllerModelSelection> {
        Some(controller())
    }

    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
        self.requests
            .lock()
            .unwrap()
            .push(serde_json::to_value(request).unwrap_or_default());
        let last = request
            .messages
            .iter()
            .rev()
            .find(|message| !matches!(message, Message::SystemNotice(_)))
            .map(|last| serde_json::to_string(last).unwrap_or_default())
            .unwrap_or_default();
        let held = last.contains(HOLD);
        // A turn asked to fork answers with that one tool call, then ends.
        let answered = matches!(request.messages.last(), Some(Message::ToolResults { .. }));
        let call = if answered {
            None
        } else if last.contains(FORK_OFF) {
            Some((
                "fork_off",
                serde_json::json!({"member_id": FORK_CHILD, "task": FORK_TASK}),
            ))
        } else {
            None
        };
        let _ = self.asked.send(last);
        let [usage, done] = llm_usage::usage_then_done(
            request,
            meerkat::Provider::OpenAI,
            if call.is_some() {
                StopReason::ToolUse
            } else {
                StopReason::EndTurn
            },
        );
        let mut released = self.released.clone();
        Box::pin(async_stream::stream! {
            if held {
                let _ = released.wait_for(|released| *released).await;
            }
            if let Some((name, args)) = call {
                yield Ok(LlmEvent::ToolCallComplete {
                    id: format!("call-{name}"),
                    name: name.to_string(),
                    args,
                    meta: None,
                });
            } else {
                yield Ok(LlmEvent::TextDelta { delta: "noted".to_string(), meta: None });
            }
            yield Ok(usage);
            yield Ok(done);
        })
    }

    fn provider(&self) -> meerkat::Provider {
        meerkat::Provider::OpenAI
    }

    fn health_check<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn std::future::Future<Output = Result<(), LlmError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(()) })
    }
}

/// One booted gateway runtime and what its members' model was asked.
struct Rig {
    runtime: meerkat_meta::UnifiedRuntime,
    /// The state directory the runtime was booted on.
    state: PathBuf,
    roster: Arc<MutableRosterProvider>,
    asked: mpsc::UnboundedReceiver<String>,
    requests: Arc<Mutex<Vec<Value>>>,
    release: watch::Sender<bool>,
}

/// Boot the gateway's runtime composition on `state` for the mob `mob_id`
/// with `roster` as the host's configuration.
async fn boot(state: &Path, mob_id: &str, roster: Vec<DurableAgentSpec>) -> Rig {
    boot_with(state, mob_id, roster, |builder| builder).await
}

/// [`boot`] with `configure` applied to the builder.
async fn boot_with(
    state: &Path,
    mob_id: &str,
    roster: Vec<DurableAgentSpec>,
    configure: impl FnOnce(UnifiedRuntimeBuilder) -> UnifiedRuntimeBuilder,
) -> Rig {
    let (asked_tx, asked) = mpsc::unbounded_channel();
    let (release, released) = watch::channel(false);
    let requests = Arc::new(Mutex::new(Vec::new()));
    let roster = Arc::new(MutableRosterProvider::new(roster));
    let builder = UnifiedRuntimeBuilder::default()
        .definition(definition(mob_id))
        .persistent_state(state)
        .continuity_from_state_dir(state)
        .await
        .expect("open the state-dir identity substrate")
        .roster_provider(roster.clone())
        .identity_runtime_instance_id("meta-instruction-append")
        .default_llm_client(Arc::new(RecordingClient {
            asked: asked_tx,
            requests: Arc::clone(&requests),
            released,
        }));
    let runtime = Box::pin(configure(builder).build())
        .await
        .expect("build the gateway-shaped UnifiedRuntime");
    Rig {
        runtime,
        state: state.to_path_buf(),
        roster,
        asked,
        requests,
        release,
    }
}

fn operation(name: &str) -> meerkat_mob::IdentityOperation {
    meerkat_mob::IdentityOperation::new(
        name,
        meerkat_core::approval::decision::Sha256Digest::of(name.as_bytes()).as_str(),
    )
}

fn allow() -> meerkat_mob::IdentityChangeConsentInput<'static> {
    meerkat_mob::IdentityChangeConsentInput::Policy(meerkat_mob::IdentityPolicyOutcome::Allow)
}

fn host() -> meerkat_mob::IdentityChangeRequesterInput {
    meerkat_mob::IdentityChangeRequesterInput::host("console")
}

/// The operator instruction entry rows among `messages`, each as its
/// content.
fn entries(messages: &[Value]) -> Vec<String> {
    messages
        .iter()
        .filter(|message| message["role"] == "system")
        .filter_map(|message| message["content"].as_str())
        .filter(|content| content.starts_with(ENTRY_HEADER))
        .map(ToString::to_string)
        .collect()
}

/// The body a record of `sections` carries.
fn body_of(sections: &[&str]) -> String {
    format!("{TEXT_PREAMBLE}\n\n{}", sections.join("\n\n"))
}

/// Whether `entry`, an entry row with one change, carries exactly `body`:
/// the row ends with the body's length, an empty line, the body and a line
/// end.
fn carries_body(entry: &str, body: &str) -> bool {
    entry.ends_with(&format!("body_bytes={}\n\n{body}\n", body.len()))
}

/// Whether `entry` carries the whole text `sections` under the preamble.
fn carries(entry: &str, sections: &[&str]) -> bool {
    carries_body(entry, &body_of(sections))
}

impl Rig {
    /// One JSON-RPC call through the dispatcher the stdio gateway serves.
    async fn rpc(&self, method: &str, params: Value) -> Value {
        let ctx = meerkat_meta::rpc::IdentityFirstContext {
            runtime: self
                .runtime
                .identity_runtime()
                .expect("identity runtime installed"),
            roster_provider: self.roster.clone(),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: None,
            transcript_edit_service: None,
            compaction_floors: None,
        };
        let raw = meerkat_meta::handle_unified_rpc_json(
            &self.runtime,
            &json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string(),
            Duration::from_mins(1),
            None,
            Some(&ctx),
        )
        .await;
        serde_json::from_str(&raw).expect("json-rpc response")
    }

    /// Wait until a member's turn is asked `marker`; `false` when none is
    /// within the bound.
    async fn asked(&mut self, marker: &str) -> bool {
        tokio::time::timeout(TURN_BOUND, async {
            while let Some(asked) = self.asked.recv().await {
                if asked.contains(marker) {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap_or(false)
    }

    /// Send `marker` to `identity` and wait until its turn was asked it and
    /// the turn's rows are in the agent's durable transcript.
    async fn turn(&mut self, identity: &str, marker: &str) {
        let sent = self
            .rpc(
                "meta/send",
                json!({"identity": identity, "content": marker}),
            )
            .await;
        assert!(sent["error"].is_null(), "the send is admitted: {sent:#?}");
        assert!(self.asked(marker).await, "the turn is asked {marker}");
        self.settled(identity, marker).await;
    }

    /// Wait until `identity`'s durable transcript holds `marker` and the
    /// assistant row that answers it.
    async fn settled(&self, identity: &str, marker: &str) {
        let deadline = tokio::time::Instant::now() + TURN_BOUND;
        loop {
            let transcript = self.transcript(identity).await;
            let asked = transcript
                .iter()
                .position(|row| row["role"] == "user" && row.to_string().contains(marker));
            if asked.is_some_and(|asked| {
                transcript[asked..]
                    .iter()
                    .any(|row| row["role"] == "block_assistant")
            }) {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the turn asked {marker} is in {identity}'s transcript: {transcript:#?}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The first whole model request whose last message holds `marker`.
    fn request_asked(&self, marker: &str) -> Value {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .find(|request| {
                request["messages"]
                    .as_array()
                    .and_then(|messages| {
                        messages
                            .iter()
                            .rev()
                            .find(|message| message["role"] != "system_notice")
                    })
                    .is_some_and(|last| last.to_string().contains(marker))
            })
            .cloned()
            .unwrap_or_else(|| panic!("a model request asked {marker}"))
    }

    /// The messages of the model request that asked `marker`.
    fn request_messages(&self, marker: &str) -> Vec<Value> {
        self.request_asked(marker)["messages"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    fn mob(&self) -> meerkat_mob::MobHandle {
        self.runtime.mob_handle()
    }

    fn member(name: &str) -> meerkat_mob::AgentIdentity {
        meerkat_meta::member_comms_id::mob_member_id(name)
    }

    /// Whether Core holds `name`'s member without a loaded session.
    fn dormant(&self, name: &str) -> bool {
        self.mob().member_unmaterialized(&Self::member(name))
    }

    /// The rows of `name`'s durable transcript, as its store holds them.
    async fn transcript(&self, name: &str) -> Vec<Value> {
        let session_id = self
            .mob()
            .resolve_bridge_session_id(&Self::member(name))
            .await
            .expect("the member has a session binding");
        let session = self
            .runtime
            .mob_runtime()
            .session_service()
            .expect("the mob's session service")
            .load_persisted_session_tolerating_tail(&session_id)
            .await
            .expect("the session reads")
            .expect("the session is stored");
        session
            .messages()
            .iter()
            .map(|message| serde_json::to_value(message).expect("a transcript row"))
            .collect()
    }

    /// `meta/instruction_status` for `name`'s slot and member.
    async fn status(&self, name: &str) -> Value {
        let status = self
            .rpc(
                "meta/instruction_status",
                json!({"namespace": NAMESPACE, "key": name, "identity": name}),
            )
            .await;
        assert!(status["error"].is_null(), "the status reads: {status:#?}");
        status["result"].clone()
    }

    /// The mob's record of `name`'s instructions, if it holds one.
    async fn record(&self, name: &str) -> Option<Value> {
        self.status(name).await["desired"]
            .as_array()
            .and_then(|records| records.first().cloned())
    }

    /// The session's view of this agent's own standing instructions.
    async fn instruction_slot(&self, name: &str) -> WireMemberInstructionSlot {
        let status = self.status(name).await;
        let member = &status["members"][0];
        assert_eq!(member["identity"], name, "{status:#}");
        assert_eq!(member["effective_read"]["status"], "ok", "{status:#}");
        let [slot]: [WireMemberInstructionSlot; 1] =
            serde_json::from_value(member["slots"].clone()).expect("the one requested slot");
        assert_eq!(slot.namespace.as_str(), NAMESPACE);
        assert_eq!(slot.key.as_str(), name);
        slot
    }

    /// Wait until `name`'s session recorded the mob's current snapshot.
    async fn recorded(&self, name: &str) {
        let deadline = tokio::time::Instant::now() + TURN_BOUND;
        loop {
            let status = self.status(name).await;
            if status["members"][0]["delivery"]["state"]["state"] == "current" {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{name}'s session records its snapshot: {status:#?}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// How many operator instruction slots are in effect in `name`'s durable
    /// conversation, as Meerkat reads its entry rows.
    async fn slots_in_effect(&self, name: &str) -> usize {
        let session_id = self
            .mob()
            .resolve_bridge_session_id(&Self::member(name))
            .await
            .expect("the member has a session binding");
        let session = self
            .runtime
            .mob_runtime()
            .session_service()
            .expect("the mob's session service")
            .load_persisted_session_tolerating_tail(&session_id)
            .await
            .expect("the session reads")
            .expect("the session is stored");
        meerkat_core::effective_operator_instructions(session.id(), session.messages())
            .expect("the conversation's entry rows are well formed")
            .active_count()
    }

    /// Wait until `member`, a member that is no agent of the roster (a
    /// fork), recorded the mob's current snapshot: its row on the status
    /// page of `name`'s slot.
    async fn member_recorded(&self, name: &str, member: &str) {
        let deadline = tokio::time::Instant::now() + TURN_BOUND;
        loop {
            let status = self
                .rpc(
                    "meta/instruction_status",
                    json!({"namespace": NAMESPACE, "key": name}),
                )
                .await;
            assert!(status["error"].is_null(), "the status reads: {status:#?}");
            let current = status["result"]["members"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|row| row["identity"] == member)
                .any(|row| row["delivery"]["state"]["state"] == "current");
            if current {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{member}'s session records its snapshot: {status:#?}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Edit the configured agent's instructions in the host's configuration
    /// and run the roster pass a host's refresh runs.
    async fn configure(&self, instructions: &[&str]) {
        self.roster.upsert(configured_spec(instructions));
        self.roster_pass().await;
    }

    async fn roster_pass(&self) {
        self.runtime
            .identity_first_context()
            .expect("identity-first context installed")
            .refresh_desired_topology()
            .await
            .expect("the roster pass runs");
    }

    /// `meta/reset` of `name`: its next life starts on a fresh conversation.
    async fn reset(&self, name: &str) {
        let reset = self.rpc("meta/reset", json!({"identity": name})).await;
        assert!(
            reset["error"].is_null(),
            "the reset is carried out: {reset:#?}"
        );
    }

    /// Create the store-owned agent with `instructions` through Core.
    async fn create(&self, instructions: &[&str]) {
        self.create_spec(created_spec(instructions)).await;
    }

    /// Create the store-owned agent from `spec` through Core.
    async fn create_spec(&self, spec: meerkat_mob::CreatedIdentitySpec) {
        let created = self
            .mob()
            .create_store_owned_identities(
                meerkat_mob::StoreOwnedIdentityCreate::new(
                    operation(&format!("create-{CREATED}")),
                    host(),
                    vec![meerkat_mob::CreatedIdentityRequest::new(spec)],
                ),
                allow(),
            )
            .await
            .map(|created| created.change);
        assert!(
            matches!(
                created,
                Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
            ),
            "Core creates {CREATED}: {created:?}"
        );
    }

    /// Change the store-owned agent's row from `previous` to `current`
    /// through Core's update, as operation `name`.
    async fn update(&self, name: &str, previous: &[&str], current: &[&str]) {
        self.update_spec(name, created_spec(previous), created_spec(current))
            .await;
    }

    /// Change the store-owned agent's row from `previous` to `current`
    /// through Core's update, as operation `name`.
    async fn update_spec(
        &self,
        name: &str,
        previous: meerkat_mob::CreatedIdentitySpec,
        current: meerkat_mob::CreatedIdentitySpec,
    ) {
        let digest = previous.spec_digest().expect("the row's digest");
        let updated = self
            .mob()
            .update_store_owned_identity(
                meerkat_mob::StoreOwnedIdentityUpdate::new(
                    operation(name),
                    host(),
                    current,
                    digest,
                ),
                allow(),
            )
            .await
            .map(|updated| updated.change);
        assert!(
            matches!(
                updated,
                Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
            ),
            "Core updates {CREATED}: {updated:?}"
        );
    }

    /// What the update of the store-owned agent's row from `previous` to
    /// `current` calls after its commit.
    async fn after_update(&self, previous: &[&str], current: &[&str]) -> InstructionOutcome {
        self.runtime
            .identity_runtime()
            .expect("identity runtime installed")
            .after_update(
                &self.mob(),
                &changed(CREATED, text(previous), text(current)),
            )
            .await
    }

    async fn shutdown(self) {
        let _ = self.runtime.shutdown().await;
    }

    /// Shut down before a reopen over the same state directory in this
    /// process: stand the durable child root down, bounded, until it is
    /// released; then drop this lifetime's handles and wait, bounded, until
    /// its execution custody is released (`support/custody_wait.rs`). The
    /// shutdown's report must say the teardown settled: the mob's part
    /// before the root is stood down again, the whole report, with the
    /// root's last outcome, before the wait.
    async fn shutdown_for_reopen(mut self) {
        let mut report = self.runtime.shutdown().await;
        custody_wait::mob_teardown_settled(&report);
        let mut outcome = report.child_mob_stand_down.clone();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !child_root_released(&outcome) && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(100)).await;
            outcome = self
                .runtime
                .mob_runtime()
                .stand_down_child_mobs(deadline)
                .await;
        }
        assert!(
            child_root_released(&outcome),
            "the durable child root is released before the reopen: {outcome:?}"
        );
        report.child_mob_stand_down = outcome;
        custody_wait::teardown_settled(&report);
        let state = std::mem::take(&mut self.state);
        drop(self);
        custody_wait::predecessor_custody_released(&state).await;
    }
}

fn child_root_released(outcome: &meerkat_meta::ChildMobStandDownOutcome) -> bool {
    matches!(
        outcome,
        meerkat_meta::ChildMobStandDownOutcome::Released { .. }
            | meerkat_meta::ChildMobStandDownOutcome::NotConfigured
    )
}

/// The wait a reopen makes (`support/custody_wait.rs`) lasts until nothing
/// holds the execution custody: a shared lock on the custody file, released
/// a while later from another thread, keeps the wait until that release. With
/// no holder the wait returns at once.
///
/// What the row asserts is chosen by what the wait's own readings saw, which
/// the wait reports, and by nothing else. A wait that read the holder and
/// then three free readings in a row must have lasted the whole hold, by the
/// row's own clock against the 400 ms it holds the lock. That is the proof
/// that the wait lasts until the release, and it fails when the wait reports
/// a release the row has not made. That such a wait ends once the lock is
/// free is its own report: it ended on its free readings, and a wait that
/// still names a holder at its bound says so and fails the row. A wait that
/// read no holder must have returned at once: it made no pause between its
/// readings, which the wait counts where it pauses. That outcome, and a wait
/// that could not make a reading, prove nothing of the release: where the
/// kernel's lock table cannot name the file (btrfs subvolumes, overlayfs)
/// nothing can be read, and one reading can skip a held entry (the kernel
/// hands the table out a page at a time and resumes by position). Such a run
/// passes and says so in a printed line.
///
/// The three readings made before the wait are printed and decide nothing:
/// beside a wait that read no holder they tell whether a reading could name
/// the holder here.
///
/// No assertion is an upper bound on elapsed time: "at once" is that the
/// wait made no pause, which a host that is slow over the lock table does
/// not change. The times are printed.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_reopen_waits_until_the_execution_custody_is_released() {
    use custody_wait::CustodyWait;

    const HELD_FOR: Duration = Duration::from_millis(400);
    /// The readings of the lock table printed before the wait, as many as
    /// the wait asks free in a row.
    const TABLE_READINGS: usize = 3;
    /// What one reading said: a failed read is also a custody file whose
    /// metadata could not be read.
    fn reading_words(reading: Option<bool>) -> &'static str {
        match reading {
            Some(true) => "named a holder",
            Some(false) => "named none",
            None => "the read failed",
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let mut custody = temp
        .path()
        .join(meerkat_meta::storage_layout::RUNTIME_DB_FILE_NAME)
        .into_os_string();
    custody.push(".execution-custody");
    let held = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&custody)
        .expect("create the custody file");
    held.lock_shared()
        .expect("hold the custody as a hosted runtime does");
    let readings: [Option<bool>; TABLE_READINGS] =
        std::array::from_fn(|_| custody_wait::custody_holder_named(Path::new(&custody)));
    let before = readings.map(reading_words).join(", ");
    eprintln!("the lock table's readings of the held custody before the wait: {before}");

    let started = std::time::Instant::now();
    let release = std::thread::spawn(move || {
        std::thread::sleep(HELD_FOR);
        drop(held);
    });
    let (outcome, pauses) = custody_wait::predecessor_custody_wait_counted(temp.path()).await;
    let waited = started.elapsed();
    eprintln!(
        "the wait's own outcome: {outcome:?} ({}) after {waited:?} and {pauses} pauses",
        outcome_words(outcome)
    );
    match outcome {
        // The wait ended on its free readings, not at its bound: that is
        // what this outcome says, and a host's speed does not change it.
        CustodyWait::HeldThenReleased => assert!(
            waited >= HELD_FOR,
            "the wait ended after {waited:?}, before the holder released"
        ),
        CustodyWait::NeverSeen => {
            assert_eq!(
                pauses, 0,
                "a wait that read no holder paused {pauses} times, so it did not return at \
                 once ({waited:?} after the row's clock started)"
            );
            eprintln!("{}", release_not_observed_line(outcome, waited, &before));
        }
        CustodyWait::Unavailable => {
            eprintln!("{}", release_not_observed_line(outcome, waited, &before));
        }
        CustodyWait::TimedOut => panic!(
            "the wait still named a holder at its bound, {waited:?} after its start, though \
             the holder released after {HELD_FOR:?}"
        ),
    }
    release.join().expect("the holder's thread");

    let started = std::time::Instant::now();
    let (outcome, pauses) = custody_wait::predecessor_custody_wait_counted(temp.path()).await;
    let waited = started.elapsed();
    eprintln!(
        "with no holder the wait's own outcome: {outcome:?} ({}) after {waited:?} and \
         {pauses} pauses",
        outcome_words(outcome)
    );
    assert!(
        matches!(outcome, CustodyWait::NeverSeen | CustodyWait::Unavailable),
        "with no holder the wait reported {outcome:?}"
    );
    // At once: the wait did not pause between its readings, whatever each
    // reading took.
    assert_eq!(
        pauses, 0,
        "with no holder the wait paused {pauses} times in {waited:?}, so it did not return \
         at once"
    );
}

/// What a wait saw, in words (`support/custody_wait.rs`).
fn outcome_words(outcome: custody_wait::CustodyWait) -> &'static str {
    match outcome {
        custody_wait::CustodyWait::HeldThenReleased => {
            "a reading named a holder, then three readings in a row named none"
        }
        custody_wait::CustodyWait::NeverSeen => "no reading named a holder",
        custody_wait::CustodyWait::Unavailable => "a reading could not be made",
        custody_wait::CustodyWait::TimedOut => "a holder was still named at the bound",
    }
}

/// The line the custody wait row prints when its wait did not observe the
/// release: what the wait saw instead, what the readings made `before` the
/// wait said (they show a holder the table named and the wait did not read),
/// and that the run proves nothing of the release.
fn release_not_observed_line(
    outcome: custody_wait::CustodyWait,
    waited: Duration,
    before: &str,
) -> String {
    format!(
        "the wait did not observe the release ({}, {} ms after the row's clock started; the \
         readings made before the wait: {before}); this run is no proof that the wait lasts \
         until the release",
        outcome_words(outcome),
        waited.as_millis()
    )
}

/// The control of the wait: on scripted readings, with no lock table and no
/// file, the wait's loop (`support/custody_wait.rs`) reports what those
/// readings were, takes exactly as many as it needs, and pauses once after
/// each reading that names a holder and never after another. A wait that
/// ignored a holder it read would report on the first script that it read
/// none, after three readings, and fail here; so would a wait that paused
/// after a free reading.
#[tokio::test]
async fn a_reopen_wait_reports_what_its_own_readings_saw() {
    use custody_wait::CustodyWait;

    const HELD: Option<bool> = Some(true);
    const FREE: Option<bool> = Some(false);
    const FAILED: Option<bool> = None;
    /// The wait's loop on `script`: what it reported, how many readings it
    /// took, and how many pauses it made. A reading asked past the script's
    /// end is one that could not be made: it ends a wait that asks for it,
    /// and shows in the count.
    async fn wait_on(bound: Duration, script: &[Option<bool>]) -> (CustodyWait, usize, usize) {
        let mut taken = 0;
        let (outcome, pauses) = custody_wait::wait_for_release(bound, || {
            let reading = script.get(taken).copied().unwrap_or(FAILED);
            taken += 1;
            reading
        })
        .await;
        (outcome, taken, pauses)
    }
    let bound = Duration::from_secs(10);

    assert_eq!(
        wait_on(bound, &[HELD, HELD, FREE, FREE, FREE]).await,
        (CustodyWait::HeldThenReleased, 5, 2),
        "a holder read, then three free readings in a row"
    );
    assert_eq!(
        wait_on(bound, &[FREE, FREE, HELD, FREE, FREE, FREE]).await,
        (CustodyWait::HeldThenReleased, 6, 1),
        "a holder read after two free readings is not ignored"
    );
    assert_eq!(
        wait_on(bound, &[HELD, FREE, FREE, HELD, FREE, FREE, FREE]).await,
        (CustodyWait::HeldThenReleased, 7, 2),
        "the free readings count again from zero after a holder"
    );
    assert_eq!(
        wait_on(bound, &[FREE, FREE, FREE]).await,
        (CustodyWait::NeverSeen, 3, 0),
        "three free readings and no holder, with no pause"
    );
    assert_eq!(
        wait_on(bound, &[HELD, FAILED]).await,
        (CustodyWait::Unavailable, 2, 1),
        "a reading that could not be made ends the wait, a holder read before it or not"
    );
    assert_eq!(
        wait_on(bound, &[FAILED]).await,
        (CustodyWait::Unavailable, 1, 0),
        "a first reading that could not be made"
    );
    assert_eq!(
        wait_on(Duration::ZERO, &[HELD]).await,
        (CustodyWait::TimedOut, 1, 0),
        "a holder still named at the bound"
    );

    // The line the row prints for a wait that did not observe the release.
    assert_eq!(
        release_not_observed_line(
            CustodyWait::NeverSeen,
            Duration::from_millis(2),
            "named a holder, named none, the read failed"
        ),
        "the wait did not observe the release (no reading named a holder, 2 ms after the row's \
         clock started; the readings made before the wait: named a holder, named none, the \
         read failed); this run is no proof that the wait lasts until the release"
    );
    assert_eq!(
        release_not_observed_line(
            CustodyWait::Unavailable,
            Duration::from_millis(7),
            "named none, named none, named none"
        ),
        "the wait did not observe the release (a reading could not be made, 7 ms after the \
         row's clock started; the readings made before the wait: named none, named none, \
         named none); this run is no proof that the wait lasts until the release"
    );
}

/// The check a reopen makes of its predecessor's shutdown report
/// (`support/custody_wait.rs`) takes the report of a teardown that settled
/// and fails the row on one that did not. The first report is the real one
/// of an agent that ran a turn. Each refused report is that report with one
/// outcome set to a value the product writes for such a teardown: durable
/// child mobs held until the process exits, a member the terminal shutdown
/// could not settle, and a mob that did not stop.
#[tokio::test(flavor = "multi_thread")]
async fn a_reopen_refuses_a_shutdown_report_that_did_not_settle() {
    fn refusal(check: impl FnOnce()) -> Option<String> {
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(check)).err()?;
        Some(
            caught
                .downcast::<String>()
                .map_or_else(|_| String::new(), |message| *message),
        )
    }

    let temp = tempfile::tempdir().unwrap();
    let roster = vec![configured_spec(&["Answer in ALPHA style."])];
    let mut rig = boot(temp.path(), &fresh_mob_id(), roster).await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;
    let mut report = rig.runtime.shutdown().await;
    assert_eq!(
        refusal(|| custody_wait::mob_teardown_settled(&report)),
        None,
        "the mob of a runtime whose agent ran a turn and is idle settles"
    );

    report.child_mob_stand_down =
        meerkat_meta::ChildMobStandDownOutcome::HeldUntilProcessExit { child_mobs: 0 };
    assert_eq!(
        refusal(|| custody_wait::mob_teardown_settled(&report)),
        None,
        "the durable child mobs are not the mob's part"
    );
    let refused = refusal(|| custody_wait::teardown_settled(&report));
    assert!(
        refused
            .as_deref()
            .is_some_and(|message| message.contains("did not complete its cleanup")),
        "a child root held until the process exits is no completed cleanup: {refused:?}"
    );

    let meerkat_meta::MobTerminalShutdownOutcome::Completed(mob) =
        &mut report.mob_terminal_shutdown
    else {
        panic!("the terminal shutdown completed: {report:?}");
    };
    mob.members.insert(
        meerkat_meta::member_comms_id::mob_member_id(CONFIGURED),
        meerkat_mob::MemberShutdownOutcome::EffectCustodyRetained {
            context: "set by this row",
        },
    );
    let refused = refusal(|| custody_wait::teardown_settled(&report));
    assert!(
        refused
            .as_deref()
            .is_some_and(|message| message.contains("did not settle every member")),
        "a member the terminal shutdown could not settle is refused: {refused:?}"
    );

    report.mob_stop = Err(meerkat_meta::MobRuntimeError::InvalidInput(
        "set by this row",
    ));
    report.mob_terminal_shutdown = meerkat_meta::MobTerminalShutdownOutcome::SkippedMobStopFailed;
    report.child_mob_stand_down = meerkat_meta::ChildMobStandDownOutcome::SkippedMobStopFailed;
    let refused = refusal(|| custody_wait::teardown_settled(&report));
    assert!(
        refused
            .as_deref()
            .is_some_and(|message| message.contains("did not stop its mob")),
        "a mob that did not stop is refused: {refused:?}"
    );
}

/// A configured agent, live and idle: its configuration's instructions
/// change, and its next run's request carries one appended entry with the
/// whole new text. The first prompt and every earlier row are the same
/// bytes as before.
///
/// RED before the identity runtime recorded changed instructions: the next
/// request carried no entry, and the agent kept the text of its first
/// prompt until a fresh session.
#[tokio::test(flavor = "multi_thread")]
async fn a_configured_agents_changed_instructions_are_appended_at_its_next_run() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(
        temp.path(),
        &fresh_mob_id(),
        vec![configured_spec(&["Answer in ALPHA style."])],
    )
    .await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;
    let before = rig.transcript(CONFIGURED).await;
    assert!(
        before[0]["content"]
            .as_str()
            .is_some_and(|prompt| prompt.contains("Answer in ALPHA style.")),
        "the first prompt holds the text the session was built with"
    );
    assert!(entries(&before).is_empty(), "no entry before a change");

    rig.configure(&["Answer in BETA style."]).await;
    rig.recorded(CONFIGURED).await;
    assert!(
        !rig.dormant(CONFIGURED),
        "the agent stays loaded: nothing was restarted"
    );
    rig.turn(CONFIGURED, "SECOND-TURN").await;

    let request = entries(&rig.request_messages("SECOND-TURN"));
    assert_eq!(
        request.len(),
        1,
        "one entry reaches the model: {request:#?}"
    );
    assert!(
        carries(&request[0], &["Answer in BETA style."]),
        "the entry carries the whole current text: {}",
        request[0]
    );
    let after = rig.transcript(CONFIGURED).await;
    assert_eq!(
        after[..before.len()],
        before[..],
        "every earlier row is byte-identical"
    );
    assert_eq!(entries(&after).len(), 1, "one entry row was appended");
    rig.shutdown().await;
}

/// A store-owned agent, live and idle: Core updates its row's instructions,
/// the update's after-commit step answers `applies_at_next_run`, and its
/// next run's request carries the entry. Earlier rows are untouched.
///
/// RED before the after-commit step recorded the change: it answered
/// `unchanged`, and the next request carried no entry.
#[tokio::test(flavor = "multi_thread")]
async fn a_store_owned_agents_updated_instructions_are_appended_at_its_next_run() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(temp.path(), &fresh_mob_id(), vec![configured_spec(&[])]).await;
    rig.create(&["Keep ALPHA records."]).await;
    rig.turn(CREATED, "FIRST-TURN").await;
    let before = rig.transcript(CREATED).await;

    rig.update(
        "update-one",
        &["Keep ALPHA records."],
        &["Keep BETA records."],
    )
    .await;
    assert_eq!(
        rig.after_update(&["Keep ALPHA records."], &["Keep BETA records."])
            .await,
        InstructionOutcome::AppliesAtNextRun
    );
    rig.recorded(CREATED).await;
    rig.turn(CREATED, "SECOND-TURN").await;

    let request = entries(&rig.request_messages("SECOND-TURN"));
    assert_eq!(
        request.len(),
        1,
        "one entry reaches the model: {request:#?}"
    );
    assert!(
        carries(&request[0], &["Keep BETA records."]),
        "the entry carries the whole current text: {}",
        request[0]
    );
    let after = rig.transcript(CREATED).await;
    assert_eq!(
        after[..before.len()],
        before[..],
        "every earlier row is byte-identical"
    );

    rig.turn(CONFIGURED, "OTHER-AGENT-TURN").await;
    assert!(
        entries(&rig.request_messages("OTHER-AGENT-TURN")).is_empty(),
        "the record selects the changed agent and its forks: another agent reads no entry"
    );
    rig.shutdown().await;
}

/// An agent whose session no build created yet needs no record: the change
/// answers `applies_at_next_run`, nothing is recorded, and its first build
/// puts the current text into its first prompt.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_never_built_takes_the_current_text_at_its_first_build() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(temp.path(), &fresh_mob_id(), vec![configured_spec(&[])]).await;
    rig.create(&["Keep ALPHA records."]).await;
    rig.update(
        "update-one",
        &["Keep ALPHA records."],
        &["Keep BETA records."],
    )
    .await;
    assert_eq!(
        rig.after_update(&["Keep ALPHA records."], &["Keep BETA records."])
            .await,
        InstructionOutcome::AppliesAtNextRun
    );
    assert_eq!(
        rig.record(CREATED).await,
        None,
        "no record for an agent whose session no build created"
    );

    rig.turn(CREATED, "FIRST-TURN").await;
    let transcript = rig.transcript(CREATED).await;
    assert!(
        transcript[0]["content"]
            .as_str()
            .is_some_and(|prompt| prompt.contains("Keep BETA records.")
                && !prompt.contains("Keep ALPHA records.")),
        "the first prompt is built from the current text"
    );
    assert!(entries(&transcript).is_empty(), "and no entry is appended");
    rig.shutdown().await;
}

/// A change of a store-owned agent's row that no update step reported: the
/// next door that reads the row again finds its instructions changed and
/// records the change, so the run after it carries the entry.
#[tokio::test(flavor = "multi_thread")]
async fn a_door_that_reads_a_changed_row_records_the_change() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(temp.path(), &fresh_mob_id(), vec![configured_spec(&[])]).await;
    rig.create(&["Keep ALPHA records."]).await;
    rig.turn(CREATED, "FIRST-TURN").await;

    rig.update(
        "update-one",
        &["Keep ALPHA records."],
        &["Keep BETA records."],
    )
    .await;
    assert_eq!(
        rig.record(CREATED).await,
        None,
        "nothing reported the change"
    );
    rig.turn(CREATED, "SECOND-TURN").await;
    let record = rig.record(CREATED).await;
    assert_eq!(
        record.as_ref().map(|record| record["revision"].clone()),
        Some(json!(1)),
        "the door that read the changed row recorded the change: {record:#?}"
    );
    rig.recorded(CREATED).await;
    rig.turn(CREATED, "THIRD-TURN").await;
    let request = entries(&rig.request_messages("THIRD-TURN"));
    assert_eq!(request.len(), 1, "{request:#?}");
    assert!(carries(&request[0], &["Keep BETA records."]));
    rig.shutdown().await;
}

/// The same change twice writes one record revision and appends one entry:
/// a repeat of the after-commit step, and a second door that reads the
/// changed row, find the record current.
#[tokio::test(flavor = "multi_thread")]
async fn the_same_change_twice_is_recorded_and_appended_once() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(temp.path(), &fresh_mob_id(), vec![configured_spec(&[])]).await;
    rig.create(&["Keep ALPHA records."]).await;
    rig.turn(CREATED, "FIRST-TURN").await;

    rig.update(
        "update-one",
        &["Keep ALPHA records."],
        &["Keep BETA records."],
    )
    .await;
    assert_eq!(
        rig.after_update(&["Keep ALPHA records."], &["Keep BETA records."])
            .await,
        InstructionOutcome::AppliesAtNextRun
    );
    assert_eq!(
        rig.after_update(&["Keep ALPHA records."], &["Keep BETA records."])
            .await,
        InstructionOutcome::AppliesAtNextRun,
        "a replay of the step finds the record current and answers as the step did"
    );
    let record = rig.record(CREATED).await.expect("the agent's record");
    assert_eq!(record["revision"], json!(1), "one revision: {record:#?}");

    rig.recorded(CREATED).await;
    rig.turn(CREATED, "SECOND-TURN").await;
    rig.turn(CREATED, "THIRD-TURN").await;
    assert_eq!(
        rig.record(CREATED).await.expect("the agent's record")["revision"],
        json!(1),
        "the doors that read the changed row wrote nothing more"
    );
    assert_eq!(
        entries(&rig.transcript(CREATED).await).len(),
        1,
        "one entry row in the transcript"
    );
    rig.shutdown().await;
}

/// Two store commits can complete before the earlier caller takes the
/// lifecycle lock for its instruction step. That late step must not replace
/// the newer charter with the earlier text at a higher slot revision.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_instruction_step_cannot_restore_a_superseded_charter() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(temp.path(), &fresh_mob_id(), vec![configured_spec(&[])]).await;
    let alpha = &["Keep ALPHA records."];
    let beta = &["Keep BETA records."];
    let gamma = &["Keep GAMMA records."];
    rig.create(alpha).await;
    rig.turn(CREATED, "FIRST-TURN").await;
    rig.update("update-one", alpha, beta).await;
    rig.update("update-two", beta, gamma).await;
    assert_eq!(
        rig.after_update(beta, gamma).await,
        InstructionOutcome::AppliesAtNextRun
    );
    let latest = rig.record(CREATED).await.expect("the newer charter");
    let late = rig.after_update(alpha, beta).await;
    assert_eq!(rig.record(CREATED).await, Some(latest));
    assert_eq!(late, InstructionOutcome::Unchanged);
    rig.recorded(CREATED).await;
    rig.turn(CREATED, "NEXT-TURN").await;
    let appended = entries(&rig.request_messages("NEXT-TURN"));
    assert_eq!(appended.len(), 1);
    assert!(carries(&appended[0], gamma));
    rig.shutdown().await;
}

/// The first change supersedes nothing; a second change is the record's
/// next revision, and its entry supersedes the first entry's revision. Both
/// entry rows stay in the transcript.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_change_supersedes_the_first_and_the_first_supersedes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(
        temp.path(),
        &fresh_mob_id(),
        vec![configured_spec(&["Answer in ALPHA style."])],
    )
    .await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;

    rig.configure(&["Answer in BETA style."]).await;
    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "SECOND-TURN").await;
    rig.configure(&["Answer in GAMMA style."]).await;
    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "THIRD-TURN").await;

    let record = rig.record(CONFIGURED).await.expect("the agent's record");
    assert_eq!(record["revision"], json!(2), "{record:#?}");
    let rows = entries(&rig.transcript(CONFIGURED).await);
    assert_eq!(rows.len(), 2, "both entries stay: {rows:#?}");
    assert!(
        rows[0].contains("revision=1\nsupersedes=null\n")
            && carries(&rows[0], &["Answer in BETA style."]),
        "the first entry supersedes nothing: {}",
        rows[0]
    );
    assert!(
        rows[1].contains("revision=2\nsupersedes=1\n")
            && carries(&rows[1], &["Answer in GAMMA style."]),
        "the second entry supersedes the first: {}",
        rows[1]
    );
    rig.shutdown().await;
}

/// An agent that is not loaded: a change of its instructions wakes nothing
/// and builds nothing. The mob records the change in its stored session,
/// and its next run applies it.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_wakes_no_agent_and_its_next_run_applies_it() {
    let temp = tempfile::tempdir().unwrap();
    let mob = fresh_mob_id();
    let roster = vec![configured_spec(&["Answer in ALPHA style."])];
    let mut rig = boot(temp.path(), &mob, roster.clone()).await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;
    rig.shutdown_for_reopen().await;

    let mut rig = boot(temp.path(), &mob, roster).await;
    assert!(rig.dormant(CONFIGURED), "the restart loads no agent");
    rig.configure(&["Answer in BETA style."]).await;
    rig.recorded(CONFIGURED).await;
    assert!(
        rig.dormant(CONFIGURED),
        "the change and its record woke nothing"
    );
    assert!(
        rig.requests.lock().unwrap().is_empty(),
        "no session was built and no model was asked"
    );

    rig.turn(CONFIGURED, "SECOND-TURN").await;
    let request = entries(&rig.request_messages("SECOND-TURN"));
    assert_eq!(request.len(), 1, "{request:#?}");
    assert!(carries(&request[0], &["Answer in BETA style."]));
    rig.shutdown().await;
}

/// A run in flight is not touched: a change made while it runs appends
/// nothing to it, and the next run start carries the entry.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_in_flight_is_untouched_and_the_next_run_start_carries_the_entry() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(
        temp.path(),
        &fresh_mob_id(),
        vec![configured_spec(&["Answer in ALPHA style."])],
    )
    .await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;

    let held = format!("{HOLD} the held run");
    let sent = rig
        .rpc(
            "meta/send",
            json!({"identity": CONFIGURED, "content": held}),
        )
        .await;
    assert!(sent["error"].is_null(), "{sent:#?}");
    assert!(rig.asked(HOLD).await, "the held run is in flight");
    rig.configure(&["Answer in BETA style."]).await;
    rig.release.send_replace(true);
    rig.settled(CONFIGURED, HOLD).await;
    assert!(
        entries(&rig.request_messages(HOLD)).is_empty(),
        "the run in flight read no entry"
    );

    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "NEXT-TURN").await;
    assert_eq!(
        entries(&rig.request_messages("NEXT-TURN")).len(),
        1,
        "the next run start carries the entry"
    );
    let transcript = rig.transcript(CONFIGURED).await;
    let position = |needle: &str| {
        transcript
            .iter()
            .position(|row| row.to_string().contains(needle))
            .unwrap_or_else(|| panic!("{needle} is in the transcript"))
    };
    let (held_turn, entry, next_turn) = (
        position(HOLD),
        position(ENTRY_HEADER),
        position("NEXT-TURN"),
    );
    assert!(
        held_turn < entry && entry < next_turn,
        "the entry sits after the held run and before the next run's input: held {held_turn}, \
         entry {entry}, next {next_turn}"
    );
    assert_eq!(
        transcript[held_turn + 1]["role"],
        "block_assistant",
        "nothing was appended inside the held run"
    );
    rig.shutdown().await;
}

/// A delivery submitted right after a change, with no wait for the mob's
/// delivery: the row records whether that run carried the entry (it may run
/// on the earlier instructions), and pins that the run after it does.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_submitted_right_after_a_change_may_precede_its_entry() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(
        temp.path(),
        &fresh_mob_id(),
        vec![configured_spec(&["Answer in ALPHA style."])],
    )
    .await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;

    rig.configure(&["Answer in BETA style."]).await;
    rig.turn(CONFIGURED, "RACING-TURN").await;
    let racing = entries(&rig.request_messages("RACING-TURN")).len();
    eprintln!(
        "MEASURED: the run submitted right after the change carried {racing} entr{}",
        if racing == 1 { "y" } else { "ies" }
    );
    assert!(racing <= 1, "never more than one entry");

    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "LATER-TURN").await;
    assert_eq!(
        entries(&rig.request_messages("LATER-TURN")).len(),
        1,
        "the entry is in the conversation by the run after it"
    );
    assert_eq!(entries(&rig.transcript(CONFIGURED).await).len(), 1);
    rig.shutdown().await;
}

/// A restart with no change writes nothing: an agent the mob holds no
/// record of gets none (its build text is not appended again), and an agent
/// with a record keeps its revision and its one entry.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_with_no_change_writes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let mob = fresh_mob_id();
    let alpha = vec![configured_spec(&["Answer in ALPHA style."])];
    let mut rig = boot(temp.path(), &mob, alpha.clone()).await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;
    rig.shutdown_for_reopen().await;

    let mut rig = boot(temp.path(), &mob, alpha).await;
    assert_eq!(
        rig.record(CONFIGURED).await,
        None,
        "no record of an agent whose instructions never changed"
    );
    rig.turn(CONFIGURED, "SECOND-TURN").await;
    assert!(
        entries(&rig.transcript(CONFIGURED).await).is_empty(),
        "the build text is not appended after a restart"
    );

    rig.configure(&["Answer in BETA style."]).await;
    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "THIRD-TURN").await;
    rig.shutdown_for_reopen().await;

    let beta = vec![configured_spec(&["Answer in BETA style."])];
    let mut rig = boot(temp.path(), &mob, beta).await;
    assert_eq!(
        rig.record(CONFIGURED).await.expect("the record survives")["revision"],
        json!(1),
        "the restart wrote no new revision"
    );
    rig.turn(CONFIGURED, "FOURTH-TURN").await;
    assert_eq!(
        entries(&rig.transcript(CONFIGURED).await).len(),
        1,
        "the entry is not appended again"
    );
    rig.shutdown().await;
}

/// An agent whose spec has no instructions: a restart writes no record and
/// appends nothing, before and after a run, and a text it is given later
/// is recorded as any first change is. (A start does not read such an
/// agent's session to learn this: a session built with any sections was not
/// built with other sections than none.)
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_of_an_agent_with_no_instructions_writes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let mob = fresh_mob_id();
    let none = vec![configured_spec(&[])];
    let mut rig = boot(temp.path(), &mob, none.clone()).await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;
    rig.shutdown_for_reopen().await;

    let mut rig = boot(temp.path(), &mob, none).await;
    assert_eq!(
        rig.record(CONFIGURED).await,
        None,
        "no record of an agent that never had instructions"
    );
    assert!(rig.dormant(CONFIGURED), "the start woke nothing");
    rig.turn(CONFIGURED, "SECOND-TURN").await;
    assert!(
        entries(&rig.transcript(CONFIGURED).await).is_empty(),
        "nothing is appended after a restart"
    );

    rig.configure(&["Answer in ALPHA style."]).await;
    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "THIRD-TURN").await;
    let request = entries(&rig.request_messages("THIRD-TURN"));
    assert!(
        request
            .last()
            .is_some_and(|entry| carries(entry, &["Answer in ALPHA style."])),
        "a first text given later is recorded and carried: {request:#?}"
    );
    rig.shutdown().await;
}

/// A text given while the gateway was down to an agent that was built with
/// none, and that the mob holds no record of: the start compares it with
/// the sections the agent's session was built with (none), records it, and
/// wakes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_first_text_given_while_the_gateway_was_down_to_an_agent_built_with_none_is_recorded_at_start()
 {
    let temp = tempfile::tempdir().unwrap();
    let mob = fresh_mob_id();
    let mut rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;
    rig.shutdown_for_reopen().await;

    let alpha = vec![configured_spec(&["Answer in ALPHA style."])];
    let mut rig = boot(temp.path(), &mob, alpha).await;
    let record = rig.record(CONFIGURED).await.expect("the agent's record");
    assert_eq!(
        record["revision"],
        json!(1),
        "the start recorded the first text: {record:#?}"
    );
    assert!(rig.dormant(CONFIGURED), "the start woke nothing");
    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "SECOND-TURN").await;
    let request = entries(&rig.request_messages("SECOND-TURN"));
    assert!(
        request
            .last()
            .is_some_and(|entry| carries(entry, &["Answer in ALPHA style."])),
        "the next run carries the text: {request:#?}"
    );
    rig.shutdown().await;
}

/// A text withdrawn while the gateway was down, for an agent the mob holds
/// a record of: the start writes the record's next revision with the fixed
/// withdrawal, wakes nothing, and the agent's next run carries it. The
/// record decides this, not the session: an agent whose current text has no
/// section is still reconciled with the record the mob holds.
#[tokio::test(flavor = "multi_thread")]
async fn a_withdrawal_made_while_the_gateway_was_down_is_recorded_at_start() {
    let temp = tempfile::tempdir().unwrap();
    let mob = fresh_mob_id();
    let mut rig = boot(
        temp.path(),
        &mob,
        vec![configured_spec(&["Answer in ALPHA style."])],
    )
    .await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;
    rig.configure(&["Answer in BETA style."]).await;
    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "SECOND-TURN").await;
    rig.shutdown_for_reopen().await;

    let mut rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    let record = rig.record(CONFIGURED).await.expect("the agent's record");
    assert_eq!(
        record["revision"],
        json!(2),
        "the start wrote the withdrawal: {record:#?}"
    );
    assert!(rig.dormant(CONFIGURED), "the start woke nothing");
    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "THIRD-TURN").await;
    let request = entries(&rig.request_messages("THIRD-TURN"));
    assert!(
        request
            .last()
            .is_some_and(|entry| carries_body(entry, WITHDRAWN_BODY)),
        "the next run carries the withdrawal: {request:#?}"
    );
    rig.shutdown().await;
}

/// A text that changed while the gateway was down, for an agent the mob
/// holds a record of: the start writes the record's next revision,
/// wakes nothing, and the agent's next run carries the text.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_made_while_the_gateway_was_down_is_recorded_at_start() {
    let temp = tempfile::tempdir().unwrap();
    let mob = fresh_mob_id();
    let mut rig = boot(
        temp.path(),
        &mob,
        vec![configured_spec(&["Answer in ALPHA style."])],
    )
    .await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;
    rig.configure(&["Answer in BETA style."]).await;
    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "SECOND-TURN").await;
    rig.shutdown_for_reopen().await;

    let gamma = vec![configured_spec(&["Answer in GAMMA style."])];
    let mut rig = boot(temp.path(), &mob, gamma).await;
    let record = rig.record(CONFIGURED).await.expect("the agent's record");
    assert_eq!(
        record["revision"],
        json!(2),
        "the start wrote the changed text: {record:#?}"
    );
    assert!(rig.dormant(CONFIGURED), "the start woke nothing");
    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "THIRD-TURN").await;
    let request = entries(&rig.request_messages("THIRD-TURN"));
    assert!(
        request
            .last()
            .is_some_and(|entry| carries(entry, &["Answer in GAMMA style."])),
        "the next run carries the changed text: {request:#?}"
    );
    rig.shutdown().await;
}

/// A text that changed while the gateway was down, for an agent the mob
/// holds no record of yet: at the agent's first registration after the
/// start the text is compared with the sections its session was built
/// with, the change is recorded, and nothing is woken. The session's record
/// of its build sections holds through a restart and a resumed run, so the
/// comparison is the same after them.
///
/// RED before a session's recorded build sections could be read (the
/// session service's `recorded_build_instructions`, and a resumed build
/// that keeps them): nothing said such a session was built with another
/// text, and nothing was written.
#[tokio::test(flavor = "multi_thread")]
async fn a_first_change_made_while_the_gateway_was_down_is_recorded_at_start() {
    let temp = tempfile::tempdir().unwrap();
    let mob = fresh_mob_id();
    let alpha = vec![configured_spec(&["Answer in ALPHA style."])];
    let mut rig = boot(temp.path(), &mob, alpha.clone()).await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;
    rig.shutdown_for_reopen().await;

    let mut rig = boot(temp.path(), &mob, alpha).await;
    rig.turn(CONFIGURED, "RESUMED-TURN").await;
    assert_eq!(
        rig.record(CONFIGURED).await,
        None,
        "no change, no record, after a restart and a resumed run"
    );
    rig.shutdown_for_reopen().await;

    let beta = vec![configured_spec(&["Answer in BETA style."])];
    let mut rig = boot(temp.path(), &mob, beta).await;
    let record = rig.record(CONFIGURED).await;
    assert_eq!(
        record.as_ref().map(|record| record["revision"].clone()),
        Some(json!(1)),
        "the start recorded the first change: {record:#?}"
    );
    assert!(rig.dormant(CONFIGURED), "the start woke nothing");
    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "SECOND-TURN").await;
    let request = entries(&rig.request_messages("SECOND-TURN"));
    assert_eq!(request.len(), 1, "{request:#?}");
    assert!(carries(&request[0], &["Answer in BETA style."]));
    rig.shutdown().await;
}

/// An instruction change reaches a store-owned agent's next run exactly as
/// it reaches a configured agent's: the same text for both gives entries
/// that differ only in the agent's name, with the same body and digest.
#[tokio::test(flavor = "multi_thread")]
async fn a_store_owned_agent_gets_the_same_entry_as_a_configured_one() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(
        temp.path(),
        &fresh_mob_id(),
        vec![configured_spec(&["Answer in ALPHA style."])],
    )
    .await;
    rig.create(&["Answer in ALPHA style."]).await;
    rig.turn(CONFIGURED, "CONFIGURED-FIRST").await;
    rig.turn(CREATED, "CREATED-FIRST").await;

    rig.configure(&["Answer in BETA style."]).await;
    rig.update(
        "update-one",
        &["Answer in ALPHA style."],
        &["Answer in BETA style."],
    )
    .await;
    assert_eq!(
        rig.after_update(&["Answer in ALPHA style."], &["Answer in BETA style."])
            .await,
        InstructionOutcome::AppliesAtNextRun
    );
    rig.recorded(CONFIGURED).await;
    rig.recorded(CREATED).await;
    rig.turn(CONFIGURED, "CONFIGURED-SECOND").await;
    rig.turn(CREATED, "CREATED-SECOND").await;

    let configured = entries(&rig.request_messages("CONFIGURED-SECOND"));
    let created = entries(&rig.request_messages("CREATED-SECOND"));
    assert_eq!((configured.len(), created.len()), (1, 1));
    assert_eq!(
        configured[0].replace(CONFIGURED, "AGENT"),
        created[0].replace(CREATED, "AGENT"),
        "the two entries differ in the agent's name alone"
    );
    let (configured, created) = (
        rig.record(CONFIGURED).await.expect("the configured record"),
        rig.record(CREATED).await.expect("the store-owned record"),
    );
    assert_eq!(
        (
            configured["revision"].clone(),
            configured["content_sha256"].clone()
        ),
        (
            created["revision"].clone(),
            created["content_sha256"].clone()
        ),
        "one revision each, of the same body"
    );
    rig.shutdown().await;
}

/// The removal of an agent revokes its record, once; an archive keeps it,
/// and the agent that comes back from its archive still runs on its changed
/// instructions with nothing written again.
#[tokio::test(flavor = "multi_thread")]
async fn a_removal_revokes_the_record_and_an_archive_keeps_it() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(temp.path(), &fresh_mob_id(), vec![configured_spec(&[])]).await;
    rig.create(&["Keep ALPHA records."]).await;
    rig.turn(CREATED, "FIRST-TURN").await;
    rig.update(
        "update-one",
        &["Keep ALPHA records."],
        &["Keep BETA records."],
    )
    .await;
    rig.after_update(&["Keep ALPHA records."], &["Keep BETA records."])
        .await;
    rig.recorded(CREATED).await;
    rig.turn(CREATED, "SECOND-TURN").await;

    let archived = rig
        .mob()
        .archive_identity(
            meerkat_mob::IdentityArchiveChange::new(operation("archive"), host(), CREATED),
            allow(),
        )
        .await;
    assert!(
        matches!(
            archived,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "{archived:?}"
    );
    let record = rig.record(CREATED).await.expect("the record stays");
    assert_eq!(
        (record["revision"].clone(), record["effect"].clone()),
        (json!(1), json!("active")),
        "an archive leaves the record as it is: {record:#?}"
    );
    let unarchived = rig
        .mob()
        .unarchive_identity(
            meerkat_mob::IdentityArchiveChange::new(operation("unarchive"), host(), CREATED),
            allow(),
        )
        .await;
    assert!(
        matches!(
            unarchived,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "{unarchived:?}"
    );
    rig.turn(CREATED, "THIRD-TURN").await;
    let request = entries(&rig.request_messages("THIRD-TURN"));
    assert_eq!(request.len(), 1, "{request:#?}");
    assert!(
        carries(&request[0], &["Keep BETA records."]),
        "the agent still runs on its changed instructions"
    );
    assert_eq!(
        rig.record(CREATED).await.expect("the record")["revision"],
        json!(1),
        "nothing was written again"
    );

    let removed = rig
        .mob()
        .remove_identity(
            meerkat_mob::IdentityRemoval::new(operation("remove"), host(), CREATED),
            allow(),
        )
        .await;
    assert!(
        matches!(
            removed,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "{removed:?}"
    );
    let identities = rig
        .runtime
        .identity_runtime()
        .expect("identity runtime installed");
    identities.after_removal(&rig.mob(), CREATED).await;
    let record = rig.record(CREATED).await.expect("the revoked record");
    assert_eq!(
        (record["revision"].clone(), record["effect"].clone()),
        (json!(2), json!("absent")),
        "the removal revoked the record: {record:#?}"
    );
    identities.after_removal(&rig.mob(), CREATED).await;
    assert_eq!(
        rig.record(CREATED).await.expect("the revoked record")["revision"],
        json!(2),
        "a replay of the removal's step revokes nothing again"
    );
    assert_eq!(
        rig.after_update(&["Keep ALPHA records."], &["Keep BETA records."])
            .await,
        InstructionOutcome::Unchanged,
        "a late update cannot offer instructions to a removed agent"
    );
    assert_eq!(rig.record(CREATED).await, Some(record));
    rig.shutdown().await;
}

/// A removal that committed in Core while the step after it never ran (the
/// process stopped in between, and a replayed removal is answered from
/// Core's receipt without repeating the step): the next start revokes the
/// removed agent's record, once, from what the mob holds. A second start
/// writes nothing, and an archived agent's record stays as it is.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_revokes_the_record_of_an_agent_removed_without_its_step() {
    const REMOVED: &str = "removed-one";
    const ARCHIVED: &str = "archived-one";
    let spec = |name: &str, instructions: &str| {
        meerkat_mob::CreatedIdentitySpec::new(name, "worker")
            .with_additional_instructions(vec![instructions.to_string()])
    };
    let temp = tempfile::tempdir().unwrap();
    let mob = fresh_mob_id();
    let mut rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    let created = rig
        .mob()
        .create_store_owned_identities(
            meerkat_mob::StoreOwnedIdentityCreate::new(
                operation("create-two"),
                host(),
                [REMOVED, ARCHIVED]
                    .iter()
                    .map(|name| {
                        meerkat_mob::CreatedIdentityRequest::new(spec(name, "Keep ALPHA records."))
                    })
                    .collect(),
            ),
            allow(),
        )
        .await
        .map(|created| created.change);
    assert!(
        matches!(
            created,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "Core creates the agents: {created:?}"
    );
    let identities = rig
        .runtime
        .identity_runtime()
        .expect("identity runtime installed");
    for name in [REMOVED, ARCHIVED] {
        rig.turn(name, &format!("FIRST-TURN-OF-{name}")).await;
        rig.update_spec(
            &format!("update-{name}"),
            spec(name, "Keep ALPHA records."),
            spec(name, "Keep BETA records."),
        )
        .await;
        assert_eq!(
            identities
                .after_update(
                    &rig.mob(),
                    &changed(
                        name,
                        text(&["Keep ALPHA records."]),
                        text(&["Keep BETA records."]),
                    ),
                )
                .await,
            InstructionOutcome::AppliesAtNextRun,
            "{name}'s change is recorded"
        );
        rig.recorded(name).await;
    }
    drop(identities);

    // The removal commits in Core; the step after it does not run.
    let removed = rig
        .mob()
        .remove_identity(
            meerkat_mob::IdentityRemoval::new(operation("remove"), host(), REMOVED),
            allow(),
        )
        .await;
    assert!(
        matches!(
            removed,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "{removed:?}"
    );
    let archived = rig
        .mob()
        .archive_identity(
            meerkat_mob::IdentityArchiveChange::new(operation("archive"), host(), ARCHIVED),
            allow(),
        )
        .await;
    assert!(
        matches!(
            archived,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "{archived:?}"
    );
    let record = rig.record(REMOVED).await.expect("the record");
    assert_eq!(
        (record["revision"].clone(), record["effect"].clone()),
        (json!(1), json!("active")),
        "the removal's step did not run: {record:#?}"
    );
    rig.shutdown_for_reopen().await;

    let rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    let record = rig
        .record(REMOVED)
        .await
        .expect("the removed agent's record");
    assert_eq!(
        (record["revision"].clone(), record["effect"].clone()),
        (json!(2), json!("absent")),
        "the start revoked the removed agent's record: {record:#?}"
    );
    let record = rig
        .record(ARCHIVED)
        .await
        .expect("the archived agent's record");
    assert_eq!(
        (record["revision"].clone(), record["effect"].clone()),
        (json!(1), json!("active")),
        "an archived agent keeps its record: {record:#?}"
    );
    rig.shutdown_for_reopen().await;

    let rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    assert_eq!(
        rig.record(REMOVED).await.expect("the revoked record")["revision"],
        json!(2),
        "a second start revokes nothing again"
    );
    let record = rig
        .record(ARCHIVED)
        .await
        .expect("the archived agent's record");
    assert_eq!(
        (record["revision"].clone(), record["effect"].clone()),
        (json!(1), json!("active")),
        "an archived agent keeps its record: {record:#?}"
    );
    rig.shutdown().await;
}

/// A reset right after an edit of the configuration that no roster pass
/// read: the fresh conversation is built from the edited text, the record
/// the reset keeps holds the edited text before the fresh life is seated,
/// and the one entry the fresh conversation holds carries the edited text.
/// Nothing presents the text the record held before the edit as the
/// current one.
///
/// RED while a reset kept the record as it was: the fresh conversation was
/// born with the record's earlier text appended as "the current, complete
/// text", after a first prompt built from the edited text.
#[tokio::test(flavor = "multi_thread")]
async fn a_reset_after_an_unread_edit_never_presents_the_earlier_text_as_current() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(
        temp.path(),
        &fresh_mob_id(),
        vec![configured_spec(&["Answer in ALPHA style."])],
    )
    .await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;
    rig.configure(&["Answer in BETA style."]).await;
    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "SECOND-TURN").await;

    // The host edits its configuration and resets before any roster pass.
    rig.roster
        .upsert(configured_spec(&["Answer in GAMMA style."]));
    rig.reset(CONFIGURED).await;
    let record = rig.record(CONFIGURED).await.expect("the kept record");
    assert_eq!(
        (record["revision"].clone(), record["effect"].clone()),
        (json!(2), json!("active")),
        "the record the reset keeps was brought up to the edited text: {record:#?}"
    );
    // The fresh life has no session until its first run: the mob carries
    // the kept record into it when that run builds it.
    rig.turn(CONFIGURED, "AFTER-RESET").await;
    let prompt = rig.transcript(CONFIGURED).await[0]["content"]
        .as_str()
        .expect("the first prompt")
        .to_string();
    assert!(
        prompt.contains("Answer in GAMMA style.") && !prompt.contains("Answer in BETA style."),
        "the fresh conversation's first prompt is built from the edited text"
    );
    let request = entries(&rig.request_messages("AFTER-RESET"));
    assert!(
        request
            .iter()
            .all(|entry| !carries(entry, &["Answer in BETA style."])),
        "nothing presents the earlier text as the current one: {request:#?}"
    );
    assert_eq!(
        request.len(),
        1,
        "the fresh conversation holds the kept record as one entry: {request:#?}"
    );
    assert!(
        carries(&request[0], &["Answer in GAMMA style."]),
        "the entry carries the edited text: {}",
        request[0]
    );
    rig.shutdown().await;
}

/// A host that replaces a registered agent's spec through the runtime
/// (`IdentityRuntime::update_spec`) with other instructions: the change is
/// recorded like one a roster pass reads, and the agent's next run carries
/// it.
///
/// RED while the runtime's own spec update replaced the registered spec
/// without the comparison: nothing was recorded while the process ran.
#[tokio::test(flavor = "multi_thread")]
async fn a_spec_update_through_the_runtime_records_the_changed_instructions() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(
        temp.path(),
        &fresh_mob_id(),
        vec![configured_spec(&["Answer in ALPHA style."])],
    )
    .await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;

    rig.roster
        .upsert(configured_spec(&["Answer in BETA style."]));
    let updated = rig
        .runtime
        .identity_runtime()
        .expect("identity runtime installed")
        .update_spec(configured_spec(&["Answer in BETA style."]))
        .await;
    assert!(updated.is_ok(), "the runtime takes the spec: {updated:?}");
    let record = rig.record(CONFIGURED).await;
    assert_eq!(
        record.as_ref().map(|record| record["revision"].clone()),
        Some(json!(1)),
        "the spec update recorded the change: {record:#?}"
    );
    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "SECOND-TURN").await;
    let request = entries(&rig.request_messages("SECOND-TURN"));
    assert_eq!(request.len(), 1, "{request:#?}");
    assert!(carries(&request[0], &["Answer in BETA style."]));
    rig.shutdown().await;
}

/// A reset of an agent whose instructions changed keeps its record: the
/// agent goes on with the same instructions, and the record is also its
/// forks'. The fresh conversation's first prompt is the current, complete
/// text, and the kept record reaches it as ONE standing entry with the same
/// text: never an earlier text, never a second entry. A later change is the
/// record's next revision and reaches the fresh conversation as one more
/// entry. The same for a configured agent and for one created at run time.
#[tokio::test(flavor = "multi_thread")]
async fn a_reset_of_an_edited_agent_keeps_its_record_and_the_fresh_conversation_holds_it_once() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(
        temp.path(),
        &fresh_mob_id(),
        vec![configured_spec(&["Answer in ALPHA style."])],
    )
    .await;
    rig.create(&["Answer in ALPHA style."]).await;
    rig.turn(CONFIGURED, "CONFIGURED-FIRST").await;
    rig.turn(CREATED, "CREATED-FIRST").await;
    rig.configure(&["Answer in BETA style."]).await;
    rig.update(
        "update-one",
        &["Answer in ALPHA style."],
        &["Answer in BETA style."],
    )
    .await;
    rig.after_update(&["Answer in ALPHA style."], &["Answer in BETA style."])
        .await;
    for name in [CONFIGURED, CREATED] {
        rig.recorded(name).await;
        rig.turn(name, &format!("{name}-SECOND")).await;
        assert_eq!(
            entries(&rig.transcript(name).await).len(),
            1,
            "{name} ran on its changed instructions"
        );

        rig.reset(name).await;
        let record = rig.record(name).await.expect("the kept record");
        assert_eq!(
            (record["revision"].clone(), record["effect"].clone()),
            (json!(1), json!("active")),
            "{name}'s reset kept its record as it was: {record:#?}"
        );
        // The fresh life has no session until its first run: the mob
        // carries the kept record into it when that run builds it, and
        // that first run's request holds the entry.
        let marker = format!("{name}-AFTER-RESET");
        rig.turn(name, &marker).await;
        let transcript = rig.transcript(name).await;
        assert!(
            transcript[0]["content"]
                .as_str()
                .is_some_and(|prompt| prompt.contains("Answer in BETA style.")
                    && !prompt.contains("Answer in ALPHA style.")),
            "{name}'s fresh conversation is built from the current text"
        );
        let standing = entries(&rig.request_messages(&marker));
        assert_eq!(
            standing.len(),
            1,
            "{name}'s fresh conversation holds the kept record as one entry from its first \
             run on: {transcript:#?}"
        );
        assert!(
            carries(&standing[0], &["Answer in BETA style."]),
            "{name}'s entry carries the current text: {}",
            standing[0]
        );
        rig.turn(name, &format!("{name}-ONCE-MORE")).await;
        assert_eq!(
            entries(&rig.transcript(name).await),
            standing,
            "{name}'s fresh conversation never holds a second entry"
        );
    }

    rig.configure(&["Answer in GAMMA style."]).await;
    let record = rig.record(CONFIGURED).await.expect("the record");
    assert_eq!(
        (record["revision"].clone(), record["effect"].clone()),
        (json!(2), json!("active")),
        "a later change is the record's next revision: {record:#?}"
    );
    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "CONFIGURED-THIRD").await;
    let request = entries(&rig.request_messages("CONFIGURED-THIRD"));
    assert_eq!(request.len(), 2, "{request:#?}");
    assert!(
        carries(&request[0], &["Answer in BETA style."])
            && carries(&request[1], &["Answer in GAMMA style."]),
        "the later change is one more entry behind the kept one: {request:#?}"
    );
    rig.shutdown().await;
}

/// A change too large to record leaves the agent's record on the earlier
/// text: the update answers `body_too_large`, and the change applies from
/// the agent's next fresh conversation. A fresh life cannot keep such a
/// record, which would present the earlier text to the fresh conversation
/// as the current one: the record is revoked, and the fresh conversation is
/// built from the current text and holds no entry.
#[tokio::test(flavor = "multi_thread")]
async fn a_fresh_life_revokes_a_record_that_cannot_hold_the_current_text() {
    let large = format!("Keep GAMMA records. {}", "x".repeat(300_000));
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(temp.path(), &fresh_mob_id(), vec![configured_spec(&[])]).await;
    rig.create(&["Keep ALPHA records."]).await;
    rig.turn(CREATED, "FIRST-TURN").await;
    rig.update(
        "update-one",
        &["Keep ALPHA records."],
        &["Keep BETA records."],
    )
    .await;
    assert_eq!(
        rig.after_update(&["Keep ALPHA records."], &["Keep BETA records."])
            .await,
        InstructionOutcome::AppliesAtNextRun
    );
    rig.recorded(CREATED).await;
    rig.turn(CREATED, "SECOND-TURN").await;

    rig.update("update-two", &["Keep BETA records."], &[large.as_str()])
        .await;
    assert_eq!(
        rig.after_update(&["Keep BETA records."], &[large.as_str()])
            .await,
        InstructionOutcome::AppliesAtNextSession {
            reason: InstructionNextSessionReason::BodyTooLarge
        },
        "the larger text is not recorded"
    );
    let record = rig.record(CREATED).await.expect("the record");
    assert_eq!(
        (record["revision"].clone(), record["effect"].clone()),
        (json!(1), json!("active")),
        "the record still holds the earlier text: {record:#?}"
    );

    rig.reset(CREATED).await;
    let record = rig.record(CREATED).await.expect("the revoked record");
    assert_eq!(
        (record["revision"].clone(), record["effect"].clone()),
        (json!(2), json!("absent")),
        "the fresh life revoked the record that holds an earlier text: {record:#?}"
    );
    rig.turn(CREATED, "AFTER-RESET").await;
    let transcript = rig.transcript(CREATED).await;
    assert!(
        transcript[0]["content"]
            .as_str()
            .is_some_and(|prompt| prompt.contains("Keep GAMMA records.")
                && !prompt.contains("Keep BETA records.")),
        "the fresh conversation is built from the current text"
    );
    assert!(
        entries(&transcript).is_empty(),
        "nothing presents the earlier text to the fresh conversation: {} entries",
        entries(&transcript).len()
    );
    rig.shutdown().await;
}

/// An agent the host's configuration drops and lists again with other
/// instructions, in later roster passes of the same process: the listing
/// records the listed text against the conversation the agent comes back
/// on, and the agent runs on it. The comparison is not tied to the
/// process's first roster pass.
///
/// The agent is seated dormant on its conversation, and the mob owes it the
/// record: the send that wakes it has the record written once the
/// conversation is loaded and before the agent is live, so the run that
/// woke it carries the entry, once.
///
/// RED while only a replaced registration and the first pass were compared:
/// the agent came back on its conversation with the dropped text.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_listed_again_with_other_instructions_runs_on_them() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(
        temp.path(),
        &fresh_mob_id(),
        vec![configured_spec(&["Answer in ALPHA style."])],
    )
    .await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;

    rig.roster
        .remove(&AgentIdentity::parse(CONFIGURED).expect("an identity"));
    rig.roster_pass().await;
    rig.configure(&["Answer in GAMMA style."]).await;
    let record = rig.record(CONFIGURED).await;
    assert_eq!(
        record
            .as_ref()
            .map(|record| (record["revision"].clone(), record["effect"].clone())),
        Some((json!(1), json!("active"))),
        "the listing recorded the listed text: {record:#?}"
    );

    assert!(
        rig.dormant(CONFIGURED),
        "the listing seats the agent without loading its conversation"
    );
    rig.turn(CONFIGURED, "FIRST-AFTER-RELISTING").await;
    let request = entries(&rig.request_messages("FIRST-AFTER-RELISTING"));
    assert_eq!(
        request.len(),
        1,
        "the run that woke the agent carries the entry: {request:#?}"
    );
    assert!(
        carries(&request[0], &["Answer in GAMMA style."]),
        "the relisted agent runs on the listed text: {}",
        request[0]
    );
    rig.turn(CONFIGURED, "SECOND-AFTER-RELISTING").await;
    assert_eq!(
        entries(&rig.request_messages("SECOND-AFTER-RELISTING")).len(),
        1,
        "the entry is in the conversation once"
    );
    rig.shutdown().await;
}

/// An agent listed again with the text its conversation was built with,
/// after a change of it was recorded in this process: the listing is
/// compared with the mob's record as it is now, not with what the process
/// read at its start, so the listed text is recorded as the record's next
/// revision and the agent runs on it.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_listed_again_with_its_first_text_gets_it_recorded() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(
        temp.path(),
        &fresh_mob_id(),
        vec![configured_spec(&["Answer in ALPHA style."])],
    )
    .await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;
    rig.configure(&["Answer in BETA style."]).await;
    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "SECOND-TURN").await;

    rig.roster
        .remove(&AgentIdentity::parse(CONFIGURED).expect("an identity"));
    rig.roster_pass().await;
    rig.configure(&["Answer in ALPHA style."]).await;
    let record = rig.record(CONFIGURED).await.expect("the agent's record");
    assert_eq!(
        (record["revision"].clone(), record["effect"].clone()),
        (json!(2), json!("active")),
        "the listing recorded the listed text: {record:#?}"
    );
    rig.turn(CONFIGURED, "FIRST-AFTER-RELISTING").await;
    let request = entries(&rig.request_messages("FIRST-AFTER-RELISTING"));
    assert!(
        request
            .last()
            .is_some_and(|entry| carries(entry, &["Answer in ALPHA style."])),
        "the run that woke the relisted agent carries the listed text: {request:#?}"
    );
    rig.shutdown().await;
}

/// An edit of an archived agent, which has a conversation and no seated
/// member: the change is recorded, nothing is woken, and the agent runs on
/// it after its unarchive.
///
/// The unarchived agent is seated dormant on its conversation, and the mob
/// owes it the record: the send that wakes it has the record written once
/// the conversation is loaded and before the agent is live, so the run that
/// woke it carries the entry, once.
///
/// RED while an agent with no seated member was read as never built: the
/// step answered `applies_at_next_run`, wrote nothing, and the unarchived
/// agent ran on its earlier text.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_of_an_archived_agent_reaches_it_after_its_unarchive() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(temp.path(), &fresh_mob_id(), vec![configured_spec(&[])]).await;
    rig.create(&["Keep ALPHA records."]).await;
    rig.turn(CREATED, "FIRST-TURN").await;
    let archived = rig
        .mob()
        .archive_identity(
            meerkat_mob::IdentityArchiveChange::new(operation("archive"), host(), CREATED),
            allow(),
        )
        .await;
    assert!(
        matches!(
            archived,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "{archived:?}"
    );

    rig.update(
        "update-one",
        &["Keep ALPHA records."],
        &["Keep BETA records."],
    )
    .await;
    assert_eq!(
        rig.after_update(&["Keep ALPHA records."], &["Keep BETA records."])
            .await,
        InstructionOutcome::AppliesAtNextRun
    );
    let record = rig.record(CREATED).await;
    assert_eq!(
        record
            .as_ref()
            .map(|record| (record["revision"].clone(), record["effect"].clone())),
        Some((json!(1), json!("active"))),
        "the change of the archived agent is recorded: {record:#?}"
    );

    let unarchived = rig
        .mob()
        .unarchive_identity(
            meerkat_mob::IdentityArchiveChange::new(operation("unarchive"), host(), CREATED),
            allow(),
        )
        .await;
    assert!(
        matches!(
            unarchived,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "{unarchived:?}"
    );
    assert!(
        rig.dormant(CREATED),
        "the unarchive seats the agent without loading its conversation"
    );
    rig.turn(CREATED, "FIRST-AFTER-UNARCHIVE").await;
    let request = entries(&rig.request_messages("FIRST-AFTER-UNARCHIVE"));
    assert_eq!(
        request.len(),
        1,
        "the run that woke the agent carries the entry: {request:#?}"
    );
    assert!(
        carries(&request[0], &["Keep BETA records."]),
        "the unarchived agent runs on the change: {}",
        request[0]
    );
    rig.turn(CREATED, "SECOND-AFTER-UNARCHIVE").await;
    assert_eq!(
        entries(&rig.request_messages("SECOND-AFTER-UNARCHIVE")).len(),
        1,
        "the entry is in the conversation once"
    );
    rig.shutdown().await;
}

/// Send `marker` to `identity` through the send door and return once the
/// send is admitted, without waiting for its run.
async fn send_only(rig: &Rig, identity: &str, marker: &str) {
    let sent = rig
        .rpc(
            "meta/send",
            json!({"identity": identity, "content": marker}),
        )
        .await;
    assert!(sent["error"].is_null(), "the send is admitted: {sent:#?}");
}

/// A change of an archived agent's row that nothing reported before the
/// gateway stopped. The next start records nothing for it: a start reads
/// no conversation on behalf of an agent whose record is its row. Its
/// unarchive through Core's handle is no delivery and records nothing
/// either. The agent's first delivery after the start compares it against
/// the conversation its archive kept and records the change before the
/// delivery is submitted, and the run that delivery wakes carries the entry.
#[tokio::test(flavor = "multi_thread")]
async fn an_archived_agents_change_made_before_a_stop_is_recorded_at_its_first_delivery_after_a_start()
 {
    let temp = tempfile::tempdir().unwrap();
    let mob = fresh_mob_id();
    let mut rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    rig.create(&["Keep ALPHA records."]).await;
    rig.turn(CREATED, "FIRST-TURN").await;
    let archived = rig
        .mob()
        .archive_identity(
            meerkat_mob::IdentityArchiveChange::new(operation("archive"), host(), CREATED),
            allow(),
        )
        .await;
    assert!(
        matches!(
            archived,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "{archived:?}"
    );
    rig.update(
        "update-one",
        &["Keep ALPHA records."],
        &["Keep BETA records."],
    )
    .await;
    assert_eq!(
        rig.record(CREATED).await,
        None,
        "nothing reported the change"
    );
    rig.shutdown_for_reopen().await;

    let mut rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    assert_eq!(
        rig.record(CREATED).await,
        None,
        "the start alone records nothing for the archived agent"
    );
    let unarchived = rig
        .mob()
        .unarchive_identity(
            meerkat_mob::IdentityArchiveChange::new(operation("unarchive"), host(), CREATED),
            allow(),
        )
        .await;
    assert!(
        matches!(
            unarchived,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "{unarchived:?}"
    );
    assert_eq!(
        rig.record(CREATED).await,
        None,
        "an unarchive through Core's handle is no delivery: nothing is recorded"
    );
    assert!(
        rig.dormant(CREATED),
        "the agent is seated again without being woken"
    );

    send_only(&rig, CREATED, "FIRST-AFTER-UNARCHIVE").await;
    let record = rig.record(CREATED).await;
    assert_eq!(
        record
            .as_ref()
            .map(|record| (record["revision"].clone(), record["effect"].clone())),
        Some((json!(1), json!("active"))),
        "the record exists when the agent's first delivery answers: {record:#?}"
    );
    assert!(
        rig.asked("FIRST-AFTER-UNARCHIVE").await,
        "the delivery's run is asked"
    );
    rig.settled(CREATED, "FIRST-AFTER-UNARCHIVE").await;
    let request = entries(&rig.request_messages("FIRST-AFTER-UNARCHIVE"));
    assert_eq!(
        request.len(),
        1,
        "the run that delivery woke carries the entry: {request:#?}"
    );
    assert!(
        carries(&request[0], &["Keep BETA records."]),
        "the unarchived agent runs on the change: {}",
        request[0]
    );
    rig.shutdown().await;
}

/// An update whose change a delivery door recorded first (the door read the
/// changed row between the update's commit and its step): the step still
/// answers when the change applies, and writes nothing again.
///
/// RED while the step answered `unchanged` whenever the record already held
/// the text: an update that did change the instructions told its caller
/// nothing had changed.
#[tokio::test(flavor = "multi_thread")]
async fn an_update_whose_change_a_door_recorded_first_answers_when_it_applies() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(temp.path(), &fresh_mob_id(), vec![configured_spec(&[])]).await;
    rig.create(&["Keep ALPHA records."]).await;
    rig.turn(CREATED, "FIRST-TURN").await;
    rig.update(
        "update-one",
        &["Keep ALPHA records."],
        &["Keep BETA records."],
    )
    .await;
    rig.turn(CREATED, "DOOR-TURN").await;
    assert_eq!(
        rig.record(CREATED).await.expect("the door's record")["revision"],
        json!(1),
        "the door that read the changed row recorded it"
    );

    assert_eq!(
        rig.after_update(&["Keep ALPHA records."], &["Keep BETA records."])
            .await,
        InstructionOutcome::AppliesAtNextRun,
        "the update's step answers when its change applies"
    );
    assert_eq!(
        rig.record(CREATED).await.expect("the record")["revision"],
        json!(1),
        "and writes nothing again"
    );
    rig.shutdown().await;
}

/// An update that leaves the sections that count as they are (other fields
/// of the row changed, or only an empty section came or went) records
/// nothing and answers `unchanged`.
#[tokio::test(flavor = "multi_thread")]
async fn an_update_that_leaves_the_sections_as_they_are_writes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(temp.path(), &fresh_mob_id(), vec![configured_spec(&[])]).await;
    rig.create(&["Keep ALPHA records."]).await;
    rig.turn(CREATED, "FIRST-TURN").await;
    assert_eq!(
        rig.after_update(&["Keep ALPHA records.", ""], &["Keep ALPHA records."])
            .await,
        InstructionOutcome::Unchanged
    );
    assert_eq!(rig.record(CREATED).await, None, "nothing is recorded");
    rig.turn(CREATED, "SECOND-TURN").await;
    assert!(
        entries(&rig.transcript(CREATED).await).is_empty(),
        "and nothing is appended"
    );
    rig.shutdown().await;
}

/// The store-owned agent built with one text, its row changed to another
/// through Core's handle with nothing reporting the change, and the
/// gateway stopped: the state a start finds. Answers the mob's id.
async fn store_owned_agent_changed_before_a_stop(state: &Path) -> String {
    let mob = fresh_mob_id();
    let mut rig = boot(state, &mob, vec![configured_spec(&[])]).await;
    rig.create(&["Keep ALPHA records."]).await;
    rig.turn(CREATED, "FIRST-TURN").await;
    rig.update(
        "update-one",
        &["Keep ALPHA records."],
        &["Keep BETA records."],
    )
    .await;
    assert_eq!(
        rig.record(CREATED).await,
        None,
        "nothing reported the change"
    );
    rig.shutdown_for_reopen().await;
    mob
}

/// The revision of `name`'s instruction record, if the mob holds one.
async fn record_revision(rig: &Rig, name: &str) -> Option<Value> {
    rig.record(name)
        .await
        .map(|record| record["revision"].clone())
}

/// A change of a store-owned agent's row that nothing reported before the
/// gateway stopped. The next start records nothing for it and wakes
/// nothing: rows can be many, and a start reads no conversation on behalf
/// of one. A read of the agent records nothing either. The agent's first
/// delivery after the start records the change before the delivery is
/// submitted, and the run that delivery wakes carries the text, as a
/// configured agent's first run after a start does.
#[tokio::test(flavor = "multi_thread")]
async fn a_store_owned_agents_change_made_before_a_stop_is_recorded_at_its_first_delivery_after_a_start()
 {
    let temp = tempfile::tempdir().unwrap();
    let mob = store_owned_agent_changed_before_a_stop(temp.path()).await;

    let mut rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    assert_eq!(
        record_revision(&rig, CREATED).await,
        None,
        "the start alone records nothing"
    );
    let read = rig.rpc("meta/identity/get", json!({"name": CREATED})).await;
    assert_eq!(
        read["result"]["instructions"],
        json!(["Keep BETA records."]),
        "the agent reads with its current text: {read:#}"
    );
    assert_eq!(
        record_revision(&rig, CREATED).await,
        None,
        "a read of the agent, and of its instruction status, records nothing"
    );
    assert!(rig.dormant(CREATED), "the start and the reads woke nothing");

    send_only(&rig, CREATED, "SECOND-TURN").await;
    assert_eq!(
        record_revision(&rig, CREATED).await,
        Some(json!(1)),
        "the record exists when the agent's first delivery answers"
    );
    assert!(
        rig.asked("SECOND-TURN").await,
        "the delivery's run is asked"
    );
    rig.settled(CREATED, "SECOND-TURN").await;
    let request = entries(&rig.request_messages("SECOND-TURN"));
    assert_eq!(
        request.len(),
        1,
        "the run that delivery woke carries the entry: {request:#?}"
    );
    assert!(carries(&request[0], &["Keep BETA records."]));
    rig.shutdown().await;
}

/// The first change of the agent through the identity methods after a
/// start is a use of it too: an update that names no instructions records
/// the change nothing reported before the stop, says nothing of
/// instructions in its answer and wakes nothing, and the agent's next run
/// carries the text.
#[tokio::test(flavor = "multi_thread")]
async fn a_store_owned_agents_change_made_before_a_stop_is_recorded_at_its_first_change_after_a_start()
 {
    let temp = tempfile::tempdir().unwrap();
    let mob = store_owned_agent_changed_before_a_stop(temp.path()).await;

    let mut rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    assert!(
        rig.runtime
            .attach_identity_policy(identity_policy(), IdentityFamilyOptions::new()),
        "the runtime serves identities and takes the policy"
    );
    assert_eq!(
        record_revision(&rig, CREATED).await,
        None,
        "the start alone records nothing"
    );
    let read = rig.rpc("meta/identity/get", json!({"name": CREATED})).await;
    let digest = read["result"]["spec_digest"].clone();
    assert!(digest.is_string(), "the agent reads: {read:#}");
    let updated = rig
        .rpc(
            "meta/identity/update",
            json!({"request_id": "rename-1", "name": CREATED, "expected_spec_digest": digest,
                   "set": {"display_name": "Keeper"}}),
        )
        .await;
    assert_eq!(updated["result"]["outcome"], json!("done"), "{updated:#}");
    assert!(
        updated["result"]["agents"][0].get("instructions").is_none(),
        "an update that names no instructions says nothing of them: {updated:#}"
    );
    assert_eq!(
        record_revision(&rig, CREATED).await,
        Some(json!(1)),
        "the record exists when the agent's first change answers"
    );
    assert!(rig.dormant(CREATED), "a change wakes nothing");

    rig.turn(CREATED, "SECOND-TURN").await;
    let request = entries(&rig.request_messages("SECOND-TURN"));
    assert_eq!(
        request.len(),
        1,
        "the agent's next run carries the entry: {request:#?}"
    );
    assert!(carries(&request[0], &["Keep BETA records."]));
    rig.shutdown().await;
}

/// An agent that is archived when a start finds its row changed with no
/// record, and that is changed through the identity methods while it is
/// still archived. That change is its first use after the start, so the
/// comparison owed to it runs then, against the conversation its
/// retirement kept: no member holds the agent, and the record is written
/// while it is archived. The agent's first run after its unarchive carries
/// the entry, and nothing is written again.
#[tokio::test(flavor = "multi_thread")]
async fn an_archived_agents_unrecorded_change_is_recorded_at_its_first_change_while_archived() {
    let temp = tempfile::tempdir().unwrap();
    let mob = fresh_mob_id();
    let mut rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    rig.create(&["Keep ALPHA records."]).await;
    rig.turn(CREATED, "FIRST-TURN").await;
    let archived = rig
        .mob()
        .archive_identity(
            meerkat_mob::IdentityArchiveChange::new(operation("archive"), host(), CREATED),
            allow(),
        )
        .await;
    assert!(
        matches!(
            archived,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "{archived:?}"
    );
    rig.update(
        "update-one",
        &["Keep ALPHA records."],
        &["Keep BETA records."],
    )
    .await;
    assert_eq!(
        rig.record(CREATED).await,
        None,
        "nothing reported the change"
    );
    rig.shutdown_for_reopen().await;

    let mut rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    assert!(
        rig.runtime
            .attach_identity_policy(identity_policy(), IdentityFamilyOptions::new()),
        "the runtime serves identities and takes the policy"
    );
    assert_eq!(
        record_revision(&rig, CREATED).await,
        None,
        "the start alone records nothing for the archived agent"
    );

    // The agent's first change after the start, while it is archived; it
    // leaves the instructions as they are.
    let read = rig.rpc("meta/identity/get", json!({"name": CREATED})).await;
    let digest = read["result"]["spec_digest"].clone();
    assert!(digest.is_string(), "the archived agent reads: {read:#}");
    let updated = rig
        .rpc(
            "meta/identity/update",
            json!({"request_id": "rename-1", "name": CREATED, "expected_spec_digest": digest,
                   "set": {"display_name": "Keeper"}}),
        )
        .await;
    assert_eq!(updated["result"]["outcome"], json!("done"), "{updated:#}");
    assert_eq!(
        record_revision(&rig, CREATED).await,
        Some(json!(1)),
        "the record exists when the archived agent's first change answers: it was compared \
         with the conversation its retirement kept"
    );

    let unarchived = rig
        .mob()
        .unarchive_identity(
            meerkat_mob::IdentityArchiveChange::new(operation("unarchive"), host(), CREATED),
            allow(),
        )
        .await;
    assert!(
        matches!(
            unarchived,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "{unarchived:?}"
    );
    rig.turn(CREATED, "FIRST-AFTER-UNARCHIVE").await;
    let request = entries(&rig.request_messages("FIRST-AFTER-UNARCHIVE"));
    assert_eq!(
        request.len(),
        1,
        "the unarchived agent's first run carries the entry: {request:#?}"
    );
    assert!(
        carries(&request[0], &["Keep BETA records."]),
        "the unarchived agent runs on the change: {}",
        request[0]
    );
    assert_eq!(
        record_revision(&rig, CREATED).await,
        Some(json!(1)),
        "nothing was written again"
    );
    rig.shutdown().await;
}

/// The limit, pinned as it is: a run the mob starts itself, with no
/// delivery through the gateway before it, runs on the instructions the
/// agent's conversation holds and records nothing. The change nothing
/// reported before the stop is recorded by the first delivery after it and
/// reaches a run that starts after that.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_the_mob_starts_itself_before_any_delivery_records_nothing_and_the_next_delivery_does()
 {
    let temp = tempfile::tempdir().unwrap();
    let mob = store_owned_agent_changed_before_a_stop(temp.path()).await;

    let mut rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    assert_eq!(
        record_revision(&rig, CREATED).await,
        None,
        "the start alone records nothing"
    );
    // The host's own work, admitted through Core's handle: no delivery door
    // of the gateway is passed, and Core wakes the member itself.
    let handle = rig.mob();
    let member = handle
        .get_member(&Rig::member(CREATED))
        .await
        .expect("Core's roster read")
        .expect("Core holds the member");
    tokio::time::timeout(
        TURN_BOUND,
        handle.submit_work_with_mode(
            member.agent_runtime_id,
            member.fence_token,
            meerkat_mob::WorkRef::new(),
            meerkat_mob::WorkSpec::new("MOB-STARTED-RUN", meerkat_mob::WorkOrigin::Internal),
            meerkat_core::types::HandlingMode::Queue,
        ),
    )
    .await
    .expect("the submit is answered")
    .expect("Core admits the work");
    assert!(
        rig.asked("MOB-STARTED-RUN").await,
        "the mob's own run is asked"
    );
    rig.settled(CREATED, "MOB-STARTED-RUN").await;
    let request = entries(&rig.request_messages("MOB-STARTED-RUN"));
    assert!(
        request.is_empty(),
        "a run with no delivery before it runs on what its conversation holds: {request:#?}"
    );
    assert_eq!(
        record_revision(&rig, CREATED).await,
        None,
        "and it records nothing"
    );

    send_only(&rig, CREATED, "FIRST-DELIVERY").await;
    assert_eq!(
        record_revision(&rig, CREATED).await,
        Some(json!(1)),
        "the record exists when the first delivery answers"
    );
    assert!(
        rig.asked("FIRST-DELIVERY").await,
        "the delivery's run is asked"
    );
    rig.settled(CREATED, "FIRST-DELIVERY").await;
    rig.recorded(CREATED).await;
    rig.turn(CREATED, "LATER-TURN").await;
    let request = entries(&rig.request_messages("LATER-TURN"));
    assert_eq!(
        request.len(),
        1,
        "a run that starts after the record carries the entry: {request:#?}"
    );
    assert!(carries(&request[0], &["Keep BETA records."]));
    rig.shutdown().await;
}

/// A start compares no agent whose record is its row. Three such agents,
/// each with a conversation, a change nothing reported before the stop and
/// no instruction record: after the start alone the mob holds no record of
/// any of them. A comparison that ran would have written one, and the
/// comparison is the only reader of a conversation's recorded sections (the
/// source guard pins that). One delivery to one of them records that one
/// and no other.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_compares_no_store_owned_agent_and_a_delivery_compares_its_own() {
    const ROWS: [&str; 3] = ["row-a", "row-b", "row-c"];
    let spec = |name: &str, instructions: &str| {
        meerkat_mob::CreatedIdentitySpec::new(name, "worker")
            .with_additional_instructions(vec![instructions.to_string()])
    };
    let temp = tempfile::tempdir().unwrap();
    let mob = fresh_mob_id();
    let mut rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    let created = rig
        .mob()
        .create_store_owned_identities(
            meerkat_mob::StoreOwnedIdentityCreate::new(
                operation("create-rows"),
                host(),
                ROWS.iter()
                    .map(|name| {
                        meerkat_mob::CreatedIdentityRequest::new(spec(name, "Keep ALPHA records."))
                    })
                    .collect(),
            ),
            allow(),
        )
        .await
        .map(|created| created.change);
    assert!(
        matches!(
            created,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "Core creates the agents: {created:?}"
    );
    for name in ROWS {
        rig.turn(name, &format!("FIRST-TURN-OF-{name}")).await;
        rig.update_spec(
            &format!("update-{name}"),
            spec(name, "Keep ALPHA records."),
            spec(name, "Keep BETA records."),
        )
        .await;
        assert_eq!(
            record_revision(&rig, name).await,
            None,
            "nothing reported {name}'s change"
        );
    }
    rig.shutdown_for_reopen().await;

    let mut rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    for name in ROWS {
        assert_eq!(
            record_revision(&rig, name).await,
            None,
            "the start compared nothing for {name}"
        );
        assert!(rig.dormant(name), "the start woke nothing: {name}");
    }

    send_only(&rig, "row-b", "DELIVERY-TO-ROW-B").await;
    assert_eq!(
        record_revision(&rig, "row-b").await,
        Some(json!(1)),
        "the delivery recorded its own agent's change"
    );
    for name in ["row-a", "row-c"] {
        assert_eq!(
            record_revision(&rig, name).await,
            None,
            "a delivery to another agent compares nothing for {name}"
        );
    }
    assert!(
        rig.asked("DELIVERY-TO-ROW-B").await,
        "the delivery's run is asked"
    );
    rig.settled("row-b", "DELIVERY-TO-ROW-B").await;
    rig.shutdown().await;
}

/// Wait until `identity`'s durable transcript holds `marker` and an
/// assistant row after it, whatever role the door stored the delivery
/// under: the run that delivery woke has ended.
async fn run_ended(rig: &Rig, identity: &str, marker: &str) {
    let deadline = tokio::time::Instant::now() + TURN_BOUND;
    loop {
        let transcript = rig.transcript(identity).await;
        let asked = transcript
            .iter()
            .position(|row| row["role"] != "block_assistant" && row.to_string().contains(marker));
        if asked.is_some_and(|asked| {
            transcript[asked..]
                .iter()
                .any(|row| row["role"] == "block_assistant")
        }) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the run asked {marker} is in {identity}'s transcript: {transcript:#?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// What a delivery door owes the store-owned agent whose change nothing
/// recorded before the stop, once the door admitted the agent's first
/// delivery after the start (`marker`): the record exists when the door
/// answers, the run that delivery wakes carries the entry with the current
/// text, and the change is recorded once (a later run through the send
/// door, which finds the agent compared, writes nothing: the same revision,
/// and one entry in the agent's conversation).
async fn first_delivery_recorded_the_change_once(rig: &mut Rig, marker: &str) {
    assert_eq!(
        record_revision(rig, CREATED).await,
        Some(json!(1)),
        "the record exists when the agent's first delivery answers"
    );
    assert!(rig.asked(marker).await, "the delivery's run is asked");
    run_ended(rig, CREATED, marker).await;
    let request = entries(&rig.request_messages(marker));
    assert_eq!(
        request.len(),
        1,
        "the run that delivery woke carries the entry: {request:#?}"
    );
    assert!(
        carries(&request[0], &["Keep BETA records."]),
        "the entry carries the whole current text: {}",
        request[0]
    );

    rig.turn(CREATED, "LATER-TURN").await;
    assert_eq!(
        record_revision(rig, CREATED).await,
        Some(json!(1)),
        "a later delivery writes nothing more"
    );
    assert_eq!(
        entries(&rig.transcript(CREATED).await).len(),
        1,
        "the agent's conversation holds the entry once"
    );
}

/// The keyed send is a delivery door of its own (`meta/send` with an
/// `idempotency_key`, committed as a continuation): after a start it is the
/// first use of an agent whose change nothing recorded before the stop, so
/// it records the change before the continuation is committed, and the run
/// it wakes carries the entry.
#[tokio::test(flavor = "multi_thread")]
async fn a_store_owned_agents_unrecorded_change_is_recorded_at_its_first_keyed_send_after_a_start()
{
    let temp = tempfile::tempdir().unwrap();
    let mob = store_owned_agent_changed_before_a_stop(temp.path()).await;

    let mut rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    assert_eq!(
        record_revision(&rig, CREATED).await,
        None,
        "the start alone records nothing"
    );
    assert!(rig.dormant(CREATED), "the start woke nothing");

    let sent = rig
        .rpc(
            "meta/send",
            json!({"identity": CREATED, "content": "KEYED-TURN", "idempotency_key": "keyed-1"}),
        )
        .await;
    assert!(
        sent["result"]["continuation"].is_object(),
        "the keyed send is committed: {sent:#?}"
    );
    first_delivery_recorded_the_change_once(&mut rig, "KEYED-TURN").await;
    rig.shutdown().await;
}

/// The dispatch is a delivery door of its own (`meta/dispatch`; a schedule
/// fire addressed to the agent passes the same door, with the scheduler's
/// origin): after a start it is the first use of an agent whose change
/// nothing recorded before the stop, so it records the change before the
/// work is submitted, and the run it wakes carries the entry.
#[tokio::test(flavor = "multi_thread")]
async fn a_store_owned_agents_unrecorded_change_is_recorded_at_its_first_dispatch_after_a_start() {
    let temp = tempfile::tempdir().unwrap();
    let mob = store_owned_agent_changed_before_a_stop(temp.path()).await;

    let mut rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    assert_eq!(
        record_revision(&rig, CREATED).await,
        None,
        "the start alone records nothing"
    );
    assert!(rig.dormant(CREATED), "the start woke nothing");

    let dispatched = rig
        .rpc(
            "meta/dispatch",
            json!({"identity": CREATED,
                   "dispatch_input": {"content": "DISPATCHED-TURN", "origin": "scheduler"}}),
        )
        .await;
    assert!(
        dispatched["error"].is_null() && dispatched["result"]["fencing_token"].is_number(),
        "the dispatch is admitted: {dispatched:#?}"
    );
    first_delivery_recorded_the_change_once(&mut rig, "DISPATCHED-TURN").await;
    rig.shutdown().await;
}

/// What the governed row's host answers every bind with.
const BIND_REFUSED: &str = "the row's host binds nothing";

/// The trusted host's binder of the governed row: it refuses every bind, so
/// nothing is submitted through the governed door.
struct RefusingBinder;

#[async_trait::async_trait]
impl GovernedInputBinder for RefusingBinder {
    async fn try_bind(
        &self,
        _context: &GovernedBindContext,
        _input: meerkat_runtime::Input,
    ) -> Result<BoundGovernedInput, GovernedBindError> {
        Err(GovernedBindRefusal::denied(BIND_REFUSED).into())
    }

    fn retain_unresolved(&self, _settlement: Box<dyn GovernedSettlement>, _detail: &str) {
        panic!("nothing is submitted, so no admission is left unresolved");
    }
}

/// The governed send is a delivery door of its own (a trusted host's
/// governed input): after a start it is the first use of an agent whose
/// change nothing recorded before the stop, so it records the change before
/// the input reaches the host's bind. This row's host refuses the bind, so
/// the door submits nothing and wakes no run: a launch that takes
/// instruction records binds no governed input in this rig, and a governed
/// launch takes no instruction record. The record the door wrote reaches
/// the agent's next run, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_store_owned_agents_unrecorded_change_is_recorded_at_its_first_governed_send_after_a_start()
 {
    let temp = tempfile::tempdir().unwrap();
    let mob = store_owned_agent_changed_before_a_stop(temp.path()).await;

    let mut rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    assert_eq!(
        record_revision(&rig, CREATED).await,
        None,
        "the start alone records nothing"
    );

    let sent = rig
        .runtime
        .identity_runtime()
        .expect("identity runtime installed")
        .send_governed_with_turn_ticket(
            &AgentIdentity::parse(CREATED).expect("the agent's name"),
            None,
            meerkat_runtime::Input::Prompt(meerkat_runtime::PromptInput::new(
                "GOVERNED-INPUT",
                None,
            )),
            Arc::new(RefusingBinder),
        )
        .await;
    assert!(
        matches!(
            &sent,
            Err(IdentityRuntimeError::GovernedInput(GovernedInputError::Refused(refusal)))
                if refusal.detail == BIND_REFUSED
        ),
        "the governed send reaches the host's bind, which refuses it: {sent:?}"
    );
    assert_eq!(
        record_revision(&rig, CREATED).await,
        Some(json!(1)),
        "the record exists when the governed door answers"
    );
    assert!(
        rig.requests.lock().unwrap().is_empty(),
        "the refused governed input ran nothing"
    );

    rig.recorded(CREATED).await;
    rig.turn(CREATED, "AFTER-GOVERNED").await;
    let request = entries(&rig.request_messages("AFTER-GOVERNED"));
    assert_eq!(
        request.len(),
        1,
        "the agent's next run carries the entry: {request:#?}"
    );
    assert!(
        carries(&request[0], &["Keep BETA records."]),
        "the entry carries the whole current text: {}",
        request[0]
    );
    assert_eq!(
        record_revision(&rig, CREATED).await,
        Some(json!(1)),
        "the send door after it writes nothing more"
    );
    assert_eq!(
        entries(&rig.transcript(CREATED).await).len(),
        1,
        "the agent's conversation holds the entry once"
    );
    rig.shutdown().await;
}

/// A restart of an agent whose conversation was built with sections its
/// host's build customizer added after the spec's own: its recorded build
/// sections start with the spec's, so nothing is written at start.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_of_an_agent_built_with_customizer_sections_writes_nothing() {
    use meerkat_meta::identity_first::contracts::AgentCustomizer;
    use meerkat_meta::identity_first::{AgentBuildContext, AgentBuildDraft, CustomizerError};

    struct SectionCustomizer;

    #[async_trait::async_trait]
    impl AgentCustomizer for SectionCustomizer {
        async fn customize_build(
            &self,
            _context: &AgentBuildContext,
            _spec: &DurableAgentSpec,
            draft: &mut AgentBuildDraft,
        ) -> Result<(), CustomizerError> {
            draft
                .additional_instructions
                .push("A SECTION THE HOST'S CUSTOMIZER ADDS.".to_string());
            Ok(())
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let mob = fresh_mob_id();
    let alpha = vec![configured_spec(&["Answer in ALPHA style."])];
    let mut rig = boot_with(temp.path(), &mob, alpha.clone(), |builder| {
        builder.agent_customizer(Arc::new(SectionCustomizer))
    })
    .await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;
    rig.shutdown_for_reopen().await;

    let mut rig = boot_with(temp.path(), &mob, alpha, |builder| {
        builder.agent_customizer(Arc::new(SectionCustomizer))
    })
    .await;
    assert_eq!(
        rig.record(CONFIGURED).await,
        None,
        "the customizer's sections are no change of the agent's instructions"
    );
    rig.turn(CONFIGURED, "SECOND-TURN").await;
    assert!(
        entries(&rig.transcript(CONFIGURED).await).is_empty(),
        "nothing is appended"
    );
    rig.shutdown().await;
}

/// A host cannot write or revoke in the namespaces the platform keeps for
/// agents' own instructions, typed, and still reads the records there.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_write_to_the_reserved_namespaces_is_refused_and_their_records_are_readable() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(
        temp.path(),
        &fresh_mob_id(),
        vec![configured_spec(&["Answer in ALPHA style."])],
    )
    .await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;
    rig.configure(&["Answer in BETA style."]).await;

    for namespace in [NAMESPACE, "meerkat.identity.anything"] {
        let set = rig
            .rpc(
                "meta/set_instruction",
                json!({
                    "namespace": namespace,
                    "key": CONFIGURED,
                    "revision": 7,
                    "body": "A host's own text.",
                    "target": {"kind": "mob"},
                }),
            )
            .await;
        assert_eq!(
            (
                set["error"]["code"].clone(),
                set["error"]["data"]["instruction_set_code"].clone()
            ),
            (json!(-32602), json!("invalid_request")),
            "a host write to {namespace} is refused: {set:#?}"
        );
        let revoke = rig
            .rpc(
                "meta/revoke_instruction",
                json!({"namespace": namespace, "key": CONFIGURED, "revision": 7}),
            )
            .await;
        assert_eq!(
            (
                revoke["error"]["code"].clone(),
                revoke["error"]["data"]["instruction_set_code"].clone()
            ),
            (json!(-32602), json!("invalid_request")),
            "a host revoke in {namespace} is refused: {revoke:#?}"
        );
    }
    let record = rig.record(CONFIGURED).await.expect("the agent's record");
    assert_eq!(
        (
            record["namespace"].clone(),
            record["key"].clone(),
            record["revision"].clone(),
            record["effect"].clone(),
            record["target"].clone()
        ),
        (
            json!(NAMESPACE),
            json!(CONFIGURED),
            json!(1),
            json!("active"),
            json!({"kind": "member", "identity": CONFIGURED, "include_forks": true})
        ),
        "the status read shows the agent's record, untouched and with its fork scope: {record:#?}"
    );

    let own = rig
        .rpc(
            "meta/set_instruction",
            json!({
                "namespace": "app.example",
                "key": "tone",
                "revision": 1,
                "body": "Answer formally.",
                "target": {"kind": "mob"},
            }),
        )
        .await;
    assert!(
        own["error"].is_null(),
        "a host's own namespace is its own: {own:#?}"
    );
    rig.shutdown().await;
}

/// More than 64 agents each hold their own appended instruction: the mob
/// takes one record per agent whatever their number (one agent's snapshot
/// is what is bounded), and each agent's next run carries its own text and
/// nobody else's.
#[tokio::test(flavor = "multi_thread")]
async fn more_than_64_agents_each_get_their_own_appended_instruction() {
    const AGENTS: usize = 66;
    let names = (0..AGENTS)
        .map(|agent| format!("agent-{agent:02}"))
        .collect::<Vec<_>>();
    let spec = |name: &str, instructions: String| {
        meerkat_mob::CreatedIdentitySpec::new(name, "worker")
            .with_additional_instructions(vec![instructions])
    };
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(temp.path(), &fresh_mob_id(), vec![configured_spec(&[])]).await;
    let created = rig
        .mob()
        .create_store_owned_identities(
            meerkat_mob::StoreOwnedIdentityCreate::new(
                operation("create-many"),
                host(),
                names
                    .iter()
                    .map(|name| {
                        meerkat_mob::CreatedIdentityRequest::new(spec(
                            name,
                            format!("First text of {name}."),
                        ))
                    })
                    .collect(),
            ),
            allow(),
        )
        .await
        .map(|created| created.change);
    assert!(
        matches!(
            created,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "Core creates the agents: {created:?}"
    );
    for name in &names {
        rig.turn(name, &format!("FIRST-TURN-OF-{name}.")).await;
    }

    let identities = rig
        .runtime
        .identity_runtime()
        .expect("identity runtime installed");
    for name in &names {
        let (previous, current) = (
            format!("First text of {name}."),
            format!("Changed text of {name}."),
        );
        rig.update_spec(
            &format!("update-{name}"),
            spec(name, previous.clone()),
            spec(name, current.clone()),
        )
        .await;
        assert_eq!(
            identities
                .after_update(&rig.mob(), &changed(name, vec![previous], vec![current]),)
                .await,
            InstructionOutcome::AppliesAtNextRun,
            "{name}'s change is recorded"
        );
    }
    let records = rig
        .rpc("meta/instruction_status", json!({"namespace": NAMESPACE}))
        .await["result"]["desired"]
        .as_array()
        .map_or(0, Vec::len);
    assert_eq!(records, AGENTS, "one record per agent");

    for name in &names {
        rig.recorded(name).await;
        let marker = format!("SECOND-TURN-OF-{name}.");
        rig.turn(name, &marker).await;
        let request = entries(&rig.request_messages(&marker));
        assert_eq!(request.len(), 1, "{name} reads one entry: {request:#?}");
        assert!(
            carries(&request[0], &[&format!("Changed text of {name}.")]),
            "{name} reads its own text: {}",
            request[0]
        );
    }
    rig.shutdown().await;
}

/// The record's body is the fixed preamble and the spec's own sections:
/// nothing of the profile's prompt, and nothing a host's customizer adds to
/// a build.
#[tokio::test(flavor = "multi_thread")]
async fn the_record_carries_the_specs_sections_only() {
    use meerkat_meta::identity_first::contracts::AgentCustomizer;
    use meerkat_meta::identity_first::{AgentBuildContext, AgentBuildDraft, CustomizerError};

    struct SectionCustomizer;

    #[async_trait::async_trait]
    impl AgentCustomizer for SectionCustomizer {
        async fn customize_build(
            &self,
            _context: &AgentBuildContext,
            _spec: &DurableAgentSpec,
            draft: &mut AgentBuildDraft,
        ) -> Result<(), CustomizerError> {
            draft
                .additional_instructions
                .push("A SECTION THE HOST'S CUSTOMIZER ADDS.".to_string());
            Ok(())
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot_with(
        temp.path(),
        &fresh_mob_id(),
        vec![configured_spec(&[
            "Answer in ALPHA style.",
            "Cite sources.",
        ])],
        |builder| builder.agent_customizer(Arc::new(SectionCustomizer)),
    )
    .await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;
    let prompt = rig.transcript(CONFIGURED).await[0]["content"]
        .as_str()
        .expect("the first prompt")
        .to_string();
    assert!(
        prompt.contains("A SECTION THE HOST'S CUSTOMIZER ADDS.")
            && prompt.contains("Answer in ALPHA style."),
        "the first prompt holds the spec's and the customizer's sections"
    );

    rig.configure(&["Answer in BETA style.", "", "Cite sources."])
        .await;
    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "SECOND-TURN").await;
    let request = entries(&rig.request_messages("SECOND-TURN"));
    assert_eq!(request.len(), 1, "{request:#?}");
    let body = format!("{TEXT_PREAMBLE}\n\nAnswer in BETA style.\n\nCite sources.");
    assert!(
        carries_body(&request[0], &body),
        "the entry's body is the preamble and the spec's sections, byte for byte: {}",
        request[0]
    );
    let record = rig.record(CONFIGURED).await.expect("the agent's record");
    assert_eq!(
        record["content_sha256"],
        json!(meerkat_core::InstructionContentDigest::for_body(&body).to_string()),
        "the record's digest is that body's"
    );

    rig.configure(&[]).await;
    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "THIRD-TURN").await;
    let request = entries(&rig.request_messages("THIRD-TURN"));
    assert!(
        request
            .last()
            .is_some_and(|entry| carries_body(entry, WITHDRAWN_BODY)),
        "a spec with no instructions left withdraws them, in the fixed words: {request:#?}"
    );
    rig.shutdown().await;
}

/// A model that takes a system instruction only ahead of the conversation
/// takes a change at its next run, as every other model does: the change is
/// recorded, the step answers `applies_at_next_run`, the agent's next run
/// carries the entry ahead of the conversation, with no compaction, and the
/// status read says the change is in effect.
#[tokio::test(flavor = "multi_thread")]
async fn a_leading_prefix_only_model_takes_the_change_at_its_next_run() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(temp.path(), &fresh_mob_id(), vec![configured_spec(&[])]).await;
    rig.create_spec(created_spec_on("prefix", &["Keep ALPHA records."]))
        .await;
    rig.turn(CREATED, "FIRST-TURN").await;

    rig.update_spec(
        "update-one",
        created_spec_on("prefix", &["Keep ALPHA records."]),
        created_spec_on("prefix", &["Keep BETA records."]),
    )
    .await;
    assert_eq!(
        rig.after_update(&["Keep ALPHA records."], &["Keep BETA records."])
            .await,
        InstructionOutcome::AppliesAtNextRun
    );
    rig.recorded(CREATED).await;
    let status = rig.status(CREATED).await;
    assert_eq!(
        status["members"][0]["slots"][0]["state"],
        json!({"state": "pending", "reason": "awaiting_run_start"}),
        "the recorded change waits for the agent's next run: {status:#?}"
    );
    rig.turn(CREATED, "SECOND-TURN").await;
    let request = rig.request_messages("SECOND-TURN");
    let carried = entries(&request);
    assert_eq!(
        carried
            .iter()
            .filter(|entry| carries(entry, &["Keep BETA records."]))
            .count(),
        1,
        "the next run carries the updated entry exactly once: {carried:#?}"
    );
    let conversation = request
        .iter()
        .position(|message| message["role"] != "system")
        .expect("the request holds conversation rows");
    assert!(
        conversation > 1
            && request[conversation..]
                .iter()
                .all(|message| message["role"] != "system"),
        "every system row, the entry included, stands ahead of the conversation: {request:#?}"
    );
    assert!(
        request[conversation..].iter().any(|message| {
            message["role"] == "user"
                && message["content"]
                    .as_str()
                    .is_some_and(|text| text.contains("FIRST-TURN"))
        }),
        "the conversation is the one the agent had: nothing was compacted: {request:#?}"
    );
    let status = rig.status(CREATED).await;
    assert_eq!(
        status["members"][0]["slots"][0]["state"]["state"],
        json!("effective"),
        "the status read says the change is in effect: {status:#?}"
    );
    rig.shutdown().await;
}

/// An update that arrives while the agent's run is in flight answers by the
/// agent's model, as one that arrives between runs does: the answer is read
/// from the agent's committed session, which a run in flight does not hide.
#[tokio::test(flavor = "multi_thread")]
async fn an_update_during_a_run_in_flight_answers_by_the_agents_model() {
    for (profile, expected) in [
        ("worker", InstructionOutcome::AppliesAtNextRun),
        ("prefix", InstructionOutcome::AppliesAtNextRun),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let mut rig = boot(temp.path(), &fresh_mob_id(), vec![configured_spec(&[])]).await;
        rig.create_spec(created_spec_on(profile, &["Keep ALPHA records."]))
            .await;
        rig.turn(CREATED, "FIRST-TURN").await;

        let held = format!("{HOLD} the held run");
        let sent = rig
            .rpc("meta/send", json!({"identity": CREATED, "content": held}))
            .await;
        assert!(sent["error"].is_null(), "{sent:#?}");
        assert!(rig.asked(HOLD).await, "the held run is in flight");
        rig.update_spec(
            "update-one",
            created_spec_on(profile, &["Keep ALPHA records."]),
            created_spec_on(profile, &["Keep BETA records."]),
        )
        .await;
        assert_eq!(
            rig.after_update(&["Keep ALPHA records."], &["Keep BETA records."])
                .await,
            expected,
            "the answer of an update during a run of an agent on the profile {profile}"
        );
        rig.release.send_replace(true);
        rig.settled(CREATED, HOLD).await;
        rig.shutdown().await;
    }
}

mod governed {
    //! A host's native grant configuration that refuses everything: enough
    //! to make the runtime a governed one.

    use std::sync::Arc;

    use meerkat_authorization::clock::HostAuthorizationClock;
    use meerkat_authorization::grant_policy::{
        AdmittedWorkPolicyOwner, OperationPolicyOwner, WorkOwnerAllowance,
    };
    use meerkat_authorization::grants::{LocalGrantAuthority, LocalGrantConfiguration};
    use meerkat_authorization::policy::{LocalPolicyAllowance, LocalPolicyPurpose};
    use meerkat_authorization::publication::LocalAuthorizationPublication;
    use meerkat_authorization_contracts::evidence::EvidenceId;
    use meerkat_authorization_contracts::work_association::InputAuthorityAssociation;
    use meerkat_core::auth::{PrincipalKind, PrincipalRef};
    use meerkat_core::{OperationAuthorizationError, PreparedAuthorizationBinding};
    use meerkat_runtime::input_authority::NativeAdmissionError;
    use meerkat_runtime::meerkat_machine::NativeGrantWorkConfiguration;

    struct RefusingOwner;

    impl AdmittedWorkPolicyOwner for RefusingOwner {
        fn authorize_admitted_work(
            &self,
            _association: &InputAuthorityAssociation,
            _binding: &PreparedAuthorizationBinding,
            _purpose: LocalPolicyPurpose,
            _now_ms: u64,
        ) -> Result<WorkOwnerAllowance, OperationAuthorizationError> {
            Err(OperationAuthorizationError::Unavailable)
        }
    }

    impl OperationPolicyOwner for RefusingOwner {
        fn authorize_operation(
            &self,
            _association: &InputAuthorityAssociation,
            _binding: &PreparedAuthorizationBinding,
            _purpose: LocalPolicyPurpose,
            _now_ms: u64,
        ) -> Result<LocalPolicyAllowance, OperationAuthorizationError> {
            Err(OperationAuthorizationError::Unavailable)
        }
    }

    pub fn configuration() -> NativeGrantWorkConfiguration {
        let root = PrincipalRef::in_domain(
            PrincipalKind::ServiceAccount,
            "grant-owner",
            meerkat_core::TrustDomainId::new("instruction-append").expect("trust domain"),
        )
        .expect("service principal");
        let grants = Arc::new(
            LocalGrantAuthority::new(
                LocalGrantConfiguration {
                    root,
                    namespace: EvidenceId::new("instruction-append-grants").expect("namespace"),
                    generation: 1,
                },
                LocalAuthorizationPublication::new(),
                Arc::new(HostAuthorizationClock),
            )
            .expect("host grant owner"),
        );
        let ingress: Arc<meerkat_runtime::meerkat_machine::NativeIngressCheck> =
            Arc::new(|_, _, _, _| -> Result<(), NativeAdmissionError> {
                Err(OperationAuthorizationError::Unavailable.into())
            });
        NativeGrantWorkConfiguration {
            grants,
            ingress,
            invocation_owner: Arc::new(RefusingOwner),
            operation_owner: Arc::new(RefusingOwner),
            retained_resume: None,
            kept_original: None,
            require_scoped_destination: true,
            configured_mcp_attachment: None,
        }
    }
}

/// A governed runtime takes no instruction record: the change of an agent's
/// instructions answers `applies_at_next_session` with the typed reason
/// `prepared_authorization_required`, nothing is recorded, and the agent's
/// row holds the change all the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_governed_runtime_answers_prepared_authorization_required_and_keeps_the_change() {
    let temp = tempfile::tempdir().unwrap();
    let mob = fresh_mob_id();
    let mut rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    rig.create(&["Keep ALPHA records."]).await;
    rig.turn(CREATED, "FIRST-TURN").await;
    rig.shutdown_for_reopen().await;

    let rig = boot_with(temp.path(), &mob, vec![configured_spec(&[])], |builder| {
        builder.native_grant_work_configuration(governed::configuration())
    })
    .await;
    rig.update(
        "update-one",
        &["Keep ALPHA records."],
        &["Keep BETA records."],
    )
    .await;
    assert_eq!(
        rig.after_update(&["Keep ALPHA records."], &["Keep BETA records."])
            .await,
        InstructionOutcome::AppliesAtNextSession {
            reason: InstructionNextSessionReason::PreparedAuthorizationRequired
        }
    );
    assert_eq!(rig.record(CREATED).await, None, "no record was written");
    let row = rig
        .mob()
        .identity_record(&meerkat_mob::AgentIdentity::from(CREATED))
        .await;
    assert!(
        format!("{row:?}").contains("Keep BETA records."),
        "the agent's row holds the change: {row:?}"
    );
    rig.shutdown().await;
}

/// What a fork of an agent whose instructions changed runs on, one route
/// each, read from the fork's first request: whether it holds the agent's
/// first prompt text, how many entries carry the agent's whole changed text
/// (the fork's own entries of the agent's record), how many other entries
/// with a body it holds, and how many rows it reads as an inherited header
/// (an entry of its source, copied with the conversation, without its
/// text).
#[derive(Debug, PartialEq, Eq)]
struct ForkFacts {
    first_prompt_text: bool,
    entries_with_the_changed_text: usize,
    other_entries: usize,
    inherited_headers: usize,
}

fn fork_facts(request: &[Value]) -> ForkFacts {
    let whole = Value::Array(request.to_vec()).to_string();
    let entries = entries(request);
    let with_the_changed_text = entries
        .iter()
        .filter(|entry| carries(entry, &["Answer in BETA style."]))
        .count();
    ForkFacts {
        first_prompt_text: whole.contains("Answer in ALPHA style."),
        entries_with_the_changed_text: with_the_changed_text,
        other_entries: entries.len() - with_the_changed_text,
        inherited_headers: request
            .iter()
            .filter_map(|message| message["content"].as_str())
            .filter(|content| content.starts_with("[meerkat-inherited-operator-instructions-v1]"))
            .count(),
    }
}

/// The source of the three rows that fork an agent AFTER its change was
/// recorded: the configured agent on the profile with mob tools, built with
/// one text, changed to another, and run once on the change. Its record is
/// the agent's and its forks', so each fork taken from here on has the
/// record in its own snapshot.
async fn edited_fork_source(state: &Path) -> Rig {
    let mut rig = boot(
        state,
        &fresh_mob_id(),
        vec![spec_on("forker", &["Answer in ALPHA style."])],
    )
    .await;
    rig.turn(CONFIGURED, "FIRST-TURN").await;
    rig.roster
        .upsert(spec_on("forker", &["Answer in BETA style."]));
    rig.roster_pass().await;
    rig.recorded(CONFIGURED).await;
    rig.turn(CONFIGURED, "SECOND-TURN").await;
    assert_eq!(
        entries(&rig.request_messages("SECOND-TURN")).len(),
        1,
        "the source itself runs on its changed instructions"
    );
    rig
}

/// `fork_off`, the agent tool, after the change was recorded: the child's
/// first request. The child is a durable fork, which the source's record
/// selects: it copies the source's conversation (the first prompt, and the
/// source's entry as a header without its text) and holds its own entry
/// with the whole changed text, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_fork_off_child_of_an_edited_agent_holds_its_own_entry_once() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = edited_fork_source(temp.path()).await;
    let sent = rig
        .rpc(
            "meta/send",
            json!({"identity": CONFIGURED, "content": format!("{FORK_OFF} now")}),
        )
        .await;
    assert!(sent["error"].is_null(), "{sent:#?}");
    assert!(
        rig.asked("FORK-TASK-MARKER").await,
        "the fork child runs its task"
    );
    let facts = fork_facts(&rig.request_messages("FORK-TASK-MARKER"));
    eprintln!("MEASURED fork_off: {facts:?}");
    assert_eq!(
        facts,
        ForkFacts {
            first_prompt_text: true,
            entries_with_the_changed_text: 1,
            other_entries: 0,
            inherited_headers: 1,
        },
        "the child holds the copied first prompt, the source's entry as a header and its own \
         entry with the changed text, once"
    );
    rig.shutdown().await;
}

/// The durable fork (`UnifiedRuntime::fork_member`, which `meta/fork_member`
/// and a console side chat run), after the change was recorded: the child's
/// first request. The child reads the source's entry row as an inherited
/// header that names the record and its digest and holds no text, and
/// behind it its own entry of the same record, with the whole changed text,
/// once.
#[tokio::test(flavor = "multi_thread")]
async fn a_durable_fork_of_an_edited_agent_holds_its_own_entry_once() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = edited_fork_source(temp.path()).await;
    let forked = rig
        .runtime
        .fork_member(
            CONFIGURED,
            meerkat_mob::SpawnMemberSpec::new("forker", "durable-fork"),
            None,
        )
        .await;
    assert!(forked.is_ok(), "the durable fork commits: {forked:?}");
    let message = rig
        .rpc(
            "meta/send_message",
            json!({"member_id": "durable-fork", "message": "DURABLE-FORK-TURN"}),
        )
        .await;
    assert!(message["error"].is_null(), "{message:#?}");
    assert!(rig.asked("DURABLE-FORK-TURN").await, "the fork runs a turn");
    let request = rig.request_messages("DURABLE-FORK-TURN");
    let facts = fork_facts(&request);
    eprintln!("MEASURED durable fork: {facts:?}");
    assert_eq!(
        facts,
        ForkFacts {
            first_prompt_text: true,
            entries_with_the_changed_text: 1,
            other_entries: 0,
            inherited_headers: 1,
        },
        "the child reads the source's entry as a header without its text and holds its own \
         entry with the changed text, once"
    );
    let header = request
        .iter()
        .position(|message| {
            message["content"].as_str().is_some_and(|content| {
                content.starts_with("[meerkat-inherited-operator-instructions-v1]")
            })
        })
        .expect("the inherited header");
    let own = request
        .iter()
        .position(|message| {
            message["content"]
                .as_str()
                .is_some_and(|content| content.starts_with(ENTRY_HEADER))
        })
        .expect("the child's own entry");
    assert!(
        header < own,
        "the child's own entry follows the header it copied: header at {header}, entry at {own}"
    );
    rig.shutdown().await;
}

/// The helper fork (`meta/fork_helper`), after the change was recorded: the
/// helper's first request. A helper is a fresh one-shot member on its own
/// profile's prompt, handed the source's conversation as context: it does
/// not hold the source's first prompt text. The source's record selects it,
/// and it is born with the record: its first request holds its own entry
/// with the whole changed text, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_helper_fork_of_an_edited_agent_holds_its_own_entry_once() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = edited_fork_source(temp.path()).await;
    let helped = rig
        .rpc(
            "meta/fork_helper",
            json!({
                "source_member_id": CONFIGURED,
                "agent_identity": "helper-fork",
                "task": "HELPER-FORK-TASK: carry on",
                "result_label": "helper-result",
                "max_text_bytes": 4096,
            }),
        )
        .await;
    assert!(
        helped["error"].is_null(),
        "the helper fork runs: {helped:#?}"
    );
    assert!(
        rig.asked("HELPER-FORK-TASK").await,
        "the helper runs its task"
    );
    let facts = fork_facts(&rig.request_messages("HELPER-FORK-TASK"));
    eprintln!("MEASURED helper fork: {facts:?}");
    assert_eq!(
        facts,
        ForkFacts {
            first_prompt_text: false,
            entries_with_the_changed_text: 1,
            other_entries: 0,
            inherited_headers: 0,
        },
        "the helper holds its own entry with the changed text, once, and not the source's \
         first prompt"
    );
    rig.shutdown().await;
}

/// An agent created at run time that has a live fork is updated. The fork
/// was taken before the change, ran a turn and holds no entry. The record of
/// the change is the agent's and its forks': the fork's next run carries the
/// entry with the whole current text, once, the run after that holds the
/// same one entry, and the agent's own next run carries it once as well.
#[tokio::test(flavor = "multi_thread")]
async fn an_update_of_an_agent_with_a_live_fork_reaches_the_forks_next_run_once() {
    const FORK: &str = "live-fork";
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(temp.path(), &fresh_mob_id(), vec![configured_spec(&[])]).await;
    rig.create_spec(created_spec_on("forker", &["Keep ALPHA records."]))
        .await;
    rig.turn(CREATED, "FIRST-TURN").await;

    // The fork is taken before the change and runs a turn: no record exists.
    let forked = rig
        .runtime
        .fork_member(
            CREATED,
            meerkat_mob::SpawnMemberSpec::new("forker", FORK),
            None,
        )
        .await;
    assert!(forked.is_ok(), "the durable fork commits: {forked:?}");
    let message = rig
        .rpc(
            "meta/send_message",
            json!({"member_id": FORK, "message": "FORK-BEFORE-THE-CHANGE"}),
        )
        .await;
    assert!(message["error"].is_null(), "{message:#?}");
    assert!(
        rig.asked("FORK-BEFORE-THE-CHANGE").await,
        "the fork runs a turn"
    );
    assert!(
        entries(&rig.request_messages("FORK-BEFORE-THE-CHANGE")).is_empty(),
        "before the change the fork holds no entry"
    );
    run_ended(&rig, FORK, "FORK-BEFORE-THE-CHANGE").await;

    // The agent is updated while its fork is live.
    rig.update_spec(
        "update-one",
        created_spec_on("forker", &["Keep ALPHA records."]),
        created_spec_on("forker", &["Keep BETA records."]),
    )
    .await;
    assert_eq!(
        rig.after_update(&["Keep ALPHA records."], &["Keep BETA records."])
            .await,
        InstructionOutcome::AppliesAtNextRun
    );
    rig.recorded(CREATED).await;
    rig.member_recorded(CREATED, FORK).await;

    // The fork's next run carries the entry, once.
    let message = rig
        .rpc(
            "meta/send_message",
            json!({"member_id": FORK, "message": "FORK-AFTER-THE-CHANGE"}),
        )
        .await;
    assert!(message["error"].is_null(), "{message:#?}");
    assert!(
        rig.asked("FORK-AFTER-THE-CHANGE").await,
        "the fork runs a turn after the change"
    );
    let request = entries(&rig.request_messages("FORK-AFTER-THE-CHANGE"));
    assert_eq!(
        request.len(),
        1,
        "the fork's next run carries the entry of the agent's changed instructions: {request:#?}"
    );
    assert!(
        carries(&request[0], &["Keep BETA records."]),
        "the fork's entry carries the whole current text: {}",
        request[0]
    );
    run_ended(&rig, FORK, "FORK-AFTER-THE-CHANGE").await;

    // Once: the fork's run after that holds the same one entry, and the
    // agent's own next run holds one.
    let message = rig
        .rpc(
            "meta/send_message",
            json!({"member_id": FORK, "message": "FORK-LATER-TURN"}),
        )
        .await;
    assert!(message["error"].is_null(), "{message:#?}");
    assert!(rig.asked("FORK-LATER-TURN").await, "the fork runs again");
    let later = entries(&rig.request_messages("FORK-LATER-TURN"));
    assert_eq!(
        later, request,
        "the fork's conversation holds the entry once"
    );
    rig.turn(CREATED, "SECOND-TURN").await;
    let own = entries(&rig.request_messages("SECOND-TURN"));
    assert_eq!(
        own.len(),
        1,
        "the agent's own next run carries the entry once: {own:#?}"
    );
    assert!(
        carries(&own[0], &["Keep BETA records."]),
        "the agent's entry carries the whole current text: {}",
        own[0]
    );

    // One record serves the agent and its fork, and the status shows its
    // scope.
    let record = rig.record(CREATED).await.expect("the record");
    assert_eq!(record["revision"], json!(1), "{record:#?}");
    assert_eq!(
        record["target"],
        json!({"kind": "member", "identity": CREATED, "include_forks": true}),
        "the record is the agent's and its forks': {record:#?}"
    );
    rig.shutdown().await;
}

/// The fork of the rows that follow a record after it reached a live fork.
const LIVE_FORK: &str = "live-fork";

/// One turn of `fork`, a member that is no agent of the roster: the message
/// is sent, the run ends, and the messages of its request are answered.
async fn fork_turn(rig: &mut Rig, fork: &str, marker: &str) -> Vec<Value> {
    let message = rig
        .rpc(
            "meta/send_message",
            json!({"member_id": fork, "message": marker}),
        )
        .await;
    assert!(message["error"].is_null(), "{message:#?}");
    assert!(
        rig.asked(marker).await,
        "{fork} runs the turn asked {marker}"
    );
    run_ended(rig, fork, marker).await;
    rig.request_messages(marker)
}

/// An agent created at run time with a live durable fork ([`LIVE_FORK`]),
/// after a change of the agent's instructions reached both: the fork was
/// taken before the change, the agent was updated, and the fork ran once on
/// the change. Answers the rig and the fork's one entry.
async fn edited_agent_with_a_live_fork(state: &Path) -> (Rig, String) {
    let mut rig = boot(state, &fresh_mob_id(), vec![configured_spec(&[])]).await;
    rig.create_spec(created_spec_on("forker", &["Keep ALPHA records."]))
        .await;
    rig.turn(CREATED, "FIRST-TURN").await;
    let forked = rig
        .runtime
        .fork_member(
            CREATED,
            meerkat_mob::SpawnMemberSpec::new("forker", LIVE_FORK),
            None,
        )
        .await;
    assert!(forked.is_ok(), "the durable fork commits: {forked:?}");
    let before = fork_turn(&mut rig, LIVE_FORK, "FORK-BEFORE-THE-CHANGE").await;
    assert!(
        entries(&before).is_empty(),
        "before the change the fork holds no entry"
    );
    rig.update_spec(
        "update-one",
        created_spec_on("forker", &["Keep ALPHA records."]),
        created_spec_on("forker", &["Keep BETA records."]),
    )
    .await;
    assert_eq!(
        rig.after_update(&["Keep ALPHA records."], &["Keep BETA records."])
            .await,
        InstructionOutcome::AppliesAtNextRun
    );
    rig.recorded(CREATED).await;
    rig.member_recorded(CREATED, LIVE_FORK).await;
    let on_the_change = entries(&fork_turn(&mut rig, LIVE_FORK, "FORK-ON-THE-CHANGE").await);
    assert_eq!(
        on_the_change.len(),
        1,
        "the fork runs on the agent's changed instructions: {on_the_change:#?}"
    );
    assert!(
        carries(&on_the_change[0], &["Keep BETA records."]),
        "the fork's entry carries the whole current text: {}",
        on_the_change[0]
    );
    assert_eq!(
        rig.slots_in_effect(LIVE_FORK).await,
        1,
        "the agent's record is in effect in the fork"
    );
    let entry = on_the_change[0].clone();
    (rig, entry)
}

/// The removal of an agent revokes its record, and the record is the
/// agent's and its forks': a fork that is live and holds the entry is told
/// at its next run, by one appended revoke entry. The entry it held stays
/// in its conversation as it was and is no longer in effect, the run after
/// that repeats nothing, and nothing in the fork's conversation is
/// rewritten.
#[tokio::test(flavor = "multi_thread")]
async fn a_removal_of_an_agent_revokes_its_record_at_a_live_forks_next_run_once() {
    let temp = tempfile::tempdir().unwrap();
    let (mut rig, entry) = edited_agent_with_a_live_fork(temp.path()).await;
    let before = rig.transcript(LIVE_FORK).await;

    let removed = rig
        .mob()
        .remove_identity(
            meerkat_mob::IdentityRemoval::new(operation("remove"), host(), CREATED),
            allow(),
        )
        .await;
    assert!(
        matches!(
            removed,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "{removed:?}"
    );
    rig.runtime
        .identity_runtime()
        .expect("identity runtime installed")
        .after_removal(&rig.mob(), CREATED)
        .await;
    let record = rig
        .rpc(
            "meta/instruction_status",
            json!({"namespace": NAMESPACE, "key": CREATED}),
        )
        .await["result"]["desired"][0]
        .clone();
    assert_eq!(
        (record["revision"].clone(), record["effect"].clone()),
        (json!(2), json!("absent")),
        "the removal revoked the record: {record:#?}"
    );
    rig.member_recorded(CREATED, LIVE_FORK).await;

    // The fork's next run: the entry it held, as it was, and one revoke
    // entry behind it. Nothing of the record is in effect any more.
    let after = entries(&fork_turn(&mut rig, LIVE_FORK, "FORK-AFTER-THE-REMOVAL").await);
    assert_eq!(
        after.len(),
        2,
        "the fork's next run holds the entry and one revoke entry: {after:#?}"
    );
    assert_eq!(after[0], entry, "the entry the fork held is not rewritten");
    assert!(
        after[1].contains("change=\"revoke\"")
            && after[1].contains(&format!("key=\"{CREATED}\""))
            && after[1].contains("revokes=1")
            && !after[1].contains("Keep BETA records."),
        "the second entry revokes the agent's record and carries no text: {}",
        after[1]
    );
    assert_eq!(
        rig.slots_in_effect(LIVE_FORK).await,
        0,
        "nothing of the record is in effect in the fork"
    );

    // Once: the run after that holds the same two entries, and every row
    // the fork's conversation held before the removal is byte-identical.
    let later = entries(&fork_turn(&mut rig, LIVE_FORK, "FORK-LATER-TURN").await);
    assert_eq!(later, after, "the revoke reaches the fork once");
    assert_eq!(rig.slots_in_effect(LIVE_FORK).await, 0);
    let transcript = rig.transcript(LIVE_FORK).await;
    assert_eq!(
        transcript[..before.len()],
        before[..],
        "every earlier row of the fork's conversation is byte-identical"
    );
    rig.shutdown().await;
}

/// A reset of an agent must not take the agent's current instructions away
/// from a fork that still runs on them. The agent's instructions were
/// changed, its live fork got the entry, and the agent is reset: the agent's
/// fresh conversation is built from the current text, and the fork, which
/// keeps its conversation, still has the current text in effect at its next
/// run. It is not told that the text was withdrawn, and it does not fall
/// back to the earlier text of the first prompt it copied.
///
/// RED while the reset revokes the record for the agent AND its forks: the
/// fork's next run gets a revoke entry and nothing of the record is in
/// effect in it.
#[tokio::test(flavor = "multi_thread")]
async fn a_reset_of_an_agent_leaves_its_current_instructions_in_effect_in_a_live_fork() {
    let temp = tempfile::tempdir().unwrap();
    let (mut rig, _entry) = edited_agent_with_a_live_fork(temp.path()).await;

    rig.reset(CREATED).await;
    rig.turn(CREATED, "AGENT-AFTER-ITS-RESET").await;
    let fresh = rig.transcript(CREATED).await;
    assert!(
        fresh[0]["content"]
            .as_str()
            .is_some_and(|prompt| prompt.contains("Keep BETA records.")
                && !prompt.contains("Keep ALPHA records.")),
        "the agent's fresh conversation is built from the current text"
    );
    rig.member_recorded(CREATED, LIVE_FORK).await;

    let after = entries(&fork_turn(&mut rig, LIVE_FORK, "FORK-AFTER-THE-RESET").await);
    eprintln!(
        "MEASURED the fork's next run after its agent's reset: {} entries, {} slots in effect, \
         last entry: {}",
        after.len(),
        rig.slots_in_effect(LIVE_FORK).await,
        after.last().map_or("none", String::as_str)
    );
    assert_eq!(
        rig.slots_in_effect(LIVE_FORK).await,
        1,
        "after its agent's reset the fork still has the agent's current instructions in \
         effect: {after:#?}"
    );
    assert!(
        after
            .last()
            .is_some_and(|entry| carries(entry, &["Keep BETA records."])),
        "the last word the fork was given is the agent's current text: {after:#?}"
    );
    rig.shutdown().await;
}

/// The bytes of one agent's set of operator instructions, measured. An
/// agent's record is also its forks', and any member may be seated as a
/// fork of an agent, so the 1 MiB of one agent's set holds the shared
/// records, the agent's own record and the record of ONE other agent, the
/// longest: not the records of every other agent.
///
/// The host keeps 600,000 bytes of shared records. A first agent's record
/// of about 240,000 bytes fits. A second agent's record of the same size
/// does not (600,000 + 240,000 + 240,000 is past 1,048,576): its update
/// answers `active_set_budget_exceeded`, nothing is written and every
/// earlier record stays as it was. A record of about 200,000 bytes fits for
/// the second agent, and for a third one too, although the three agents'
/// records and the shared ones together are past 1 MiB.
#[tokio::test(flavor = "multi_thread")]
async fn one_agents_set_counts_the_longest_record_of_one_other_agent() {
    const SHARED: usize = 200_000;
    const LONG: usize = 240_000;
    const SHORTER: usize = 200_000;
    const LIMIT: usize = 1024 * 1024;
    fn spec(name: &str, instructions: String) -> meerkat_mob::CreatedIdentitySpec {
        meerkat_mob::CreatedIdentitySpec::new(name, "worker")
            .with_additional_instructions(vec![instructions])
    }
    /// Update `name`'s row from `previous` to `current` through Core and
    /// answer what the step after the commit says of the instructions.
    async fn update(
        rig: &Rig,
        name: &str,
        operation: &str,
        previous: String,
        current: String,
    ) -> InstructionOutcome {
        rig.update_spec(
            operation,
            spec(name, previous.clone()),
            spec(name, current.clone()),
        )
        .await;
        rig.runtime
            .identity_runtime()
            .expect("identity runtime installed")
            .after_update(&rig.mob(), &changed(name, vec![previous], vec![current]))
            .await
    }
    /// Every record of the mob, the host's and the agents', as the status
    /// read shows them.
    async fn records(rig: &Rig) -> Value {
        rig.rpc("meta/instruction_status", json!({})).await["result"]["desired"].clone()
    }
    let names = ["agent-a", "agent-b", "agent-c"];
    let first = |name: &str| format!("First text of {name}.");
    let sized = |name: &str, bytes: usize| format!("Text of {name}: {}", "x".repeat(bytes));
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(temp.path(), &fresh_mob_id(), vec![configured_spec(&[])]).await;
    let created = rig
        .mob()
        .create_store_owned_identities(
            meerkat_mob::StoreOwnedIdentityCreate::new(
                operation("create-three"),
                host(),
                names
                    .iter()
                    .map(|name| meerkat_mob::CreatedIdentityRequest::new(spec(name, first(name))))
                    .collect(),
            ),
            allow(),
        )
        .await
        .map(|created| created.change);
    assert!(
        matches!(
            created,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "Core creates the agents: {created:?}"
    );
    for name in names {
        rig.turn(name, &format!("FIRST-TURN-OF-{name}.")).await;
    }

    // The host's shared records: three of 200,000 bytes, for every member.
    for key in ["shared-1", "shared-2", "shared-3"] {
        let set = rig
            .rpc(
                "meta/set_instruction",
                json!({
                    "namespace": "app.example",
                    "key": key,
                    "revision": 1,
                    "body": "s".repeat(SHARED),
                    "target": {"kind": "mob"},
                }),
            )
            .await;
        assert!(set["error"].is_null(), "the host writes {key}: {set:#?}");
    }

    // The first agent's long record fits beside the shared ones.
    let long_a = sized("agent-a", LONG);
    assert_eq!(
        update(
            &rig,
            "agent-a",
            "update-a",
            first("agent-a"),
            long_a.clone()
        )
        .await,
        InstructionOutcome::AppliesAtNextRun,
        "the first agent's record fits: shared {} + its own {}",
        3 * SHARED,
        body_of(&[&long_a]).len()
    );
    let before = records(&rig).await;
    assert_eq!(
        before.as_array().map_or(0, Vec::len),
        4,
        "three shared records and the first agent's: {before:#?}"
    );

    // The second agent's long record does not: its set would also hold
    // the first agent's record.
    let long_b = sized("agent-b", LONG);
    let total = 3 * SHARED + body_of(&[&long_b]).len() + body_of(&[&long_a]).len();
    assert!(
        3 * SHARED + body_of(&[&long_b]).len() <= LIMIT && total > LIMIT,
        "the second record fits alone and not beside the first: {total}"
    );
    assert_eq!(
        update(
            &rig,
            "agent-b",
            "update-b",
            first("agent-b"),
            long_b.clone()
        )
        .await,
        InstructionOutcome::AppliesAtNextSession {
            reason: InstructionNextSessionReason::ActiveSetBudgetExceeded
        },
        "the second agent's record is refused for the bytes: {total} bytes"
    );
    assert_eq!(
        rig.record("agent-b").await,
        None,
        "nothing is written for the second agent"
    );
    assert_eq!(
        records(&rig).await,
        before,
        "every earlier record stays as it was"
    );

    // A shorter record fits for the second agent, beside the first's.
    let shorter_b = sized("agent-b", SHORTER);
    let total = 3 * SHARED + body_of(&[&shorter_b]).len() + body_of(&[&long_a]).len();
    assert!(total <= LIMIT, "{total}");
    assert_eq!(
        update(
            &rig,
            "agent-b",
            "update-b-shorter",
            long_b,
            shorter_b.clone()
        )
        .await,
        InstructionOutcome::AppliesAtNextRun,
        "the second agent's shorter record fits: {total} bytes"
    );

    // And for a third agent: its set holds the longest record of ONE other
    // agent, not both others' (all three and the shared ones are past the
    // limit together).
    let shorter_c = sized("agent-c", SHORTER);
    let one_other = 3 * SHARED + body_of(&[&shorter_c]).len() + body_of(&[&long_a]).len();
    let every_other = one_other + body_of(&[&shorter_b]).len();
    assert!(
        one_other <= LIMIT && every_other > LIMIT,
        "{one_other} {every_other}"
    );
    assert_eq!(
        update(&rig, "agent-c", "update-c", first("agent-c"), shorter_c).await,
        InstructionOutcome::AppliesAtNextRun,
        "the third agent's record fits: {one_other} bytes with one other agent's record, \
         {every_other} with both"
    );
    let after = records(&rig).await;
    assert_eq!(
        after.as_array().map_or(0, Vec::len),
        6,
        "three shared records and one record per agent: {after:#?}"
    );
    rig.shutdown().await;
}

/// The identity policy a row's launch is given: host code may change agents
/// on the profile `worker`.
fn identity_policy() -> Arc<IdentityCreationPolicy> {
    Arc::new(
        IdentityCreationPolicy::parse(&json!({
            "enabled": true,
            "peers": {"default": "allow"},
            "approval": {"rules": [{
                "change": ["create", "descriptive", "capability", "peers", "profile",
                           "archive", "remove", "adopt"],
                "requester": {"kind": "host"},
                "target": {"profile": ["worker"]},
                "outcome": {"kind": "allow"},
            }]},
        }))
        .expect("the policy parses")
        .expect("the policy is enabled"),
    )
}

/// Boot a launch whose host gives an identity policy and no instruction
/// step of its own, and create the store-owned agent with `instructions`
/// through `meta/identity/create`.
async fn boot_with_identity_methods(state: &Path, instructions: &[&str]) -> Rig {
    let rig = boot(state, &fresh_mob_id(), vec![configured_spec(&[])]).await;
    assert!(
        rig.runtime
            .attach_identity_policy(identity_policy(), IdentityFamilyOptions::new()),
        "the runtime serves identities and takes the policy"
    );
    let created = rig
        .rpc(
            "meta/identity/create",
            json!({"request_id": "create-1", "agents": [
                {"name": CREATED, "profile": "worker", "instructions": instructions},
            ]}),
        )
        .await;
    assert_eq!(created["result"]["outcome"], json!("done"), "{created:#}");
    rig
}

/// An update of an agent through the launch's identity methods needs no
/// step from its host: the launch's own step records the changed
/// instructions, the update's answer says when they apply, and the agent's
/// next run carries the entry once. A store-owned agent changed through the
/// methods is served as one changed through Core's handle is.
#[tokio::test(flavor = "multi_thread")]
async fn an_update_through_the_identity_methods_says_when_it_applies_and_reaches_the_agent() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot_with_identity_methods(temp.path(), &["Keep ALPHA records."]).await;
    rig.turn(CREATED, "FIRST-TURN").await;
    let before = rig.transcript(CREATED).await;

    let read = rig.rpc("meta/identity/get", json!({"name": CREATED})).await;
    let digest = read["result"]["spec_digest"].clone();
    assert!(digest.is_string(), "the agent reads: {read:#}");
    let updated = rig
        .rpc(
            "meta/identity/update",
            json!({"request_id": "update-1", "name": CREATED, "expected_spec_digest": digest,
                   "set": {"instructions": ["Keep BETA records."]}}),
        )
        .await;
    assert_eq!(updated["result"]["outcome"], json!("done"), "{updated:#}");
    assert_eq!(
        updated["result"]["agents"][0]["instructions"],
        json!({"kind": "applies_at_next_run"}),
        "the update says when the changed instructions apply: {updated:#}"
    );
    let record = rig.record(CREATED).await.expect("the mob holds the record");
    assert_eq!(
        (record["revision"].clone(), record["effect"].clone()),
        (json!(1), json!("active")),
        "one record, written once: {record:#?}"
    );

    rig.recorded(CREATED).await;
    rig.turn(CREATED, "SECOND-TURN").await;
    let request = entries(&rig.request_messages("SECOND-TURN"));
    assert_eq!(
        request.len(),
        1,
        "one entry reaches the model: {request:#?}"
    );
    assert!(
        carries(&request[0], &["Keep BETA records."]),
        "the entry carries the whole current text: {}",
        request[0]
    );
    let after = rig.transcript(CREATED).await;
    assert_eq!(
        after[..before.len()],
        before[..],
        "every earlier row is byte-identical"
    );
    rig.shutdown().await;
}

/// Exercise the Console's combined, digest-bound change against the real
/// identity family while a model request is in flight.
#[tokio::test(flavor = "multi_thread")]
async fn a_team_configuration_change_keeps_the_session_and_the_run_in_flight() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot_with_identity_methods(temp.path(), &["Keep ALPHA records."]).await;
    rig.turn(CREATED, "FIRST-TURN").await;
    let before = rig.transcript(CREATED).await;
    let session = rig
        .mob()
        .resolve_bridge_session_id(&Rig::member(CREATED))
        .await
        .unwrap();
    let held = rig
        .rpc(
            "meta/send",
            json!({"identity": CREATED, "content": format!("{HOLD} the held run")}),
        )
        .await;
    assert!(held["error"].is_null(), "{held:#}");
    assert!(rig.asked(HOLD).await);

    let read = rig.rpc("meta/identity/get", json!({"name": CREATED})).await;
    let digest = &read["result"]["spec_digest"];
    assert!(digest.is_string(), "{read:#}");
    let set = json!({
        "presentation_group": "Night shift",
        "context": {"batch": 7},
        "instructions": ["Keep BETA records."],
    });
    let plan = rig
        .rpc(
            "meta/identity/plan",
            json!({
                "change": "update", "request_id": "preview-1", "name": CREATED,
                "expected_spec_digest": digest, "set": set,
            }),
        )
        .await;
    assert_eq!(plan["result"]["outcome"], "allow", "{plan:#}");
    let previewed = rig.rpc("meta/identity/get", json!({"name": CREATED})).await;
    assert_eq!(&previewed["result"]["spec_digest"], digest, "{previewed:#}");
    assert!(
        rig.record(CREATED).await.is_none(),
        "a preview wrote instructions"
    );

    let applied = rig
        .rpc(
            "meta/identity/update",
            json!({
                "request_id": "apply-1", "name": CREATED,
                "expected_spec_digest": digest, "set": set,
            }),
        )
        .await;
    assert_eq!(applied["result"]["outcome"], "done", "{applied:#}");
    assert_eq!(
        applied["result"]["agents"][0]["instructions"]["kind"], "applies_at_next_run",
        "{applied:#}"
    );
    let saved = rig.rpc("meta/identity/get", json!({"name": CREATED})).await;
    for field in ["presentation_group", "context", "instructions"] {
        assert_eq!(saved["result"][field], set[field], "{field} in {saved:#}");
    }
    let current = &saved["result"]["spec_digest"];
    assert_ne!(current, digest);
    assert_eq!(&applied["result"]["agents"][0]["spec_digest"], current);

    let pending = rig.instruction_slot(CREATED).await;
    assert!(matches!(
        pending.state,
        WireInstructionSlotState::Pending { .. }
    ));
    assert!(pending.effective.is_none());
    assert!(!rig.dormant(CREATED));

    let stale = rig
        .rpc(
            "meta/identity/update",
            json!({
                "request_id": "apply-stale", "name": CREATED,
                "expected_spec_digest": digest, "set": {"context": {"batch": 8}},
            }),
        )
        .await;
    assert_eq!(stale["error"]["data"]["kind"], "stale_spec", "{stale:#}");
    assert_eq!(&stale["error"]["data"]["current_digest"], current);
    rig.release.send_replace(true);
    rig.settled(CREATED, HOLD).await;
    assert!(entries(&rig.request_messages(HOLD)).is_empty());
    rig.recorded(CREATED).await;
    rig.turn(CREATED, "NEXT-TURN").await;
    let appended = entries(&rig.request_messages("NEXT-TURN"));
    assert_eq!(appended.len(), 1);
    assert!(carries(&appended[0], &["Keep BETA records."]));
    assert_eq!(
        rig.mob()
            .resolve_bridge_session_id(&Rig::member(CREATED))
            .await
            .unwrap(),
        session
    );
    assert_eq!(rig.transcript(CREATED).await[..before.len()], before);
    let verified = rig.rpc("meta/identity/get", json!({"name": CREATED})).await;
    assert_eq!(&verified["result"]["spec_digest"], current);
    let active = rig.instruction_slot(CREATED).await;
    assert_eq!(active.state, WireInstructionSlotState::Effective);
    assert_eq!(active.effective.unwrap().revision, pending.desired.revision);
    rig.shutdown().await;
}

/// An idle release can precede delivery of a charter edit. The edit and
/// its status reads must leave the session dormant until actual work arrives.
#[tokio::test(flavor = "multi_thread")]
async fn a_released_members_charter_stays_pending_until_its_next_run() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot_with_identity_methods(temp.path(), &["Keep ALPHA records."]).await;
    rig.turn(CREATED, "FIRST-TURN").await;
    let before = rig.transcript(CREATED).await;
    let calls = rig.requests.lock().unwrap().len();
    let mob = rig.mob();
    let member = Rig::member(CREATED);
    let session = mob.resolve_bridge_session_id(&member).await.unwrap();
    tokio::time::timeout(TURN_BOUND, async {
        loop {
            match mob.release_member(&member).await {
                Ok(()) if rig.dormant(CREATED) => break,
                Ok(()) | Err(meerkat_mob::MobError::LifecycleOperationPending { .. }) => {}
                Err(error) => panic!("release the idle member: {error}"),
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the member goes dormant");

    let read = rig.rpc("meta/identity/get", json!({"name": CREATED})).await;
    let updated = rig
        .rpc(
            "meta/identity/update",
            json!({
                "request_id": "update-resting", "name": CREATED,
                "expected_spec_digest": read["result"]["spec_digest"],
                "set": {"instructions": ["Keep BETA records."]},
            }),
        )
        .await;
    assert_eq!(updated["result"]["outcome"], "done", "{updated:#}");
    rig.recorded(CREATED).await;
    let pending = rig.instruction_slot(CREATED).await;
    assert_eq!(
        pending.state,
        WireInstructionSlotState::Pending {
            reason: WireInstructionPendingReason::AwaitingRunStart
        }
    );
    assert_eq!(pending.recorded, Some(pending.desired));
    assert!(pending.effective.is_none());
    assert_eq!(rig.transcript(CREATED).await, before);
    assert!(rig.dormant(CREATED));
    assert_eq!(rig.requests.lock().unwrap().len(), calls);

    rig.turn(CREATED, "AFTER-RELEASE").await;
    let active = rig.instruction_slot(CREATED).await;
    assert_eq!(active.state, WireInstructionSlotState::Effective);
    assert_eq!(active.effective.unwrap().revision, pending.desired.revision);
    assert_eq!(mob.resolve_bridge_session_id(&member).await, Some(session));
    assert_eq!(rig.transcript(CREATED).await[..before.len()], before);
    let appended = entries(&rig.request_messages("AFTER-RELEASE"));
    assert_eq!(appended.len(), 1);
    assert!(carries(&appended[0], &["Keep BETA records."]));
    rig.shutdown().await;
}

/// A removal of an agent through the launch's identity methods revokes the
/// agent's instruction record, with no step from the host.
#[tokio::test(flavor = "multi_thread")]
async fn a_removal_through_the_identity_methods_revokes_the_record() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot_with_identity_methods(temp.path(), &["Keep ALPHA records."]).await;
    rig.turn(CREATED, "FIRST-TURN").await;
    let read = rig.rpc("meta/identity/get", json!({"name": CREATED})).await;
    let digest = read["result"]["spec_digest"].clone();
    let updated = rig
        .rpc(
            "meta/identity/update",
            json!({"request_id": "update-1", "name": CREATED, "expected_spec_digest": digest,
                   "set": {"instructions": ["Keep BETA records."]}}),
        )
        .await;
    assert_eq!(updated["result"]["outcome"], json!("done"), "{updated:#}");
    let record = rig.record(CREATED).await.expect("the mob holds the record");
    assert_eq!(record["effect"], json!("active"), "{record:#?}");

    let digest = updated["result"]["agents"][0]["spec_digest"].clone();
    let removed = rig
        .rpc(
            "meta/identity/remove",
            json!({"request_id": "remove-1", "name": CREATED, "expected_spec_digest": digest}),
        )
        .await;
    assert_eq!(removed["result"]["outcome"], json!("done"), "{removed:#}");
    let record = rig.record(CREATED).await.expect("the revoked record");
    assert_eq!(
        (record["revision"].clone(), record["effect"].clone()),
        (json!(2), json!("absent")),
        "the removal revoked the record: {record:#?}"
    );
    rig.shutdown().await;
}

/// The identity policy of the row below: [`identity_policy`], and the host
/// prepares every agent of the profile `worker` before its first use.
fn prepared_identity_policy() -> Arc<IdentityCreationPolicy> {
    Arc::new(
        IdentityCreationPolicy::parse(&json!({
            "enabled": true,
            "peers": {"default": "allow"},
            "preparation": {"worker": {"mode": "required"}},
            "approval": {"rules": [{
                "change": ["create", "descriptive", "capability", "peers", "profile",
                           "archive", "remove", "adopt"],
                "requester": {"kind": "host"},
                "target": {"profile": ["worker"]},
                "outcome": {"kind": "allow"},
            }]},
        }))
        .expect("the policy parses")
        .expect("the policy is enabled"),
    )
}

/// An agent that awaits its host's preparation has no member and no
/// conversation, so no record is owed to it: its first build takes the
/// current text. After a start, a delivery to it is refused, and the
/// comparison that door owes an agent this process has not compared writes
/// nothing; an update of its instructions while it waits answers
/// `applies_at_next_run` and writes nothing; its host's settle writes
/// nothing and runs nothing. Its first run is built from the updated text
/// and carries no entry.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_awaits_its_preparation_gets_no_record_and_its_first_run_takes_the_current_text()
 {
    let temp = tempfile::tempdir().unwrap();
    let mob = fresh_mob_id();
    let rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    assert!(
        rig.runtime
            .attach_identity_policy(prepared_identity_policy(), IdentityFamilyOptions::new()),
        "the runtime serves identities and takes the policy"
    );
    let created = rig
        .rpc(
            "meta/identity/create",
            json!({"request_id": "create-1", "agents": [
                {"name": CREATED, "profile": "worker", "instructions": ["Keep ALPHA records."]},
            ]}),
        )
        .await;
    assert_eq!(
        created["result"]["outcome"],
        json!("pending_preparation"),
        "the agent is committed and awaits its host's preparation: {created:#}"
    );
    rig.shutdown_for_reopen().await;

    // The next process has not compared the agent. A delivery is a use of
    // it, and is refused while it waits.
    let mut rig = boot(temp.path(), &mob, vec![configured_spec(&[])]).await;
    assert!(
        rig.runtime
            .attach_identity_policy(prepared_identity_policy(), IdentityFamilyOptions::new()),
        "the runtime serves identities and takes the policy"
    );
    let sent = rig
        .rpc(
            "meta/send",
            json!({"identity": CREATED, "content": "BEFORE-THE-SETTLE"}),
        )
        .await;
    assert!(
        sent["error"].to_string().contains("preparation"),
        "a delivery to an agent that awaits its preparation is refused, naming it: {sent:#}"
    );
    assert_eq!(
        record_revision(&rig, CREATED).await,
        None,
        "the refused delivery recorded nothing"
    );

    // Its instructions are changed while it waits.
    let read = rig.rpc("meta/identity/get", json!({"name": CREATED})).await;
    let digest = read["result"]["spec_digest"].clone();
    assert!(digest.is_string(), "the agent reads: {read:#}");
    let updated = rig
        .rpc(
            "meta/identity/update",
            json!({"request_id": "update-1", "name": CREATED, "expected_spec_digest": digest,
                   "set": {"instructions": ["Keep BETA records."]}}),
        )
        .await;
    assert_eq!(updated["result"]["outcome"], json!("done"), "{updated:#}");
    assert_eq!(
        updated["result"]["agents"][0]["instructions"],
        json!({"kind": "applies_at_next_run"}),
        "the change reaches the agent with its first run: {updated:#}"
    );
    assert_eq!(
        record_revision(&rig, CREATED).await,
        None,
        "an agent with no conversation needs no record"
    );

    // Its host settles it: it is seated, and nothing is recorded or run.
    let settled = rig
        .rpc(
            "meta/identity/settle_preparation",
            json!({"request_id": "settle-1", "name": CREATED}),
        )
        .await;
    assert_eq!(
        settled["result"]["agents"][0]["seat"],
        json!("seated"),
        "the host's settle seats the agent: {settled:#}"
    );
    assert_eq!(
        record_revision(&rig, CREATED).await,
        None,
        "the settle recorded nothing"
    );
    assert!(
        rig.requests.lock().unwrap().is_empty(),
        "nothing ran before the agent's first delivery"
    );

    // Its first run is built from the current text and carries no entry.
    rig.turn(CREATED, "FIRST-TURN").await;
    let request = rig.request_messages("FIRST-TURN");
    assert!(
        entries(&request).is_empty(),
        "the first run carries no entry: {request:#?}"
    );
    let whole = Value::Array(request).to_string();
    assert!(
        whole.contains("Keep BETA records.") && !whole.contains("Keep ALPHA records."),
        "the first prompt is built from the current text alone: {whole}"
    );
    assert_eq!(
        record_revision(&rig, CREATED).await,
        None,
        "and nothing was recorded for it"
    );
    rig.shutdown().await;
}

/// One function owns the comparison and the records: nothing else in Meta's
/// source names the reserved namespace, calls the comparison, or writes or
/// revokes an operator instruction, besides the host's own verbs (which
/// refuse the reserved namespaces).
#[test]
fn one_function_owns_the_instruction_records() {
    fn rust_sources(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("a source directory") {
            let path = entry.expect("a directory entry").path();
            if path.is_dir() {
                rust_sources(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                found.push(path);
            }
        }
    }
    let root =
        Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets the crate directory"))
            .join("src");
    let mut sources = Vec::new();
    rust_sources(&root, &mut sources);
    assert!(sources.len() > 100, "the crate's sources are read");

    const OWNER: &str = "identity_first/runtime/instruction_append.rs";
    // Each needle, and the files besides the owner that may hold it in code
    // (comment lines do not count), with how often.
    let rules: &[(&str, &[(&str, usize)])] = &[
        ("\"meerkat.identity.\"", &[]),
        ("\"meerkat.identity.instructions", &[]),
        (
            "INSTRUCTIONS_NAMESPACE",
            &[("identity_first/runtime.rs", 1)],
        ),
        (".append_changed_instructions(", &[]),
        (
            ".append_changed_instructions_on_registration(",
            &[
                ("identity_first/runtime.rs", 2),
                ("identity_first/runtime/created.rs", 1),
            ],
        ),
        // An agent this process has not compared yet is compared before
        // its first delivery is submitted and after its first change:
        // the two sends, the governed send and the dispatch, and the
        // registration that follows a change of a row. A start, a build
        // and a read do not call it.
        (
            ".append_owed_instructions_before_delivery(",
            &[
                ("identity_first/runtime.rs", 4),
                ("identity_first/runtime/created.rs", 1),
            ],
        ),
        // The callers of the delivery funnel. A new one is a delivery,
        // which calls `append_owed_instructions_before_delivery` right
        // after it, or a read (as the status of a keyed send is), which
        // does not: either way its count is raised here knowingly.
        (
            "self.ensure_current_registration(",
            &[("identity_first/runtime.rs", 3)],
        ),
        (
            "self.refuse_unless_addressable(",
            &[("identity_first/runtime.rs", 3)],
        ),
        // The comparison is the one reader of the sections a
        // conversation was built with; the two others are the session
        // service decorators that forward the read.
        (
            ".recorded_build_instructions(",
            &[("mob_handle_runtime.rs", 2)],
        ),
        (
            ".keep_instruction_record_for_fresh_life(",
            &[("identity_first/runtime.rs", 1)],
        ),
        // A launch's executor takes the identity runtime's own step in one
        // place, when its host gives none.
        (".instruction_step()", &[("identity_creation/gate.rs", 1)]),
        (
            ".set_operator_instruction(",
            &[("rpc/operator_methods.rs", 1)],
        ),
        (
            ".revoke_operator_instruction(",
            &[("rpc/operator_methods.rs", 1)],
        ),
    ];
    let mut violations = Vec::new();
    for (needle, allowed) in rules {
        for path in &sources {
            let relative = path
                .strip_prefix(&root)
                .expect("under the source root")
                .to_string_lossy()
                .replace('\\', "/");
            if relative == OWNER {
                continue;
            }
            let source = std::fs::read_to_string(path).expect("a source file");
            let count = source
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .filter(|line| line.contains(needle))
                .count();
            let expected = allowed
                .iter()
                .find(|(file, _)| *file == relative)
                .map_or(0, |(_, count)| *count);
            if count != expected {
                violations.push(format!(
                    "{relative}: `{needle}` occurs {count} times in code, expected {expected}"
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "only {OWNER} keeps agents' instruction records and reads a conversation's \
         recorded sections, and each delivery and each change of an agent compares an \
         agent this process has not compared yet: {violations:#?}"
    );
}

// ---------------------------------------------------------------------------
// What a start loads of its agents' sessions from a host store
// ---------------------------------------------------------------------------

/// The session bodies a gateway start loads from the realm's store, and the
/// per-scope reads it makes of its agents' sessions, on a realm kept in a
/// host store.
///
/// Three counts are kept apart:
///
/// - The REAL STORE READ COUNT is what this module's rows assert: the
///   per-scope calls a start makes on the host's storage interface
///   (`meerkat_core::host_store::HostStore`) that name a session's scope
///   (`load_head` and `read_rows`), recorded by a wrapper of that interface
///   over Core's reference in-memory host store, from the realm's open to
///   the end of the build. On such a realm the first read of a session's
///   runtime in a process loads the scope's body from the host (`read_rows`
///   on the session's scope), and the build sections a start compares are
///   read from that body.
/// - The PROXY POLL COUNT is the unit row
///   `a_text_with_no_section_makes_no_build_state_read_and_one_with_a_section_makes_one`
///   beside the comparison: it counts polls of a stand-in future handed to
///   the decision, and reaches no store.
/// - A host's own AGGREGATE on its own realm (its agents, its store, its
///   time to ready) is not reproduced here.
///
/// What the count leaves out, and its resolution:
///
/// - The listing of heads is not counted. A realm lists the heads of every
///   scope when it opens (`list_heads`, by kind, in pages), the session
///   scopes among them, whatever the agents' instructions are: that is how
///   it learns which scopes exist. The listing names no scope, and its
///   calls follow the pages of the listing, not what a start compares. So
///   the rows say that a start loads no session body and makes no per-scope
///   read of such a session, not that it reads nothing of it.
/// - A load of a scope's body is counted as a `read_rows` call from the
///   lowest row index a start read of that scope: a load reads the rows
///   from the first row of the scope's window on. A second load within one
///   start that began at a later row would not be counted as a load. The
///   calls themselves still are, and for an agent with no section the rows
///   require that there is no call at all.
/// - Chunks a session's body may spill to are not attributed to an agent:
///   only calls that name the session's own scope are.
///
/// A realm kept under a state directory (the rig of the rows above, whose
/// runtime store is a local database) is not covered: a start makes the
/// same comparison there, over another store, and no row counts that
/// store's reads.
mod host_store_start_reads {
    use meerkat_core::host_store::{
        AcquireMode, CommitBatch, CommitId, FenceGrant, FenceTiming, FenceToken, HeadPage,
        HostStore, HostStoreError, Row, RowIndex, ScopeKind, ScopeName, ScopeRef, VersionedHead,
    };
    use meerkat_core::types::SessionId;
    use meerkat_meta::{HostStoreMetaStorageProvider, HostStoreMetaStores};
    use meerkat_runtime::LogicalRuntimeId;
    use meerkat_runtime::store::spi::{RUNTIME_FAMILY, SpiRealmConfig};
    use meerkat_store_conformance::InMemoryHostStore;

    use super::*;

    /// The agents with a section in the smaller and in the larger roster.
    const WITH_A_SECTION: usize = 2;
    /// The agents with no section in the smaller roster.
    const FEW_WITH_NO_SECTION: usize = 6;
    /// The agents with no section in the larger roster.
    const MANY_WITH_NO_SECTION: usize = 12;
    /// The agent, with no section, whose run a start resumes in the row
    /// that has one.
    const RUNNING: &str = "running-00";
    /// Heads asked of the reference store per listing the row makes itself.
    const HEADS_PER_LIST: usize = 512;

    /// One read of one scope that a process made of the host store.
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum HostRead {
        /// `load_head` of the scope.
        Head { kind: ScopeKind, scope: String },
        /// `read_rows` of the scope, from row `from`.
        Rows {
            kind: ScopeKind,
            scope: String,
            from: u64,
        },
    }

    impl HostRead {
        fn names(&self) -> (ScopeKind, &str) {
            match self {
                Self::Head { kind, scope } | Self::Rows { kind, scope, .. } => (*kind, scope),
            }
        }
    }

    #[derive(Default)]
    enum WriterFault {
        #[default]
        Healthy,
        LoseReply {
            name: String,
            apply: bool,
        },
        Hidden(ScopeRef, CommitId),
        Visible(CommitId),
    }

    impl WriterFault {
        fn intercept(&mut self, batch: &CommitBatch) -> Result<Option<bool>, HostStoreError> {
            match self {
                Self::LoseReply { name, apply } => {
                    if let Some(update) = batch.updates().iter().find(|update| {
                        update.scope.kind == ScopeKind::Session
                            && update.scope.name.as_str() == name.as_str()
                    }) {
                        let applied = *apply;
                        *self = Self::Hidden(update.scope.clone(), batch.commit_id().clone());
                        return Ok(Some(applied));
                    }
                }
                Self::Hidden(_, id) if batch.commit_id() == &*id => {
                    return Err(HostStoreError::Unavailable("retry reply lost".into()));
                }
                Self::Visible(id) => {
                    assert_ne!(
                        batch.commit_id(),
                        &*id,
                        "recovery replayed a committed batch"
                    );
                }
                _ => {}
            }
            Ok(None)
        }
    }

    /// One process's handle on the realm's host store: the reference store,
    /// which both starts of a row share, and every read of one scope this
    /// process made of it.
    struct CountingHost {
        store: Arc<InMemoryHostStore>,
        reads: Mutex<Vec<HostRead>>,
        fault: Mutex<WriterFault>,
        stop_fence: std::sync::atomic::AtomicBool,
    }

    impl CountingHost {
        fn over(store: &Arc<InMemoryHostStore>) -> Arc<Self> {
            Arc::new(Self {
                store: Arc::clone(store),
                reads: Mutex::new(Vec::new()),
                fault: Mutex::default(),
                stop_fence: std::sync::atomic::AtomicBool::new(false),
            })
        }

        fn record(&self, read: HostRead) {
            self.reads.lock().unwrap().push(read);
        }

        /// Every read of one scope this process made so far.
        fn reads(&self) -> Vec<HostRead> {
            self.reads.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl HostStore for CountingHost {
        async fn acquire_fence(&self, mode: AcquireMode) -> Result<FenceGrant, HostStoreError> {
            if self.stop_fence.load(Ordering::SeqCst) {
                return Err(HostStoreError::Unavailable("acquire paused".into()));
            }
            self.store.acquire_fence(mode).await
        }

        async fn renew_fence(&self, token: FenceToken) -> Result<(), HostStoreError> {
            if self.stop_fence.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            self.store.renew_fence(token).await
        }

        fn fence_timing(&self) -> FenceTiming {
            self.store.fence_timing()
        }

        async fn load_head(
            &self,
            scope: &ScopeRef,
        ) -> Result<Option<VersionedHead>, HostStoreError> {
            self.record(HostRead::Head {
                kind: scope.kind,
                scope: scope.name.as_str().to_string(),
            });
            if matches!(&*self.fault.lock().unwrap(), WriterFault::Hidden(hidden, _) if hidden == scope)
            {
                return Err(HostStoreError::Unavailable("head reply lost".into()));
            }
            self.store.load_head(scope).await
        }

        /// Forwarded and not recorded: a listing names no scope (see the
        /// module).
        async fn list_heads(
            &self,
            kind: ScopeKind,
            after: Option<&ScopeName>,
            limit: usize,
        ) -> Result<HeadPage, HostStoreError> {
            self.store.list_heads(kind, after, limit).await
        }

        async fn read_rows(
            &self,
            scope: &ScopeRef,
            from: RowIndex,
            limit: usize,
        ) -> Result<Vec<Row>, HostStoreError> {
            self.record(HostRead::Rows {
                kind: scope.kind,
                scope: scope.name.as_str().to_string(),
                from: from.get(),
            });
            self.store.read_rows(scope, from, limit).await
        }

        async fn commit(&self, batch: &CommitBatch) -> Result<(), HostStoreError> {
            let loss = self.fault.lock().unwrap().intercept(batch)?;
            if let Some(apply) = loss {
                if apply {
                    self.store.commit(batch).await?;
                }
                return Err(HostStoreError::Indeterminate("commit reply lost".into()));
            }
            self.store.commit(batch).await
        }
    }

    /// The host's own stores beside the host store, in memory and declared
    /// so, as the host supplies them to every open of the realm.
    fn host_stores() -> HostStoreMetaStores {
        HostStoreMetaStores {
            schedule_store: Arc::new(meerkat_schedule::MemoryScheduleStore::new()),
            workgraph_store: Arc::new(meerkat::MemoryWorkGraphStore::new()),
            job_store: None,
            blob_store: Arc::new(meerkat_meta::blob_store::ObjectStoreBlobStore::memory()),
            console_log_store: None,
            agent_memory_provider: None,
            event_log_store: None,
            durability: ["schedule", "workgraph", "blobs"]
                .into_iter()
                .map(|domain| {
                    meerkat_core::DurabilityDeclaration::durable(
                        domain,
                        meerkat_core::DurabilityResolution::DeclaredEphemeral,
                    )
                })
                .collect(),
        }
    }

    /// Open the realm over `host` as one process does, and boot the
    /// gateway's runtime composition over it for the mob `mob_id`, with
    /// `roster` as the host's configuration and `cache` as the per-host
    /// cache directory. The provider is the process's one handle on the
    /// realm: a restart drops it.
    async fn boot_on_host_store(
        host: Arc<CountingHost>,
        cache: &Path,
        mob_id: &str,
        roster: Vec<DurableAgentSpec>,
    ) -> (Rig, Arc<HostStoreMetaStorageProvider>) {
        boot_with_config(host, cache, mob_id, roster, SpiRealmConfig::default()).await
    }

    async fn boot_with_config(
        host: Arc<CountingHost>,
        cache: &Path,
        mob_id: &str,
        roster: Vec<DurableAgentSpec>,
        config: SpiRealmConfig,
    ) -> (Rig, Arc<HostStoreMetaStorageProvider>) {
        let provider = Arc::new(
            HostStoreMetaStorageProvider::open(
                "counting-host",
                host as Arc<dyn HostStore>,
                config,
                host_stores(),
            )
            .await
            .expect("the realm opens over the host store"),
        );
        let (asked_tx, asked) = mpsc::unbounded_channel();
        let (release, released) = watch::channel(false);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let roster = Arc::new(MutableRosterProvider::new(roster));
        let builder = UnifiedRuntimeBuilder::default()
            .definition(definition(mob_id))
            .storage_provider(provider.clone())
            .scratch_dir(cache)
            .roster_provider(roster.clone())
            .identity_runtime_instance_id("meta-instruction-append")
            .default_llm_client(Arc::new(RecordingClient {
                asked: asked_tx,
                requests: Arc::clone(&requests),
                released,
            }));
        let runtime = Box::pin(builder.build())
            .await
            .expect("build the gateway-shaped UnifiedRuntime over the host store realm");
        let rig = Rig {
            runtime,
            state: cache.to_path_buf(),
            roster,
            asked,
            requests,
            release,
        };
        (rig, provider)
    }

    /// The name of the host store scope that holds `session`'s runtime, read
    /// from the reference store itself: no process's reads record it.
    async fn session_scope(store: &InMemoryHostStore, session: &SessionId) -> String {
        let runtime = LogicalRuntimeId::for_session(session).to_string();
        let mut after: Option<ScopeName> = None;
        loop {
            let page = store
                .list_heads(ScopeKind::Session, after.as_ref(), HEADS_PER_LIST)
                .await
                .expect("the reference store lists its session scopes");
            for head in &page.heads {
                let decoded: Value =
                    serde_json::from_slice(&head.head.head).expect("a session scope head is JSON");
                if decoded["fam"] == RUNTIME_FAMILY.tag && decoded["key"] == runtime.as_str() {
                    return head.name.as_str().to_string();
                }
            }
            match page.next {
                Some(next) => after = Some(next),
                None => panic!("the host store holds a scope for the runtime {runtime}"),
            }
        }
    }

    #[derive(Clone, Copy)]
    enum Gateway {
        Stdio,
        Console,
    }

    impl Gateway {
        async fn reload(self, rig: &Rig) -> Value {
            let params = json!({"member_id": CONFIGURED});
            match self {
                Self::Stdio => rig.rpc("meta/reload_member", params).await,
                Self::Console => {
                    use axum::body::{Body, to_bytes};
                    use axum::http::{Request, StatusCode};
                    use tower::ServiceExt as _;

                    let decisions = meerkat_meta::RuntimeDecisionState::local_console(
                        meerkat_meta::ConsolePolicy {
                            require_app_auth: false,
                            read_only: false,
                            ..Default::default()
                        },
                        None,
                    );
                    let app = rig.runtime.build_console_json_router(decisions);
                    let request = Request::post("/console/rpc")
                        .header("Content-Type", "application/json")
                        .body(Body::from(
                            json!({
                                "jsonrpc": "2.0", "id": 1,
                                "method": "meta/reload_member", "params": params
                            })
                            .to_string(),
                        ))
                        .unwrap();
                    let response = tokio::time::timeout(TURN_BOUND, app.oneshot(request))
                        .await
                        .expect("console reload answered")
                        .unwrap();
                    let status = response.status();
                    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
                    assert_eq!(
                        status,
                        StatusCode::OK,
                        "{}",
                        String::from_utf8_lossy(&bytes)
                    );
                    serde_json::from_slice(&bytes).unwrap()
                }
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn stdio_reloads_a_live_member_after_a_lost_commit_reply() {
        reload_after_lost_reply(Gateway::Stdio, true).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn stdio_reloads_a_live_member_after_a_lost_commit_reply_without_application() {
        reload_after_lost_reply(Gateway::Stdio, false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn console_reloads_a_live_member_after_a_lost_commit_reply() {
        reload_after_lost_reply(Gateway::Console, true).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn console_reloads_a_live_member_after_a_lost_commit_reply_without_application() {
        reload_after_lost_reply(Gateway::Console, false).await;
    }

    // A higher fence lets a read recover the session. If another call
    // holds the store gate or is recovering that scope, a committed read
    // returns the scope's refusal immediately. Wait for the same durable
    // observation the reload makes before discarding the registration.
    async fn wait_for_readable_authority(rig: &Rig, session: &SessionId) {
        use meerkat_core::service::SessionError;
        use meerkat_runtime::RuntimeStoreError;

        let service = rig.runtime.mob_runtime().session_service().unwrap();
        tokio::time::timeout(TURN_BOUND, async {
            loop {
                match service.observe_session_resume_authority(session).await {
                    Ok(_) => break,
                    Err(SessionError::Store(source))
                        if source
                            .downcast_ref::<RuntimeStoreError>()
                            .is_some_and(RuntimeStoreError::is_poisoned_scope_refusal) =>
                    {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                    Err(error) => panic!("cannot read resume authority for {session}: {error}"),
                }
            }
        })
        .await
        .expect("the session scope recovers under the higher fence");
    }

    // The host may have applied the member's admission before the reply
    // was lost. Keep the gateway and member alive in either case. A new
    // process would hide a stale binding.
    async fn reload_after_lost_reply(gateway: Gateway, apply: bool) {
        let store = Arc::new(InMemoryHostStore::with_fence_timing(
            FenceTiming::try_new(Duration::from_secs(1), Duration::from_secs(30)).unwrap(),
        ));
        let host = CountingHost::over(&store);
        let cache = tempfile::tempdir().unwrap();
        let (mut rig, provider) = boot_with_config(
            Arc::clone(&host),
            cache.path(),
            &fresh_mob_id(),
            vec![agent(CONFIGURED, &[]), agent("peer", &[])],
            SpiRealmConfig {
                renew_timeout: Duration::from_secs(1),
                commit_retry_budget: Duration::from_millis(500),
                ..SpiRealmConfig::default()
            },
        )
        .await;
        rig.turn(CONFIGURED, "BEFORE-INTERRUPTION").await;
        let member = Rig::member(CONFIGURED);
        let session = rig.mob().resolve_bridge_session_id(&member).await.unwrap();
        let initial = gateway.reload(&rig).await;
        assert_eq!(
            initial["result"]["disposition"], "not_degraded",
            "{initial:#?}"
        );
        assert!(initial["result"]["generation"].is_number(), "{initial:#?}");
        let realm = provider.realm();
        let held = realm.fence();
        let name = session_scope(&store, &session).await;
        *host.fault.lock().unwrap() = WriterFault::LoseReply { name, apply };
        let interrupted = rig
            .rpc(
                "meta/send",
                json!({"identity": CONFIGURED, "content": "LOST-REPLY"}),
            )
            .await;
        assert!(interrupted["error"].is_object(), "{interrupted:#?}");
        let (scope, id) = {
            let mut fault = host.fault.lock().unwrap();
            let WriterFault::Hidden(scope, id) = &*fault else {
                panic!("the host did not see the member's batch")
            };
            let pair = (scope.clone(), id.clone());
            *fault = WriterFault::Visible(id.clone());
            pair
        };
        assert_eq!(
            store.load_head(&scope).await.unwrap().unwrap().commit_id == id,
            apply
        );
        assert!(realm.lease_is_live());
        assert_eq!(realm.fence(), held);
        let refused = rig
            .rpc(
                "meta/send",
                json!({"identity": CONFIGURED, "content": "WHILE-REFUSED"}),
            )
            .await;
        assert_eq!(
            refused["error"]["data"]["kind"], "mob_member_reload_refused",
            "{refused:#?}"
        );
        let early = gateway.reload(&rig).await;
        assert_eq!(
            early["error"]["data"]["kind"], "mob_member_reload_refused",
            "{early:#?}"
        );
        rig.turn("peer", "UNAFFECTED-PEER").await;
        assert_eq!(realm.fence(), held);

        host.stop_fence.store(true, Ordering::SeqCst);
        tokio::time::timeout(TURN_BOUND, async {
            while realm.lease_is_live() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the unanswered renewal stops the writer");
        store.lapse_fence_leases();
        host.stop_fence.store(false, Ordering::SeqCst);
        tokio::time::timeout(TURN_BOUND, async {
            while !(realm.lease_is_live() && realm.fence() > held) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the same gateway acquires a higher fence");

        wait_for_readable_authority(&rig, &session).await;
        let reloaded = gateway.reload(&rig).await;
        assert_eq!(reloaded["result"]["reloaded"], true, "{reloaded:#?}");
        assert_eq!(reloaded["result"]["disposition"], "discarded");
        assert_eq!(reloaded["result"]["session_id"], json!(session));
        assert_eq!(
            reloaded["result"]["generation"],
            initial["result"]["generation"]
        );
        assert_eq!(gateway.reload(&rig).await["result"], initial["result"]);
        rig.turn(CONFIGURED, "AFTER-RECOVERY").await;
        assert_eq!(
            rig.mob().resolve_bridge_session_id(&member).await.unwrap(),
            session
        );
        let transcript = rig.transcript(CONFIGURED).await;
        for (marker, count) in [
            ("BEFORE-INTERRUPTION", 1),
            ("LOST-REPLY", usize::from(apply)),
            ("WHILE-REFUSED", 0),
            ("AFTER-RECOVERY", 1),
        ] {
            assert_eq!(
                transcript
                    .iter()
                    .filter(|row| row["role"] == "user" && row.to_string().contains(marker))
                    .count(),
                count,
                "{marker}"
            );
        }
        rig.shutdown_for_reopen().await;
    }

    /// The per-scope reads one start made of one session scope.
    #[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
    struct ScopeReads {
        /// `load_head` calls that named the scope.
        heads: usize,
        /// `read_rows` calls that named the scope.
        row_calls: usize,
        /// Loads of the scope's body: a load reads the scope's rows from
        /// their first row on, in as many `read_rows` calls as the rows
        /// take, so each load makes one call from that first row. Counted
        /// as the calls from the lowest row index read (see the module).
        loads: usize,
    }

    impl ScopeReads {
        fn of(reads: &[HostRead], scope: &str) -> Self {
            let froms: Vec<u64> = reads
                .iter()
                .filter_map(|read| match read {
                    HostRead::Rows {
                        scope: named, from, ..
                    } if named == scope => Some(*from),
                    _ => None,
                })
                .collect();
            let first = froms.iter().min().copied();
            Self {
                heads: reads
                    .iter()
                    .filter(|read| {
                        matches!(read, HostRead::Head { scope: named, .. } if named == scope)
                    })
                    .count(),
                row_calls: froms.len(),
                loads: froms.iter().filter(|from| Some(**from) == first).count(),
            }
        }

        /// No per-scope read at all: no head load, no row read.
        fn none(self) -> bool {
            self == Self::default()
        }
    }

    /// The real store read count of one second start: the per-scope reads
    /// the start made of each configured agent's session scope, and the
    /// body loads over every scope of the session kind.
    #[derive(Debug)]
    struct StartReads {
        /// By agent: the agents whose current text has no section.
        with_no_section: BTreeMap<String, ScopeReads>,
        /// By agent: the agents whose current text has a section.
        with_a_section: BTreeMap<String, ScopeReads>,
        /// The agent whose run the start resumed ([`RUNNING`]), when the
        /// first lifetime stopped with its run in flight.
        resumed: Option<ScopeReads>,
        /// Body loads of scopes of the session kind, whatever they hold.
        session_kind_loads: usize,
    }

    impl StartReads {
        /// Session body loads over the configured agents.
        fn agent_loads(&self) -> usize {
            self.with_no_section
                .values()
                .chain(self.with_a_section.values())
                .chain(&self.resumed)
                .map(|reads| reads.loads)
                .sum()
        }

        fn summary(&self) -> String {
            let loads = |agents: &BTreeMap<String, ScopeReads>| -> usize {
                agents.values().map(|reads| reads.loads).sum()
            };
            format!(
                "{} agents with no section and {} with a section: {} and {} session body \
                 loads from the host store, {} over every scope of the session kind{}",
                self.with_no_section.len(),
                self.with_a_section.len(),
                loads(&self.with_no_section),
                loads(&self.with_a_section),
                self.session_kind_loads,
                self.resumed.map_or_else(String::new, |reads| format!(
                    ", and {} of the agent whose run the start resumed",
                    reads.loads
                )),
            )
        }
    }

    fn agent(name: &str, instructions: &[&str]) -> DurableAgentSpec {
        DurableAgentSpec {
            identity: AgentIdentity::parse(name).unwrap(),
            ..configured_spec(instructions)
        }
    }

    /// Start a mob of `with_no_section` configured agents whose text has no
    /// section and [`WITH_A_SECTION`] whose text has one, give every agent
    /// one run (so each has a conversation, and the mob holds no instruction
    /// record of any), stop it, and start it again as a new process on the
    /// same realm with the same configuration. Answers which per-scope
    /// reads that second start, from the realm's open to the end of its
    /// build, made of the agents' session scopes.
    ///
    /// With `a_run_to_resume` the mob has one agent more, [`RUNNING`], whose
    /// text has no section: the first lifetime stops while a run of it
    /// waits for its model, the second start resumes that run, and the
    /// reads are counted until the resumed run calls its model.
    async fn second_start_reads(with_no_section: usize, a_run_to_resume: bool) -> StartReads {
        let store = Arc::new(InMemoryHostStore::new());
        let cache = tempfile::tempdir().unwrap();
        let mob = fresh_mob_id();
        let plain: Vec<String> = (0..with_no_section)
            .map(|index| format!("plain-{index:02}"))
            .collect();
        let titled: Vec<String> = (0..WITH_A_SECTION)
            .map(|index| format!("titled-{index:02}"))
            .collect();
        let running: Vec<String> = a_run_to_resume
            .then(|| RUNNING.to_string())
            .into_iter()
            .collect();
        let roster: Vec<DurableAgentSpec> = plain
            .iter()
            .chain(&running)
            .map(|name| agent(name, &[]))
            .chain(
                titled
                    .iter()
                    .map(|name| agent(name, &["Answer in ALPHA style."])),
            )
            .collect();

        // The first start. Nothing of it is counted.
        let (mut rig, provider) = boot_on_host_store(
            CountingHost::over(&store),
            cache.path(),
            &mob,
            roster.clone(),
        )
        .await;
        let mut scopes = BTreeMap::new();
        for name in plain.iter().chain(&titled).chain(&running) {
            rig.turn(name, &format!("FIRST-TURN-OF-{name}")).await;
            let session = rig
                .mob()
                .resolve_bridge_session_id(&Rig::member(name))
                .await
                .expect("the agent's run left it a conversation");
            scopes.insert(name.clone(), session_scope(&store, &session).await);
        }
        if a_run_to_resume {
            // A run in flight at the stop: its model call waits, and the
            // stop keeps the run for the next start.
            send_only(&rig, RUNNING, &format!("{HOLD} until the next start")).await;
            assert!(rig.asked(HOLD).await, "the run is in flight at the stop");
        }
        // The reopen follows a teardown that settled, with or without a run
        // in flight: the helper fails the row unless the shutdown's report
        // says the mob stopped and every member was unregistered, so
        // nothing of the first lifetime still runs a member (the held model
        // call included) or writes the realm when the next process opens
        // it. On a realm kept in a host store that report is the condition
        // a reopen in this process waits for: the realm's custody is its
        // fence, which lapses below on the store's own clock, and the cache
        // directory holds no custody file.
        rig.shutdown_for_reopen().await;
        drop(provider);
        // The stopped process's lease is still recorded on the store's
        // clock: the next process opens once it lapsed.
        store.lapse_fence_leases();

        // The second start, as a new process: counted from the realm's
        // open to the end of the build and, where the start resumes a run,
        // on until that run calls its model.
        let host = CountingHost::over(&store);
        let (mut rig, provider) =
            boot_on_host_store(Arc::clone(&host), cache.path(), &mob, roster).await;
        if a_run_to_resume {
            assert!(
                rig.asked(HOLD).await,
                "the start resumed the run: its model is called again"
            );
        }
        let reads = host.reads();
        assert!(
            provider.readiness().is_ready(),
            "the realm serves after the second start: {:?}",
            provider.readiness()
        );
        for name in plain.iter().chain(&titled) {
            assert!(rig.dormant(name), "the start woke nothing: {name}");
        }
        rig.release.send_replace(true);
        rig.shutdown().await;
        drop(provider);

        let of = |names: &[String]| -> BTreeMap<String, ScopeReads> {
            names
                .iter()
                .map(|name| (name.clone(), ScopeReads::of(&reads, &scopes[name])))
                .collect()
        };
        let mut session_scopes: Vec<&str> = reads
            .iter()
            .map(HostRead::names)
            .filter(|(kind, _)| *kind == ScopeKind::Session)
            .map(|(_, scope)| scope)
            .collect();
        session_scopes.sort_unstable();
        session_scopes.dedup();
        StartReads {
            with_no_section: of(&plain),
            with_a_section: of(&titled),
            resumed: running
                .first()
                .map(|name| ScopeReads::of(&reads, &scopes[name])),
            session_kind_loads: session_scopes
                .into_iter()
                .map(|scope| ScopeReads::of(&reads, scope).loads)
                .sum(),
        }
    }

    /// A start loads the session body of no configured agent whose text has
    /// no section and makes no per-scope read of its session, and loads the
    /// session body of each agent whose text has a section once: so the
    /// session bodies a start loads do not grow with the configured agents
    /// that have no instructions. (The realm's listing of heads at its open
    /// is not counted: see the module.) Measured on a realm kept in a host
    /// store, where a session is one scope the store serves, for a mob of 6
    /// such agents and for one of 12, each beside 2 agents with a section.
    /// Every agent has a conversation and the mob holds no instruction
    /// record, which is the state in which a start compares an agent with
    /// the sections its session was built with.
    ///
    /// Not shown here: a realm kept under a state directory (the same
    /// comparison over another store), and how long a start takes.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_start_loads_no_session_of_an_agent_with_no_section_and_does_not_grow_with_them() {
        let few = second_start_reads(FEW_WITH_NO_SECTION, false).await;
        let many = second_start_reads(MANY_WITH_NO_SECTION, false).await;
        let measured = format!("{}; {}", few.summary(), many.summary());

        for start in [&few, &many] {
            for (name, reads) in &start.with_no_section {
                assert!(
                    reads.none(),
                    "a start loads no session body of {name}, whose text has no section, and \
                     makes no per-scope read of its session: {reads:?} ({measured})"
                );
            }
            for (name, reads) in &start.with_a_section {
                assert_eq!(
                    reads.loads, 1,
                    "a start loads the session body of {name}, whose text has a section, \
                     once: {reads:?} ({measured})"
                );
            }
        }
        assert_eq!(
            (few.agent_loads(), many.agent_loads()),
            (WITH_A_SECTION, WITH_A_SECTION),
            "the session bodies a start loads are those of the agents with a section, \
             however many agents have none ({measured})"
        );
        assert_eq!(
            few.session_kind_loads, many.session_kind_loads,
            "the session bodies a start loads do not grow with the agents that have no \
             section ({measured})"
        );
    }

    /// A start that resumes an agent's run loads that agent's session body
    /// once, whatever its text: the run needs it. Beside it the start still
    /// loads no session body of an agent with no section and no run to
    /// resume and makes no per-scope read of its session, and loads the
    /// session body of each agent with a section once. So the session
    /// bodies a start loads are at most those of the agents with a run to
    /// resume and those of the agents with a section.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_start_loads_the_session_of_an_agent_whose_run_it_resumes_once() {
        let start = second_start_reads(FEW_WITH_NO_SECTION, true).await;
        let measured = start.summary();

        for (name, reads) in &start.with_no_section {
            assert!(
                reads.none(),
                "a start loads no session body of {name}, whose text has no section and \
                 which has no run to resume, and makes no per-scope read of its session: \
                 {reads:?} ({measured})"
            );
        }
        for (name, reads) in &start.with_a_section {
            assert_eq!(
                reads.loads, 1,
                "a start loads the session body of {name}, whose text has a section, once: \
                 {reads:?} ({measured})"
            );
        }
        let resumed = start.resumed.expect("the row has an agent with a run");
        assert_eq!(
            resumed.loads, 1,
            "a start loads the session body of {RUNNING}, whose run it resumes, once: \
             {resumed:?} ({measured})"
        );
        assert_eq!(
            start.agent_loads(),
            WITH_A_SECTION + 1,
            "the session bodies a start loads are those of the agents with a section and \
             of the agent whose run it resumes ({measured})"
        );
    }
}
