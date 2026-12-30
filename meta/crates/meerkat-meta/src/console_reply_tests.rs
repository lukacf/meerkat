//! Thread references and person-addressed private replies: a console send
//! records where it came from (the member, the interaction, who may read the
//! replies to it and the person they are for), and a reply meant for the one
//! person who made a request reaches only that person: in their own private
//! thread, or as an item of their attention list, never in a shared
//! conversation.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::StreamExt;
use serde_json::{Value, json};

use super::console_human_admission_tests::{BOB, state};
use super::console_side_chat_tests::seeded_member;
use super::console_token_lapse_tests::{console_rpc_as, now_seconds, token};
use super::*;
use crate::console_aggregator::{
    AllowAllConsoleVisibilityPolicy, AppendOutcome, ConsoleCursor, ConsoleDeltaCompaction,
    ConsoleFrame, ConsoleFrameSourceKind, ConsoleFrameStatus, ConsoleLogResult, ConsoleLogStore,
    ConsoleSendDedupeDurability, ConsoleThreadAudience, ConsoleThreadReference,
    ConsoleTimelinePage, ConsoleTimelineQuery, ConsoleTimelineWindowPage,
    ConsoleTimelineWindowQuery, ConsoleVisibilityPolicy, InMemoryConsoleLogStore, NewConsoleFrame,
};
use crate::console_replies::{
    CONSOLE_ATTENTION_PAGE, ConsoleReplies, ConsoleReplyDelivery, ConsoleReplyError,
    ConsoleReplyReceipt,
};
use crate::runtime::{MetadataStoreError, PersistentMetadataStore};
use crate::unified_runtime::{UnifiedRuntime, UnifiedRuntimeBuilder};

#[path = "../tests/support/custody_wait.rs"]
mod custody_wait;

type BoxError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), BoxError>;

const ALICE: &str = "alice@example.test";
const ROOT: &str = "root@example.test";
const ROBOT: &str = "svc:robot";

/// The issuer of every token the rows present.
const ISSUER: &str = "https://trusted.meta.localhost";

/// The text of every reply the rows deliver: no frame of a send or a turn
/// carries it, so a frame or a stream event that does is the reply's.
const REPLY_TEXT: &str = "The released answer: 42 (private reply marker 7f3a).";

/// What [`WithholdReplies`] leaves of a private reply.
const WITHHELD: &str = "[withheld by policy]";

const PROFILES: &str = r#"
[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"
external_addressable = true

[profiles.worker.tools]
comms = true
"#;

fn bearer(subject: &str, email: &str) -> String {
    token(
        json!({ "sub": subject, "email": email, "provider": "google_oauth" }),
        Some(now_seconds() + 3600),
    )
}

fn alice() -> String {
    bearer("oidc-sub-alice", ALICE)
}

fn bob() -> String {
    bearer("oidc-sub-bob", BOB)
}

fn root() -> String {
    bearer("oidc-sub-root", ROOT)
}

fn robot() -> String {
    token(
        json!({ "sub": ROBOT, "email": ROBOT, "actor_type": "service" }),
        Some(now_seconds() + 3600),
    )
}

/// An access configuration under which every signed-in caller may do
/// everything to every agent, with root its one admin.
fn everyone_drives_every_agent() -> AccessController {
    AccessController::new(crate::access::AccessControlConfig {
        enabled: true,
        admins: vec![ROOT.to_string()],
        rules: vec![AccessRule {
            id: "everyone-drives-every-agent".to_string(),
            subjects: vec!["*".to_string()],
            actions: vec!["agent.*".to_string()],
            agents: vec!["*".to_string()],
            ..AccessRule::default()
        }],
        ..crate::access::AccessControlConfig::default()
    })
    .expect("access controller")
}

/// An access configuration that grants no one anything: only root, its
/// admin, sees the agents.
fn no_one_drives_any_agent() -> AccessController {
    AccessController::new(crate::access::AccessControlConfig {
        enabled: true,
        admins: vec![ROOT.to_string()],
        rules: Vec::new(),
        ..crate::access::AccessControlConfig::default()
    })
    .expect("access controller")
}

/// An access configuration under which every signed-in caller may do
/// everything to every agent but view one labelled `tier=secret`: only root,
/// the admin, views those.
fn no_one_views_secret_agents() -> AccessController {
    AccessController::new(crate::access::AccessControlConfig {
        enabled: true,
        admins: vec![ROOT.to_string()],
        rules: vec![
            AccessRule {
                id: "everyone-drives-every-agent".to_string(),
                subjects: vec!["*".to_string()],
                actions: vec!["agent.*".to_string()],
                agents: vec!["*".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "no-one-views-secret-agents".to_string(),
                effect: crate::access::AccessEffect::Deny,
                subjects: vec!["*".to_string()],
                actions: vec!["agent.view".to_string()],
                match_labels: std::collections::BTreeMap::from([(
                    "tier".to_string(),
                    "secret".to_string(),
                )]),
                ..AccessRule::default()
            },
        ],
        ..crate::access::AccessControlConfig::default()
    })
    .expect("access controller")
}

/// A console payload policy that withholds the text of every private reply
/// frame.
struct WithholdReplies;

impl ConsoleVisibilityPolicy for WithholdReplies {
    fn redact_payload(&self, frame: &NewConsoleFrame) -> Option<Value> {
        (frame.kind == "private_reply").then(|| json!({ "text": WITHHELD }))
    }
}

/// A console payload policy that hides every private reply frame.
struct HideReplies;

impl ConsoleVisibilityPolicy for HideReplies {
    fn frame_visible(&self, frame: &ConsoleFrame) -> bool {
        frame.kind != "private_reply"
    }
}

/// The console decisions of the rows: Alice and root allowlisted beside the
/// base people; `sign_in` is the Enforced posture, `read_only` a console
/// that takes no changes.
fn decisions(sign_in: bool, read_only: bool) -> crate::runtime::RuntimeDecisionState {
    let mut decisions = state().decisions;
    decisions
        .auth
        .email_allowlist
        .extend([ALICE.to_string(), ROOT.to_string()]);
    decisions.console.require_app_auth = sign_in;
    decisions.console.read_only = read_only;
    decisions
}

/// A composition over `dir` whose sessions persist (a side chat is a durable
/// fork), its builder finished by `stores` (which may install the stores a
/// row observes). The agent `alpha` is seeded by the caller, once per state
/// directory.
async fn composition(
    dir: &std::path::Path,
    mob_id: &str,
    access: Option<AccessController>,
    stores: impl FnOnce(UnifiedRuntimeBuilder) -> UnifiedRuntimeBuilder,
) -> Result<UnifiedRuntime, BoxError> {
    let mut builder = UnifiedRuntimeBuilder::default()
        .definition(meerkat_mob::MobDefinition::from_toml(&format!(
            "[mob]\nid = \"{mob_id}\"\n{PROFILES}"
        ))?)
        .persistent_state(dir)
        .comms(true)
        .default_llm_client(Arc::new(meerkat_client::TestClient::default()));
    if let Some(access) = access {
        builder = builder.access_controller(access);
    }
    Ok(stores(builder)
        .build()
        .await
        .map_err(|error| error.to_string())?)
}

/// A console over a composition with the agent `alpha`, its console router
/// built by the composition itself. Sign-in on is the Enforced posture for
/// Alice, Bob, root and the robot service; off is an open console.
struct Fixture {
    _dir: tempfile::TempDir,
    owner: UnifiedRuntime,
    app: Router,
}

impl Fixture {
    async fn new(
        mob_id: &str,
        sign_in: bool,
        access: Option<AccessController>,
    ) -> Result<Self, BoxError> {
        Self::build(mob_id, sign_in, access, None, |builder| builder).await
    }

    /// The console, with `host_policy` as the composition's host payload
    /// policy when one is given (it applies before frames are stored).
    async fn with_host_policy(
        mob_id: &str,
        sign_in: bool,
        access: Option<AccessController>,
        host_policy: Option<Arc<dyn ConsoleVisibilityPolicy>>,
    ) -> Result<Self, BoxError> {
        Self::build(mob_id, sign_in, access, host_policy, |builder| builder).await
    }

    /// The console over a composition whose builder `stores` finishes.
    async fn build(
        mob_id: &str,
        sign_in: bool,
        access: Option<AccessController>,
        host_policy: Option<Arc<dyn ConsoleVisibilityPolicy>>,
        stores: impl FnOnce(UnifiedRuntimeBuilder) -> UnifiedRuntimeBuilder,
    ) -> Result<Self, BoxError> {
        let dir = tempfile::tempdir()?;
        let owner = composition(dir.path(), mob_id, access, stores).await?;
        if let Some(policy) = host_policy {
            owner.initialize_console_projection_with_policy(policy)?;
        }
        seeded_member(owner.mob_runtime(), "worker", "alpha", &[]).await?;
        let app = owner.build_console_json_router_with_policy(
            decisions(sign_in, false),
            Arc::new(AllowAllConsoleVisibilityPolicy),
        );
        Ok(Self {
            _dir: dir,
            owner,
            app,
        })
    }

    async fn enforced(mob_id: &str) -> Result<Self, BoxError> {
        Self::new(mob_id, true, Some(everyone_drives_every_agent())).await
    }

    /// Another console router over the same composition, with its own
    /// decisions and its own payload policy.
    fn router(
        &self,
        decisions: crate::runtime::RuntimeDecisionState,
        policy: Arc<dyn ConsoleVisibilityPolicy>,
    ) -> Router {
        self.owner
            .build_console_json_router_with_policy(decisions, policy)
    }

    /// The composition's person-addressed delivery: what a host's reply
    /// route calls.
    fn replies(&self) -> ConsoleReplies {
        self.owner
            .console_replies()
            .expect("a composition with a console router delivers replies")
    }

    async fn stop(self) {
        let _ = self.owner.shutdown().await;
    }
}

/// `POST /console/send` of a question to `identity` as the holder of
/// `bearer` (no token on an open console): the accepted send.
async fn send(app: &Router, bearer: Option<&str>, identity: &str, key: &str) -> Value {
    use tower::ServiceExt;
    let mut request = axum::http::Request::builder()
        .method("POST")
        .uri("/console/send")
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(bearer) = bearer {
        request = request.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    let response = app
        .clone()
        .oneshot(
            request
                .body(axum::body::Body::from(
                    json!({
                        "identity": identity,
                        "content": format!("What does the report say? ({key})"),
                        "origin": "console",
                        "idempotency_key": key,
                    })
                    .to_string(),
                ))
                .expect("send request"),
        )
        .await
        .expect("send response");
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("send body");
    let accepted: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    assert_eq!(status, StatusCode::OK, "the send is accepted: {accepted:#}");
    accepted
}

fn interaction_of(accepted: &Value) -> String {
    accepted["interaction_id"]
        .as_str()
        .expect("an accepted send names its interaction")
        .to_string()
}

/// `meta/fork_member` of `source` into the side chat `side_chat` as the
/// holder of `bearer`, retried while the source still settles its last turn.
async fn fork_side_chat(app: &Router, bearer: &str, source: &str, side_chat: &str) {
    let params = json!({ "source_member_id": source, "agent_identity": side_chat });
    let mut answer = Value::Null;
    for _ in 0..50 {
        answer = console_rpc_as(app, Some(bearer), "meta/fork_member", params.clone()).await;
        let busy = answer["error"]["data"]["kind"] == json!("fork_source_unavailable")
            && answer["error"]["data"]["cause"] == json!("running");
        if !busy {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        answer["error"].is_null(),
        "the side chat is forked: {answer:#}"
    );
}

/// The `caller_scope` `meta/console/whoami` reports to the holder of
/// `bearer`.
async fn caller_scope(app: &Router, bearer: &str) -> String {
    let whoami = console_rpc_as(app, Some(bearer), "meta/console/whoami", json!({})).await;
    whoami["result"]["caller_scope"]
        .as_str()
        .expect("whoami reports the caller scope")
        .to_string()
}

/// The frames of `identity` (every identity when `None`) the holder of
/// `bearer` reads, or the answer's error.
async fn timeline(app: &Router, bearer: &str, identity: Option<&str>) -> Result<Vec<Value>, Value> {
    let mut params = json!({ "limit": 500 });
    if let Some(identity) = identity {
        params["identity"] = json!(identity);
    }
    let answer = console_rpc_as(app, Some(bearer), "meta/console/query_timeline", params).await;
    if !answer["error"].is_null() {
        return Err(answer["error"].clone());
    }
    Ok(answer["result"]["frames"]
        .as_array()
        .cloned()
        .unwrap_or_default())
}

fn carries_reply(value: &Value) -> bool {
    value.to_string().contains(REPLY_TEXT)
}

/// The attention items the holder of `bearer` reads, or the answer's error.
async fn attention(app: &Router, bearer: &str) -> Result<Vec<Value>, Value> {
    let answer = console_rpc_as(app, Some(bearer), "meta/console/attention", json!({})).await;
    if !answer["error"].is_null() {
        return Err(answer["error"].clone());
    }
    Ok(answer["result"]["items"]
        .as_array()
        .cloned()
        .unwrap_or_default())
}

/// The keys of `fixture`'s attention documents that hold `part` (`/item/`
/// for the items' records, `/live/` for their listing entries).
async fn attention_keys(fixture: &Fixture, part: &str) -> Vec<String> {
    fixture
        .owner
        .persistent_metadata()
        .realm_document_keys("console-attention/")
        .await
        .expect("attention keys")
        .into_iter()
        .filter(|key| key.contains(part))
        .collect()
}

fn is_attention(receipt: &Result<ConsoleReplyReceipt, ConsoleReplyError>) -> bool {
    matches!(
        receipt,
        Ok(receipt) if matches!(receipt.delivery, ConsoleReplyDelivery::Attention { .. })
    )
}

fn is_thread(receipt: &Result<ConsoleReplyReceipt, ConsoleReplyError>) -> bool {
    matches!(
        receipt,
        Ok(receipt) if matches!(receipt.delivery, ConsoleReplyDelivery::Thread { .. })
    )
}

/// One open `GET /console/timeline/stream` as a client reads it.
struct TimelineStream {
    body: axum::body::BodyDataStream,
    buffered: String,
}

impl TimelineStream {
    async fn open(app: &Router, bearer: &str) -> Self {
        Self::open_at(app, bearer, "/console/timeline/stream").await
    }

    /// The stream at `uri` (a scoped stream names its identity there).
    async fn open_at(app: &Router, bearer: &str, uri: &str) -> Self {
        use tower::ServiceExt;
        let response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri(uri)
                    .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                    .body(axum::body::Body::empty())
                    .expect("stream request"),
            )
            .await
            .expect("stream response");
        assert_eq!(response.status(), StatusCode::OK);
        let mut stream = Self {
            body: response.into_body().into_data_stream(),
            buffered: String::new(),
        };
        // The stream is live once its replay snapshot completed.
        let opened = stream.events_for(Duration::from_secs(5)).await;
        assert!(
            opened
                .iter()
                .any(|event| event.contains("snapshot_complete")),
            "the stream completes its snapshot: {opened:?}"
        );
        stream
    }

    /// The raw events read within `wait`, or until the stream ends.
    async fn events_for(&mut self, wait: Duration) -> Vec<String> {
        let deadline = tokio::time::Instant::now() + wait;
        let mut events = Vec::new();
        loop {
            while let Some(end) = self.buffered.find("\n\n") {
                let event: String = self.buffered.drain(..end + 2).collect();
                events.push(event);
                if events
                    .last()
                    .is_some_and(|event| event.contains("snapshot_complete"))
                {
                    return events;
                }
            }
            match tokio::time::timeout_at(deadline, self.body.next()).await {
                Err(_) | Ok(None) => return events,
                Ok(Some(chunk)) => self
                    .buffered
                    .push_str(&String::from_utf8_lossy(&chunk.expect("a stream chunk"))),
            }
        }
    }
}

/// A metadata store that counts its reads of attention documents.
#[derive(Default)]
struct CountingMetadataStore {
    inner: crate::InMemoryMetadataStore,
    attention_reads: AtomicUsize,
}

impl CountingMetadataStore {
    /// The attention documents read since the last call.
    fn take_attention_reads(&self) -> usize {
        self.attention_reads.swap(0, Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl PersistentMetadataStore for CountingMetadataStore {
    async fn get_subscription_cursor(
        &self,
        mob_id: &str,
    ) -> Result<Option<u64>, MetadataStoreError> {
        self.inner.get_subscription_cursor(mob_id).await
    }

    async fn set_subscription_cursor(
        &self,
        mob_id: &str,
        cursor: u64,
    ) -> Result<(), MetadataStoreError> {
        self.inner.set_subscription_cursor(mob_id, cursor).await
    }

    async fn load_member_idle_retire_overrides(
        &self,
    ) -> Result<Vec<crate::MemberIdleRetireOverrideRecord>, MetadataStoreError> {
        self.inner.load_member_idle_retire_overrides().await
    }

    async fn set_member_idle_retire_override(
        &self,
        record: &crate::MemberIdleRetireOverrideRecord,
    ) -> Result<(), MetadataStoreError> {
        self.inner.set_member_idle_retire_override(record).await
    }

    async fn clear_member_idle_retire_override(
        &self,
        record: &crate::MemberIdleRetireOverrideRecord,
    ) -> Result<(), MetadataStoreError> {
        self.inner.clear_member_idle_retire_override(record).await
    }

    async fn identity_tool_record(
        &self,
        mob_id: &str,
        identity: &str,
    ) -> Result<Option<crate::IdentityToolRecord>, MetadataStoreError> {
        self.inner.identity_tool_record(mob_id, identity).await
    }

    async fn set_identity_tool_record(
        &self,
        record: &crate::IdentityToolRecord,
    ) -> Result<(), MetadataStoreError> {
        self.inner.set_identity_tool_record(record).await
    }

    async fn load_identity_rotation_intents(
        &self,
        mob_id: &str,
    ) -> Result<Vec<crate::IdentityRotationIntent>, MetadataStoreError> {
        self.inner.load_identity_rotation_intents(mob_id).await
    }

    async fn set_identity_rotation_intent(
        &self,
        intent: &crate::IdentityRotationIntent,
    ) -> Result<(), MetadataStoreError> {
        self.inner.set_identity_rotation_intent(intent).await
    }

    async fn clear_identity_rotation_intent(
        &self,
        mob_id: &str,
        identity: &str,
    ) -> Result<(), MetadataStoreError> {
        self.inner
            .clear_identity_rotation_intent(mob_id, identity)
            .await
    }

    async fn lifecycle_projection_cursor(
        &self,
        mob_id: &str,
    ) -> Result<Option<crate::LifecycleProjectionCursor>, MetadataStoreError> {
        self.inner.lifecycle_projection_cursor(mob_id).await
    }

    async fn set_lifecycle_projection_cursor(
        &self,
        cursor: &crate::LifecycleProjectionCursor,
    ) -> Result<(), MetadataStoreError> {
        self.inner.set_lifecycle_projection_cursor(cursor).await
    }

    async fn lifecycle_effect_intent(
        &self,
        mob_id: &str,
        key: &crate::LifecycleIntentKey,
    ) -> Result<Option<crate::LifecycleEffectIntent>, MetadataStoreError> {
        self.inner.lifecycle_effect_intent(mob_id, key).await
    }

    async fn set_lifecycle_effect_intent(
        &self,
        intent: &crate::LifecycleEffectIntent,
    ) -> Result<(), MetadataStoreError> {
        self.inner.set_lifecycle_effect_intent(intent).await
    }

    async fn clear_lifecycle_effect_intent(
        &self,
        mob_id: &str,
        key: &crate::LifecycleIntentKey,
    ) -> Result<(), MetadataStoreError> {
        self.inner.clear_lifecycle_effect_intent(mob_id, key).await
    }

    async fn lifecycle_effect_intents(
        &self,
        mob_id: &str,
    ) -> Result<Vec<crate::LifecycleEffectIntent>, MetadataStoreError> {
        self.inner.lifecycle_effect_intents(mob_id).await
    }

    async fn record_lifecycle_effect_failure(
        &self,
        failure: &crate::LifecycleEffectFailure,
    ) -> Result<(), MetadataStoreError> {
        self.inner.record_lifecycle_effect_failure(failure).await
    }

    async fn lifecycle_effect_failures(
        &self,
        mob_id: &str,
        skip: usize,
        limit: usize,
    ) -> Result<Vec<crate::LifecycleEffectFailure>, MetadataStoreError> {
        self.inner
            .lifecycle_effect_failures(mob_id, skip, limit)
            .await
    }

    async fn prune_lifecycle_effect_failures(
        &self,
        mob_id: &str,
        keep: usize,
    ) -> Result<usize, MetadataStoreError> {
        self.inner
            .prune_lifecycle_effect_failures(mob_id, keep)
            .await
    }

    async fn release_mob_records(
        &self,
        mob_id: &str,
    ) -> Result<crate::MobRecordsRelease, MetadataStoreError> {
        self.inner.release_mob_records(mob_id).await
    }

    async fn settle_detached_writes(&self) {
        self.inner.settle_detached_writes().await;
    }

    fn realm_document_retention(&self) -> Option<crate::RecordRetention> {
        self.inner.realm_document_retention()
    }

    async fn realm_document(&self, key: &str) -> Result<Option<String>, MetadataStoreError> {
        if key.starts_with("console-attention/") {
            self.attention_reads.fetch_add(1, Ordering::SeqCst);
        }
        self.inner.realm_document(key).await
    }

    async fn set_realm_document(
        &self,
        key: &str,
        document: Option<&str>,
    ) -> Result<(), MetadataStoreError> {
        self.inner.set_realm_document(key, document).await
    }

    async fn realm_document_keys(&self, prefix: &str) -> Result<Vec<String>, MetadataStoreError> {
        self.inner.realm_document_keys(prefix).await
    }
}

/// A console log that counts its reads of send records.
#[derive(Default)]
struct CountingConsoleLog {
    inner: InMemoryConsoleLogStore,
    send_record_reads: AtomicUsize,
}

impl CountingConsoleLog {
    /// The send records read since the last call.
    fn take_send_record_reads(&self) -> usize {
        self.send_record_reads.swap(0, Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl ConsoleLogStore for CountingConsoleLog {
    fn supports_send_transitions(&self) -> bool {
        self.inner.supports_send_transitions()
    }

    async fn commit_send_change(
        &self,
        mob_id: Option<&meerkat_mob::MobId>,
        frame_id: &str,
        transition: crate::console_aggregator::SendTransition,
        note: Option<(&'static str, serde_json::Value)>,
    ) -> ConsoleLogResult<Option<crate::console_aggregator::ConsoleSendCommit>> {
        self.inner
            .commit_send_change(mob_id, frame_id, transition, note)
            .await
    }

    async fn append_if_absent(&self, frame: NewConsoleFrame) -> ConsoleLogResult<AppendOutcome> {
        self.inner.append_if_absent(frame).await
    }

    async fn update_frame_status(
        &self,
        frame_id: &str,
        status: ConsoleFrameStatus,
    ) -> ConsoleLogResult<Option<ConsoleFrame>> {
        self.inner.update_frame_status(frame_id, status).await
    }

    async fn query_frames(
        &self,
        query: ConsoleTimelineQuery,
    ) -> ConsoleLogResult<ConsoleTimelinePage> {
        self.inner.query_frames(query).await
    }

    async fn query_windowed_frames(
        &self,
        query: ConsoleTimelineWindowQuery,
    ) -> ConsoleLogResult<ConsoleTimelineWindowPage> {
        self.inner.query_windowed_frames(query).await
    }

    async fn frame_by_dedupe_key(
        &self,
        dedupe_key: &str,
    ) -> ConsoleLogResult<Option<ConsoleFrame>> {
        self.inner.frame_by_dedupe_key(dedupe_key).await
    }

    async fn send_frame_by_interaction(
        &self,
        interaction_id: &str,
    ) -> ConsoleLogResult<Option<ConsoleFrame>> {
        self.send_record_reads.fetch_add(1, Ordering::SeqCst);
        self.inner.send_frame_by_interaction(interaction_id).await
    }

    async fn unsettled_send_frames(
        &self,
        window: usize,
        limit: usize,
    ) -> ConsoleLogResult<Vec<ConsoleFrame>> {
        self.inner.unsettled_send_frames(window, limit).await
    }

    async fn latest_activity_times(
        &self,
        identities: &[String],
    ) -> ConsoleLogResult<std::collections::HashMap<String, u64>> {
        self.inner.latest_activity_times(identities).await
    }

    fn send_dedupe_durability(&self) -> ConsoleSendDedupeDurability {
        self.inner.send_dedupe_durability()
    }

    async fn latest_cursor(&self) -> ConsoleLogResult<Option<ConsoleCursor>> {
        self.inner.latest_cursor().await
    }

    async fn history_prefix_revision(&self) -> ConsoleLogResult<Option<String>> {
        self.inner.history_prefix_revision().await
    }

    async fn compact_message_deltas(
        &self,
        compaction: &ConsoleDeltaCompaction,
    ) -> ConsoleLogResult<usize> {
        self.inner.compact_message_deltas(compaction).await
    }

    async fn clear_frames(&self) -> ConsoleLogResult<()> {
        self.inner.clear_frames().await
    }

    async fn record_source_watermark(
        &self,
        runtime_key: &str,
        source_kind: ConsoleFrameSourceKind,
        source_cursor: &str,
    ) -> ConsoleLogResult<()> {
        self.inner
            .record_source_watermark(runtime_key, source_kind, source_cursor)
            .await
    }

    async fn source_watermark(
        &self,
        runtime_key: &str,
        source_kind: ConsoleFrameSourceKind,
    ) -> ConsoleLogResult<Option<String>> {
        self.inner.source_watermark(runtime_key, source_kind).await
    }
}

/// A person's console send records its thread: the member it went to, its
/// interaction, the audience of its replies and the person they are for
/// (the sender's private-owner key, as `whoami` reports it, the sender's
/// console principal, and the qualified principal the send carried to the
/// agent's run as its requester). A send to a shared agent is a shared
/// thread, a send to the sender's own private side chat a person thread.
/// An open console's anonymous send names no person to reply to.
#[tokio::test]
async fn thread_ref_recorded_with_requester() -> TestResult {
    let fixture = Fixture::enforced("mu16-thread-ref").await?;
    let alice = alice();
    let alice_scope = caller_scope(&fixture.app, &alice).await;
    let alice_requester = crate::runtime::console_human_principal(ISSUER, "oidc-sub-alice")?;
    fork_side_chat(&fixture.app, &alice, "alpha", "alpha-side").await;
    let shared = send(&fixture.app, Some(&alice), "alpha", "thread-shared").await;
    let private = send(&fixture.app, Some(&alice), "alpha-side", "thread-private").await;
    let replies = fixture.replies();

    let reference = replies.thread_reference(&interaction_of(&shared)).await?;
    assert_eq!(
        reference,
        Some(ConsoleThreadReference {
            identity: "alpha".to_string(),
            interaction_id: interaction_of(&shared),
            input_frame_id: shared["input_frame_id"]
                .as_str()
                .expect("frame")
                .to_string(),
            audience: ConsoleThreadAudience::Shared,
            addressee: Some(alice_scope.clone()),
            access_principal: Some(ALICE.to_string()),
            requester: Some(alice_requester.clone()),
        }),
        "a person's send to a shared agent records a shared thread addressed to them"
    );
    let reference = replies.thread_reference(&interaction_of(&private)).await?;
    assert_eq!(
        reference,
        Some(ConsoleThreadReference {
            identity: "alpha-side".to_string(),
            interaction_id: interaction_of(&private),
            input_frame_id: private["input_frame_id"]
                .as_str()
                .expect("frame")
                .to_string(),
            audience: ConsoleThreadAudience::Person,
            addressee: Some(alice_scope),
            access_principal: Some(ALICE.to_string()),
            requester: Some(alice_requester),
        }),
        "a send to the sender's own private side chat records a person thread"
    );
    fixture.stop().await;

    let open = Fixture::new("mu16-thread-ref-open", false, None).await?;
    let anonymous = send(&open.app, None, "alpha", "thread-anonymous").await;
    let reference = open
        .replies()
        .thread_reference(&interaction_of(&anonymous))
        .await?;
    assert_eq!(
        reference.as_ref().map(|reference| (
            reference.audience,
            reference.addressee.clone(),
            reference.requester.clone()
        )),
        Some((ConsoleThreadAudience::Shared, None, None)),
        "an open console's anonymous send records a thread that names no person: {reference:?}"
    );
    open.stop().await;
    Ok(())
}

/// A reply to Alice's request in a shared agent is an item of Alice's
/// attention list, with its text and a link to her request, and of no one
/// else's: Bob and the access admin read none, and no timeline stream, Bob's
/// or Alice's, carries it.
#[tokio::test]
async fn person_addressed_item_visible_only_to_addressee() -> TestResult {
    let fixture = Fixture::enforced("mu16-item-addressee").await?;
    let (alice, bob, root) = (alice(), bob(), root());
    let sent = send(&fixture.app, Some(&alice), "alpha", "item-question").await;
    let mut bob_stream = TimelineStream::open(&fixture.app, &bob).await;
    let mut alice_stream = TimelineStream::open(&fixture.app, &alice).await;

    let receipt = fixture
        .replies()
        .deliver(&interaction_of(&sent), "reply-1", REPLY_TEXT)
        .await;
    assert!(
        is_attention(&receipt),
        "the reply to Alice's request in a shared agent is delivered as an item addressed to \
         her: {receipt:?}"
    );

    let capabilities =
        console_rpc_as(&fixture.app, Some(&alice), "meta/capabilities", json!({})).await;
    let methods = capabilities["result"]["methods"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        methods.contains(&json!("meta/console/attention"))
            && methods.contains(&json!("meta/console/attention/dismiss")),
        "the console lists its attention methods: {methods:?}"
    );
    let items = attention(&fixture.app, &alice).await;
    let items = items.expect("Alice reads her attention list");
    assert_eq!(items.len(), 1, "Alice's list holds the reply: {items:#?}");
    assert_eq!(items[0]["kind"], json!("private_reply"));
    assert_eq!(items[0]["text"], json!(REPLY_TEXT));
    assert_eq!(
        items[0]["origin"],
        json!({
            "identity": "alpha",
            "interaction_id": interaction_of(&sent),
            "input_frame_id": sent["input_frame_id"],
        }),
        "the item links to the request it answers"
    );
    for (who, bearer) in [("Bob", &bob), ("the access admin", &root)] {
        let items = attention(&fixture.app, bearer).await;
        assert_eq!(
            items.as_ref().map(Vec::len),
            Ok(0),
            "{who} reads no item addressed to Alice: {items:?}"
        );
    }
    for (who, stream) in [("Bob", &mut bob_stream), ("Alice", &mut alice_stream)] {
        let events = stream.events_for(Duration::from_secs(2)).await;
        assert!(
            !events.iter().any(|event| event.contains(REPLY_TEXT)),
            "{who}'s timeline stream carries no reply: {events:?}"
        );
    }
    fixture.stop().await;
    Ok(())
}

/// A reply to a request made in a shared agent is never appended to that
/// agent's transcript: no frame of it is there for Alice, Bob or the access
/// admin, and no frame anywhere carries it.
#[tokio::test]
async fn private_reply_never_appends_to_shared_transcript() -> TestResult {
    let fixture = Fixture::enforced("mu16-no-shared-frame").await?;
    let (alice, bob, root) = (alice(), bob(), root());
    let sent = send(&fixture.app, Some(&alice), "alpha", "shared-question").await;

    let receipt = fixture
        .replies()
        .deliver(&interaction_of(&sent), "reply-1", REPLY_TEXT)
        .await;
    assert!(
        is_attention(&receipt),
        "the reply goes to a person-addressed item: {receipt:?}"
    );
    for (who, bearer) in [
        ("Alice", &alice),
        ("Bob", &bob),
        ("the access admin", &root),
    ] {
        let frames = timeline(&fixture.app, bearer, Some("alpha"))
            .await
            .expect("the shared agent's timeline");
        assert!(
            frames
                .iter()
                .any(|frame| frame["interaction_id"] == json!(interaction_of(&sent))),
            "{who} reads Alice's question in the shared agent"
        );
        assert!(
            !frames
                .iter()
                .any(|frame| frame["kind"] == json!("private_reply") || carries_reply(frame)),
            "no reply frame is in the shared agent's transcript for {who}"
        );
    }
    let everything = timeline(&fixture.app, &root, None)
        .await
        .expect("the whole timeline");
    assert!(
        !everything.iter().any(carries_reply),
        "no frame anywhere carries the reply"
    );
    fixture.stop().await;
    Ok(())
}

/// A reply to Alice's request in her own private side chat is appended to
/// that side chat as a `private_reply` frame that answers her request: Alice
/// reads it there, Bob cannot read the side chat at all and no frame he
/// reads carries it, and no attention item is made.
#[tokio::test]
async fn private_reply_to_person_thread_appends_there() -> TestResult {
    let fixture = Fixture::enforced("mu16-person-thread").await?;
    let (alice, bob) = (alice(), bob());
    fork_side_chat(&fixture.app, &alice, "alpha", "alpha-side").await;
    let sent = send(&fixture.app, Some(&alice), "alpha-side", "side-question").await;

    let receipt = fixture
        .replies()
        .deliver(&interaction_of(&sent), "reply-1", REPLY_TEXT)
        .await;
    let Ok(receipt) = receipt else {
        panic!("the reply to Alice's request in her side chat is delivered: {receipt:?}");
    };
    let ConsoleReplyDelivery::Thread { frame_id } = &receipt.delivery else {
        panic!("the reply is appended to her private thread: {receipt:?}");
    };

    let frames = timeline(&fixture.app, &alice, Some("alpha-side"))
        .await
        .expect("Alice reads her side chat");
    let reply = frames
        .iter()
        .find(|frame| frame["kind"] == json!("private_reply"))
        .unwrap_or_else(|| panic!("Alice's side chat holds the reply: {frames:#?}"));
    assert_eq!(reply["id"], json!(frame_id));
    assert_eq!(reply["payload"]["text"], json!(REPLY_TEXT));
    assert_eq!(
        reply["caused_by_frame_id"], sent["input_frame_id"],
        "the reply answers her request"
    );

    // Bob may not know of Alice's private side chat: his read of it is
    // answered as a read of an identity no member holds, and shows him
    // nothing of it.
    let hidden = timeline(&fixture.app, &bob, Some("alpha-side")).await;
    let absent = timeline(&fixture.app, &bob, Some("no-such-side-chat")).await;
    assert_eq!(
        hidden, absent,
        "Bob reads Alice's side chat as a member that does not exist"
    );
    assert!(
        hidden.iter().flatten().next().is_none(),
        "Bob cannot read Alice's side chat: {hidden:?}"
    );
    let bobs = timeline(&fixture.app, &bob, None)
        .await
        .expect("Bob's timeline");
    assert!(
        !bobs.iter().any(carries_reply),
        "no frame Bob reads carries the reply"
    );
    let items = attention(&fixture.app, &alice).await;
    assert_eq!(
        items.as_ref().map(Vec::len),
        Ok(0),
        "a reply in her own thread makes no attention item: {items:?}"
    );
    fixture.stop().await;
    Ok(())
}

/// One reply is delivered once: the same reply id with the same text answers
/// the first delivery's receipt, other text is refused, and the receipt is
/// answered afterwards, which a host's committed check reads.
#[tokio::test]
async fn a_private_reply_is_delivered_once_per_reply_id() -> TestResult {
    let fixture = Fixture::enforced("mu16-once").await?;
    let alice = alice();
    let sent = send(&fixture.app, Some(&alice), "alpha", "once-question").await;
    let interaction = interaction_of(&sent);
    let replies = fixture.replies();

    let first = replies.deliver(&interaction, "reply-1", REPLY_TEXT).await;
    let Ok(first) = first else {
        panic!("the reply is delivered: {first:?}");
    };
    assert_eq!(
        replies.deliver(&interaction, "reply-1", REPLY_TEXT).await,
        Ok(first.clone()),
        "the same reply again answers the first delivery's receipt"
    );
    assert_eq!(
        replies
            .deliver(&interaction, "reply-1", "Another answer.")
            .await,
        Err(ConsoleReplyError::Conflict),
        "the reply id with other text is refused"
    );
    assert_eq!(
        replies.delivered(&interaction, "reply-1").await,
        Ok(Some(first)),
        "the delivery is answered afterwards"
    );
    assert_eq!(
        replies.delivered(&interaction, "reply-2").await,
        Ok(None),
        "a reply never delivered is not"
    );
    assert_eq!(
        replies.attention_retention(),
        Some(crate::runtime::RecordRetention::Durable),
        "a composition over a state directory keeps its attention list, and the receipts in \
         it, across restarts"
    );
    let items = attention(&fixture.app, &alice).await;
    assert_eq!(
        items.as_ref().map(Vec::len),
        Ok(1),
        "Alice holds one item: {items:?}"
    );
    fixture.stop().await;
    Ok(())
}

/// A host's payload policy may redact a private reply's frame before it is
/// stored. The reply is still delivered once into the person's thread: the
/// first delivery answers its receipt, the same reply again answers it too,
/// and the text the stored frame no longer carries is not read as other
/// text.
#[tokio::test]
async fn a_redacted_private_reply_is_delivered_once() -> TestResult {
    struct RedactReplies;
    impl ConsoleVisibilityPolicy for RedactReplies {
        fn redact_payload(&self, frame: &NewConsoleFrame) -> Option<Value> {
            (frame.kind == "private_reply").then(|| json!({ "redacted": true }))
        }
    }
    let fixture = Fixture::with_host_policy(
        "mu16-redacted-reply",
        true,
        Some(everyone_drives_every_agent()),
        Some(Arc::new(RedactReplies)),
    )
    .await?;
    let alice = alice();
    fork_side_chat(&fixture.app, &alice, "alpha", "alpha-side").await;
    let sent = send(
        &fixture.app,
        Some(&alice),
        "alpha-side",
        "redacted-question",
    )
    .await;
    let interaction = interaction_of(&sent);
    let replies = fixture.replies();

    let first = replies.deliver(&interaction, "reply-1", REPLY_TEXT).await;
    let Ok(first) = first else {
        panic!("the redacted reply is delivered: {first:?}");
    };
    assert!(
        matches!(first.delivery, ConsoleReplyDelivery::Thread { .. }),
        "the reply is appended to her private thread: {first:?}"
    );
    assert_eq!(
        replies.deliver(&interaction, "reply-1", REPLY_TEXT).await,
        Ok(first.clone()),
        "the same reply again answers the first delivery's receipt"
    );
    assert_eq!(
        replies.delivered(&interaction, "reply-1").await,
        Ok(Some(first)),
        "the delivery is answered afterwards"
    );
    fixture.stop().await;
    Ok(())
}

/// A host's payload policy that rewrites a private reply's frame rewrites
/// the attention item the reply becomes too: the item is stored and served
/// in the form the reply's frame would be stored in, so the person never
/// reads more in their attention list than in a thread.
#[tokio::test]
async fn a_redaction_policy_rewrites_the_attention_item_like_the_frame() -> TestResult {
    let fixture = Fixture::with_host_policy(
        "mu16-redacted-item",
        true,
        Some(everyone_drives_every_agent()),
        Some(Arc::new(WithholdReplies)),
    )
    .await?;
    let alice = alice();
    let alice_scope = caller_scope(&fixture.app, &alice).await;
    let sent = send(
        &fixture.app,
        Some(&alice),
        "alpha",
        "redacted-item-question",
    )
    .await;
    let interaction = interaction_of(&sent);
    let replies = fixture.replies();

    let first = replies.deliver(&interaction, "reply-1", REPLY_TEXT).await;
    let Ok(first) = first else {
        panic!("the reply is delivered: {first:?}");
    };
    let ConsoleReplyDelivery::Attention { item_id } = &first.delivery else {
        panic!("a reply to a request in a shared agent is an attention item: {first:?}");
    };

    let answer = console_rpc_as(
        &fixture.app,
        Some(&alice),
        "meta/console/attention",
        json!({}),
    )
    .await;
    assert!(
        !carries_reply(&answer),
        "the attention list serves none of the text the policy withheld: {answer:#}"
    );
    let items = answer["result"]["items"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(items.len(), 1, "{answer:#}");
    assert_eq!(items[0]["text"], json!(WITHHELD), "{answer:#}");
    assert_eq!(items[0]["redacted"], json!(true), "{answer:#}");
    let stored = fixture
        .owner
        .console_attention()
        .expect("the composition keeps an attention list")
        .item(&alice_scope, item_id)
        .await?;
    assert!(
        !format!("{stored:?}").contains(REPLY_TEXT),
        "the item is stored redacted: {stored:?}"
    );

    assert_eq!(
        replies.deliver(&interaction, "reply-1", REPLY_TEXT).await,
        Ok(first.clone()),
        "the same reply again answers the first delivery's receipt"
    );
    assert_eq!(
        replies.delivered(&interaction, "reply-1").await,
        Ok(Some(first)),
        "the delivery is answered afterwards"
    );
    fixture.stop().await;
    Ok(())
}

/// A console router whose own payload policy withholds private replies
/// serves the reply in the person's private thread withheld, and the
/// person's attention item no more fully: the list applies the serving
/// console's policy over the host's, as the thread does. A router that
/// keeps every payload serves the same item whole.
#[tokio::test]
async fn a_view_policy_withholds_the_item_like_the_thread() -> TestResult {
    let fixture = Fixture::with_host_policy(
        "mu16-view-policy",
        true,
        Some(everyone_drives_every_agent()),
        Some(Arc::new(AllowAllConsoleVisibilityPolicy)),
    )
    .await?;
    let app = fixture.router(decisions(true, false), Arc::new(WithholdReplies));
    let alice = alice();
    fork_side_chat(&app, &alice, "alpha", "alpha-side").await;
    let private = send(&app, Some(&alice), "alpha-side", "view-private").await;
    let shared = send(&app, Some(&alice), "alpha", "view-shared").await;
    let replies = fixture.replies();
    let in_thread = replies
        .deliver(&interaction_of(&private), "reply-1", REPLY_TEXT)
        .await;
    assert!(is_thread(&in_thread), "{in_thread:?}");
    let as_item = replies
        .deliver(&interaction_of(&shared), "reply-1", REPLY_TEXT)
        .await;
    assert!(is_attention(&as_item), "{as_item:?}");

    let frames = timeline(&app, &alice, Some("alpha-side"))
        .await
        .expect("Alice reads her side chat");
    let reply = frames
        .iter()
        .find(|frame| frame["kind"] == json!("private_reply"))
        .unwrap_or_else(|| panic!("the side chat holds the reply: {frames:#?}"));
    assert!(
        !carries_reply(reply),
        "the router's policy withholds the reply in the thread: {reply:#}"
    );
    let items = attention(&app, &alice).await.expect("Alice's list");
    assert_eq!(items.len(), 1, "{items:#?}");
    assert!(
        !items.iter().any(carries_reply),
        "the attention list shows no more of the reply than the thread: {items:#?}"
    );
    assert_eq!(items[0]["text"], json!(WITHHELD), "{items:#?}");
    assert_eq!(items[0]["redacted"], json!(true), "{items:#?}");

    let whole = attention(&fixture.app, &alice).await.expect("Alice's list");
    assert_eq!(
        whole.first().map(|item| item["text"].clone()),
        Some(json!(REPLY_TEXT)),
        "a router that keeps every payload serves the item whole: {whole:#?}"
    );
    fixture.stop().await;
    Ok(())
}

/// Whether the kernel's lock table names a holder of `custody`, for a lock
/// the row knows is held. One reading of the table can skip a held entry
/// (the kernel hands it out a page at a time and resumes by position, see
/// `tests/support/custody_wait.rs`), and a host whose locks change while the
/// table is read makes that likelier. So a reading that names a holder is
/// the fact, and a reading that names none is asked again, up to
/// `HELD_READINGS` times with a short pause between two. `Some(false)` when
/// none of them named a holder, `None` when a reading could not be made.
#[cfg(target_os = "linux")]
async fn held_custody_named(custody: &std::path::Path) -> Option<bool> {
    /// The readings asked of a held lock before the table is taken not to
    /// name this file on this host.
    const HELD_READINGS: usize = 20;
    for reading in 0..HELD_READINGS {
        if reading > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        if custody_wait::custody_holder_named(custody)? {
            return Some(true);
        }
    }
    Some(false)
}

/// A later policy change reaches the items delivered before it: replies
/// delivered while the console kept every payload, then the composition
/// restarts with a console whose policy withholds private replies. The
/// thread serves the earlier reply withheld, and the earlier attention item
/// no more fully.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_policy_withholds_the_earlier_item_like_the_thread() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mob_id = "mu16-later-policy";
    let alice = alice();
    // The execution custody file of the runtime store in `dir`.
    #[cfg(target_os = "linux")]
    let custody = {
        let mut custody = dir
            .path()
            .join(crate::storage_layout::RUNTIME_DB_FILE_NAME)
            .into_os_string();
        custody.push(".execution-custody");
        std::path::PathBuf::from(custody)
    };
    {
        let first = composition(
            dir.path(),
            mob_id,
            Some(everyone_drives_every_agent()),
            |builder| builder,
        )
        .await?;
        seeded_member(first.mob_runtime(), "worker", "alpha", &[]).await?;
        let app = first.build_console_json_router_with_policy(
            decisions(true, false),
            Arc::new(AllowAllConsoleVisibilityPolicy),
        );
        fork_side_chat(&app, &alice, "alpha", "alpha-side").await;
        let private = send(&app, Some(&alice), "alpha-side", "later-private").await;
        let shared = send(&app, Some(&alice), "alpha", "later-shared").await;
        let replies = first.console_replies().expect("replies");
        let in_thread = replies
            .deliver(&interaction_of(&private), "reply-1", REPLY_TEXT)
            .await;
        assert!(is_thread(&in_thread), "{in_thread:?}");
        let as_item = replies
            .deliver(&interaction_of(&shared), "reply-1", REPLY_TEXT)
            .await;
        assert!(is_attention(&as_item), "{as_item:?}");
        let items = attention(&app, &alice).await.expect("Alice's list");
        assert!(items.iter().any(carries_reply), "{items:#?}");
        // The second composition below reopens `dir` in this process. The
        // wait for the first one's execution custody returns at its bound
        // and where the kernel's lock table cannot be read too, so its
        // return is no observed release. What is observed: the table names
        // the custody's holder while this composition is live (so it can
        // name this file here), and names none after the wait. The holder
        // is read as a held lock is: one reading can skip it.
        #[cfg(target_os = "linux")]
        assert_eq!(
            held_custody_named(&custody).await,
            Some(true),
            "the kernel's lock table names the live composition's execution custody: without \
             that, no release of it can be observed on this host"
        );
        let report = first.shutdown().await;
        // A teardown that did not settle fails the row here, not at a wait.
        custody_wait::teardown_settled(&report);
    }
    custody_wait::predecessor_custody_released(dir.path()).await;
    #[cfg(target_os = "linux")]
    match custody_wait::custody_holder_named(&custody) {
        Some(false) => {}
        Some(true) => panic!(
            "the teardown reported settled and its handles are dropped; the execution custody \
             is still held after the wait ran to its bound"
        ),
        None => panic!(
            "the kernel's lock table could not be read after the wait: no release of the \
             execution custody was observed"
        ),
    }
    let second = composition(
        dir.path(),
        mob_id,
        Some(everyone_drives_every_agent()),
        |builder| builder,
    )
    .await?;
    let app = second
        .build_console_json_router_with_policy(decisions(true, false), Arc::new(WithholdReplies));
    let frames = timeline(&app, &alice, Some("alpha-side"))
        .await
        .expect("Alice reads her side chat after the restart");
    let reply = frames
        .iter()
        .find(|frame| frame["kind"] == json!("private_reply"))
        .cloned()
        .unwrap_or_else(|| panic!("the side chat still holds the reply: {frames:#?}"));
    assert!(
        !carries_reply(&reply),
        "the new policy withholds the earlier reply in the thread: {reply:#}"
    );
    let items = attention(&app, &alice).await.expect("Alice's list");
    assert_eq!(items.len(), 1, "{items:#?}");
    assert!(
        !items.iter().any(carries_reply),
        "the attention list shows no more of the earlier reply than the thread: {items:#?}"
    );
    let _ = second.shutdown().await;
    Ok(())
}

/// A console whose payload policy hides private reply frames
/// (`frame_visible`) hides the reply in the person's thread and lists none
/// of the person's items: an item is decided by the reading console's
/// visibility as the reply's frame is. A console that keeps those frames
/// lists the item.
#[tokio::test]
async fn a_view_that_hides_reply_frames_hides_the_item() -> TestResult {
    let fixture = Fixture::enforced("replies-hidden-frames").await?;
    let hiding = fixture.router(decisions(true, false), Arc::new(HideReplies));
    let alice = alice();
    fork_side_chat(&fixture.app, &alice, "alpha", "alpha-side").await;
    let private = send(&fixture.app, Some(&alice), "alpha-side", "hidden-private").await;
    let shared = send(&fixture.app, Some(&alice), "alpha", "hidden-shared").await;
    let replies = fixture.replies();
    let in_thread = replies
        .deliver(&interaction_of(&private), "reply-1", REPLY_TEXT)
        .await;
    assert!(is_thread(&in_thread), "{in_thread:?}");
    let as_item = replies
        .deliver(&interaction_of(&shared), "reply-1", REPLY_TEXT)
        .await;
    assert!(is_attention(&as_item), "{as_item:?}");

    let frames = timeline(&hiding, &alice, Some("alpha-side"))
        .await
        .expect("Alice reads her side chat");
    assert!(
        !frames
            .iter()
            .any(|frame| frame["kind"] == json!("private_reply")),
        "the hiding console hides the reply in the thread: {frames:#?}"
    );
    let hidden = attention(&hiding, &alice).await;
    assert_eq!(
        hidden.as_ref().map(Vec::len),
        Ok(0),
        "the hiding console lists no item: {hidden:?}"
    );
    let kept = attention(&fixture.app, &alice).await;
    assert_eq!(
        kept.as_ref().map(Vec::len),
        Ok(1),
        "a console that keeps reply frames lists the item: {kept:?}"
    );
    fixture.stop().await;
    Ok(())
}

/// An attention item is listed only while its person may still view the
/// agent the reply came from, as that agent's own frames are: once the
/// access configuration no longer lets Alice view `alpha`, her item from it
/// is left out of her list. The item is kept: access granted again lists it
/// again.
#[tokio::test]
async fn an_item_is_listed_only_while_its_person_may_view_the_agent() -> TestResult {
    let mut fixture = Fixture::enforced("mu16-access-revoked").await?;
    let alice = alice();
    let sent = send(&fixture.app, Some(&alice), "alpha", "revoked-question").await;
    let receipt = fixture
        .replies()
        .deliver(&interaction_of(&sent), "reply-1", REPLY_TEXT)
        .await;
    assert!(is_attention(&receipt), "{receipt:?}");
    assert_eq!(
        attention(&fixture.app, &alice)
            .await
            .map(|items| items.len()),
        Ok(1),
        "Alice reads her item while she may view alpha"
    );

    fixture
        .owner
        .set_access_controller(no_one_drives_any_agent());
    let revoked = fixture.router(
        decisions(true, false),
        Arc::new(AllowAllConsoleVisibilityPolicy),
    );
    let frames = timeline(&revoked, &alice, Some("alpha")).await;
    assert!(
        !matches!(
            &frames,
            Ok(frames) if frames
                .iter()
                .any(|frame| frame["interaction_id"] == json!(interaction_of(&sent)))
        ),
        "Alice no longer reads alpha's frames: {frames:?}"
    );
    let items = attention(&revoked, &alice).await;
    assert_eq!(
        items.as_ref().map(Vec::len),
        Ok(0),
        "her item from alpha is left out of her list: {items:?}"
    );

    fixture
        .owner
        .set_access_controller(everyone_drives_every_agent());
    let granted = fixture.router(
        decisions(true, false),
        Arc::new(AllowAllConsoleVisibilityPolicy),
    );
    let items = attention(&granted, &alice).await;
    assert_eq!(
        items.as_ref().map(Vec::len),
        Ok(1),
        "access granted again lists the item again: {items:?}"
    );
    fixture.stop().await;
    Ok(())
}

/// An item follows its agent's current labels whichever read comes first:
/// once `alpha` is relabelled (as a respawn with new labels registers them)
/// into a class an access rule hides from everyone but root, Alice's list
/// leaves her item from it out, as her read of `alpha`'s timeline leaves out
/// the request, also when no other read refreshed the console's access
/// attributes from the roster since the relabel.
#[tokio::test]
async fn a_relabelled_agent_hides_its_item_without_a_prior_read() -> TestResult {
    let fixture = Fixture::new(
        "replies-relabelled",
        true,
        Some(no_one_views_secret_agents()),
    )
    .await?;
    let alice = alice();
    let sent = send(&fixture.app, Some(&alice), "alpha", "relabelled-question").await;
    let receipt = fixture
        .replies()
        .deliver(&interaction_of(&sent), "reply-1", REPLY_TEXT)
        .await;
    assert!(is_attention(&receipt), "{receipt:?}");
    let before = attention(&fixture.app, &alice).await;
    assert_eq!(
        before.as_ref().map(Vec::len),
        Ok(1),
        "Alice reads her item while she may view alpha: {before:?}"
    );

    fixture
        .owner
        .console_events()
        .register_identity_labels(
            fixture.owner.mob_runtime().handle().mob_id().as_str(),
            "alpha",
            "alpha",
            std::collections::BTreeMap::from([("tier".to_string(), "secret".to_string())]),
        )
        .await;

    // Her list is read first: no other read refreshed the access attributes
    // since the relabel.
    let first = attention(&fixture.app, &alice).await;
    let frames = timeline(&fixture.app, &alice, Some("alpha")).await;
    let after_timeline = attention(&fixture.app, &alice).await;
    assert!(
        !matches!(
            &frames,
            Ok(frames) if frames
                .iter()
                .any(|frame| frame["interaction_id"] == json!(interaction_of(&sent)))
        ),
        "Alice no longer reads alpha's request: {frames:?}"
    );
    assert_eq!(
        after_timeline.as_ref().map(Vec::len),
        Ok(0),
        "after her timeline read her list leaves the item out: {after_timeline:?}"
    );
    assert_eq!(
        first.as_ref().map(Vec::len),
        Ok(0),
        "her first read after the relabel leaves the item out too: {first:?}"
    );
    fixture.stop().await;
    Ok(())
}

/// One item this build cannot read (a later format, or a damaged document)
/// is left out of its person's list, and the rest of the list is still
/// read.
#[tokio::test]
async fn one_unreadable_item_keeps_the_rest_of_the_list() -> TestResult {
    let fixture = Fixture::enforced("mu16-unreadable").await?;
    let alice = alice();
    let alice_scope = caller_scope(&fixture.app, &alice).await;
    let sent = send(&fixture.app, Some(&alice), "alpha", "unreadable-question").await;
    let replies = fixture.replies();
    let later = replies
        .deliver(
            &interaction_of(&sent),
            "reply-later",
            "A later build's reply.",
        )
        .await;
    let Ok(ConsoleReplyReceipt {
        delivery: ConsoleReplyDelivery::Attention { item_id: later_id },
        ..
    }) = later
    else {
        panic!("the first reply is an item: {later:?}");
    };
    let readable = replies
        .deliver(&interaction_of(&sent), "reply-1", REPLY_TEXT)
        .await;
    assert!(is_attention(&readable), "{readable:?}");

    // A later build rewrites the first item in a format this one cannot
    // read: every attention document that names it.
    let store = fixture.owner.persistent_metadata();
    let later_format = json!({
        "v": 2,
        "addressee": alice_scope,
        "item": { "id": later_id, "created_at_ms": 1, "kind": "a_later_kind" },
    })
    .to_string();
    let mut rewritten = 0;
    for key in store
        .realm_document_keys("console-attention/")
        .await
        .map_err(|error| error.to_string())?
    {
        if key.contains(&later_id) {
            store
                .set_realm_document(&key, Some(&later_format))
                .await
                .map_err(|error| error.to_string())?;
            rewritten += 1;
        }
    }
    assert!(rewritten > 0, "the item's documents are rewritten");

    let read = console_rpc_as(
        &fixture.app,
        Some(&alice),
        "meta/console/attention",
        json!({}),
    )
    .await;
    assert!(
        read["error"].is_null(),
        "one unreadable item does not fail the list: {read:#}"
    );
    let items = read["result"]["items"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(items.len(), 1, "{read:#}");
    assert_eq!(
        items[0]["text"],
        json!(REPLY_TEXT),
        "the readable item is still listed: {read:#}"
    );
    fixture.stop().await;
    Ok(())
}

/// An item a later build wrote is left out of its person's list by its
/// version, also when its record still decodes in this build's shape: the
/// version says what the record means.
#[tokio::test]
async fn an_item_of_a_later_version_is_left_out_of_the_list() -> TestResult {
    let fixture = Fixture::enforced("replies-later-version").await?;
    let alice = alice();
    let sent = send(&fixture.app, Some(&alice), "alpha", "later-version").await;
    let replies = fixture.replies();
    let later = replies
        .deliver(
            &interaction_of(&sent),
            "reply-later",
            "A later build's reply.",
        )
        .await;
    let Ok(ConsoleReplyReceipt {
        delivery: ConsoleReplyDelivery::Attention { item_id: later_id },
        ..
    }) = later
    else {
        panic!("the first reply is an item: {later:?}");
    };
    let kept = replies
        .deliver(&interaction_of(&sent), "reply-1", REPLY_TEXT)
        .await;
    assert!(is_attention(&kept), "{kept:?}");

    // A later build writes the first item's record under its own version,
    // in this build's shape.
    let records: Vec<String> = attention_keys(&fixture, "/item/")
        .await
        .into_iter()
        .filter(|key| key.ends_with(later_id.as_str()))
        .collect();
    assert_eq!(records.len(), 1, "one record: {records:?}");
    let store = fixture.owner.persistent_metadata();
    let document = store
        .realm_document(&records[0])
        .await
        .map_err(|error| error.to_string())?
        .expect("the item's record");
    let mut record: Value = serde_json::from_str(&document)?;
    assert_eq!(record["v"], json!(1), "{record:#}");
    record["v"] = json!(2);
    store
        .set_realm_document(&records[0], Some(&record.to_string()))
        .await
        .map_err(|error| error.to_string())?;

    let items = attention(&fixture.app, &alice).await.expect("Alice's list");
    assert_eq!(items.len(), 1, "the later item is left out: {items:#?}");
    assert_eq!(
        items[0]["text"],
        json!(REPLY_TEXT),
        "the item of this build's version is still listed: {items:#?}"
    );
    fixture.stop().await;
    Ok(())
}

/// The attention list reads only the items not dismissed: once Alice
/// dismissed two of her three items, a read of her list reads the one left
/// and no dismissed one.
#[tokio::test]
async fn the_attention_list_reads_no_dismissed_item() -> TestResult {
    let store = Arc::new(CountingMetadataStore::default());
    let fixture = Fixture::build(
        "mu16-dismissed-reads",
        true,
        Some(everyone_drives_every_agent()),
        None,
        {
            let store = Arc::clone(&store);
            move |builder| builder.persistent_metadata(store)
        },
    )
    .await?;
    let alice = alice();
    let sent = send(&fixture.app, Some(&alice), "alpha", "dismissed-reads").await;
    let replies = fixture.replies();
    assert_eq!(
        replies.attention_retention(),
        Some(crate::runtime::RecordRetention::Process),
        "a metadata store kept in memory keeps the attention list for the process"
    );
    for reply in ["reply-1", "reply-2", "reply-3"] {
        let delivered = replies
            .deliver(
                &interaction_of(&sent),
                reply,
                &format!("{REPLY_TEXT} {reply}"),
            )
            .await;
        assert!(is_attention(&delivered), "{delivered:?}");
    }
    let items = attention(&fixture.app, &alice).await.expect("Alice's list");
    assert_eq!(items.len(), 3, "{items:#?}");
    for item in &items[1..] {
        let dismissed = console_rpc_as(
            &fixture.app,
            Some(&alice),
            "meta/console/attention/dismiss",
            json!({ "item_id": item["id"] }),
        )
        .await;
        assert_eq!(
            dismissed["result"]["dismissed"],
            json!(true),
            "{dismissed:#}"
        );
    }

    store.take_attention_reads();
    let items = attention(&fixture.app, &alice).await.expect("Alice's list");
    assert_eq!(items.len(), 1, "{items:#?}");
    assert_eq!(
        store.take_attention_reads(),
        1,
        "the read reads the one item not dismissed, and no dismissed one"
    );
    fixture.stop().await;
    Ok(())
}

/// A dismissal that stopped between the item's record and the removal of
/// its listing entry still keeps the item off the list, and dismissing it
/// again removes the entry.
#[tokio::test]
async fn a_stopped_dismissal_keeps_the_item_off_the_list() -> TestResult {
    let fixture = Fixture::enforced("replies-stopped-dismissal").await?;
    let alice = alice();
    let sent = send(&fixture.app, Some(&alice), "alpha", "stopped-dismissal").await;
    let delivered = fixture
        .replies()
        .deliver(&interaction_of(&sent), "reply-1", REPLY_TEXT)
        .await;
    assert!(is_attention(&delivered), "{delivered:?}");
    let items = attention(&fixture.app, &alice).await.expect("Alice's list");
    let item_id = items[0]["id"].as_str().expect("an item id").to_string();
    let live = attention_keys(&fixture, "/live/").await;
    assert_eq!(live.len(), 1, "one listing entry: {live:?}");
    let dismiss = || {
        console_rpc_as(
            &fixture.app,
            Some(&alice),
            "meta/console/attention/dismiss",
            json!({ "item_id": item_id }),
        )
    };
    let dismissed = dismiss().await;
    assert_eq!(
        dismissed["result"]["dismissed"],
        json!(true),
        "{dismissed:#}"
    );

    // The stop: the record says dismissed, and the listing entry is back.
    let store = fixture.owner.persistent_metadata();
    store
        .set_realm_document(&live[0], Some(r#"{"v":1}"#))
        .await
        .map_err(|error| error.to_string())?;
    let listed = attention(&fixture.app, &alice).await;
    assert_eq!(
        listed.as_ref().map(Vec::len),
        Ok(0),
        "a dismissed item stays off the list: {listed:?}"
    );
    let again = dismiss().await;
    assert_eq!(again["result"]["dismissed"], json!(true), "{again:#}");
    assert_eq!(
        store
            .realm_document(&live[0])
            .await
            .map_err(|error| error.to_string())?,
        None,
        "the second dismissal removes the entry"
    );
    fixture.stop().await;
    Ok(())
}

/// One attention read reads a bounded number of items however many its
/// person holds: at most twice the page (the newest not dismissed), and it
/// answers at most the page, newest first.
#[tokio::test]
async fn an_attention_read_is_bounded() -> TestResult {
    let store = Arc::new(CountingMetadataStore::default());
    let fixture = Fixture::build(
        "mu16-bounded-read",
        true,
        Some(everyone_drives_every_agent()),
        None,
        {
            let store = Arc::clone(&store);
            move |builder| builder.persistent_metadata(store)
        },
    )
    .await?;
    let alice = alice();
    let sent = send(&fixture.app, Some(&alice), "alpha", "bounded-read").await;
    let replies = fixture.replies();
    let held = 2 * CONSOLE_ATTENTION_PAGE + 10;
    for reply in 0..held {
        let delivered = replies
            .deliver(
                &interaction_of(&sent),
                &format!("reply-{reply}"),
                &format!("Reply {reply}."),
            )
            .await;
        assert!(is_attention(&delivered), "{delivered:?}");
    }

    store.take_attention_reads();
    let items = attention(&fixture.app, &alice).await.expect("Alice's list");
    let reads = store.take_attention_reads();
    assert_eq!(
        items.len(),
        CONSOLE_ATTENTION_PAGE,
        "the read answers a page"
    );
    assert!(
        reads <= 2 * CONSOLE_ATTENTION_PAGE,
        "the read reads at most twice the page, not all {held} items: {reads} reads"
    );
    let created: Vec<u64> = items
        .iter()
        .map(|item| item["created_at_ms"].as_u64().unwrap_or_default())
        .collect();
    assert!(
        created.windows(2).all(|pair| pair[0] >= pair[1]),
        "newest first: {created:?}"
    );
    fixture.stop().await;
    Ok(())
}

/// The read bound holds when the items are hidden: once Alice may no longer
/// view the agent all her items came from, one read of her list shows none
/// of them and still reads at most twice the page of records.
#[tokio::test]
async fn a_read_of_hidden_items_is_bounded() -> TestResult {
    let store = Arc::new(CountingMetadataStore::default());
    let mut fixture = Fixture::build(
        "replies-hidden-bound",
        true,
        Some(everyone_drives_every_agent()),
        None,
        {
            let store = Arc::clone(&store);
            move |builder| builder.persistent_metadata(store)
        },
    )
    .await?;
    let alice = alice();
    let sent = send(&fixture.app, Some(&alice), "alpha", "hidden-bound").await;
    let replies = fixture.replies();
    let held = 2 * CONSOLE_ATTENTION_PAGE + 10;
    for reply in 0..held {
        let delivered = replies
            .deliver(
                &interaction_of(&sent),
                &format!("reply-{reply}"),
                &format!("Reply {reply}."),
            )
            .await;
        assert!(is_attention(&delivered), "{delivered:?}");
    }
    fixture
        .owner
        .set_access_controller(no_one_drives_any_agent());
    let revoked = fixture.router(
        decisions(true, false),
        Arc::new(AllowAllConsoleVisibilityPolicy),
    );

    store.take_attention_reads();
    let items = attention(&revoked, &alice).await;
    let reads = store.take_attention_reads();
    assert_eq!(
        items.as_ref().map(Vec::len),
        Ok(0),
        "none of the hidden items is shown: {items:?}"
    );
    assert!(
        reads <= 2 * CONSOLE_ATTENTION_PAGE,
        "a read of hidden items reads at most twice the page, not all {held}: {reads} reads"
    );
    fixture.stop().await;
    Ok(())
}

/// A delivery reads its request's send record once, whether the reply goes
/// to the person's thread or to their attention list: the record is found
/// by a scan of the console log, which no index shortens.
#[tokio::test]
async fn a_delivery_reads_its_send_record_once() -> TestResult {
    let log = Arc::new(CountingConsoleLog::default());
    let fixture = Fixture::build(
        "mu16-one-lookup",
        true,
        Some(everyone_drives_every_agent()),
        None,
        {
            let log = Arc::clone(&log);
            move |builder| builder.with_console_log_store(log)
        },
    )
    .await?;
    let alice = alice();
    fork_side_chat(&fixture.app, &alice, "alpha", "alpha-side").await;
    let shared = send(&fixture.app, Some(&alice), "alpha", "lookup-shared").await;
    let private = send(&fixture.app, Some(&alice), "alpha-side", "lookup-private").await;
    let replies = fixture.replies();

    log.take_send_record_reads();
    let as_item = replies
        .deliver(&interaction_of(&shared), "reply-1", REPLY_TEXT)
        .await;
    assert!(is_attention(&as_item), "{as_item:?}");
    assert_eq!(
        log.take_send_record_reads(),
        1,
        "a delivery to the attention list reads the send record once"
    );
    let in_thread = replies
        .deliver(&interaction_of(&private), "reply-1", REPLY_TEXT)
        .await;
    assert!(is_thread(&in_thread), "{in_thread:?}");
    assert_eq!(
        log.take_send_record_reads(),
        1,
        "a delivery to the person's thread reads the send record once"
    );
    fixture.stop().await;
    Ok(())
}

/// A delivery that stopped between the item's record and its listing entry
/// has not delivered the item: the reply reads as not delivered and the
/// list shows nothing, and the next delivery of the same reply completes it
/// with the first receipt.
#[tokio::test]
async fn a_stopped_delivery_is_completed_by_the_next() -> TestResult {
    let fixture = Fixture::enforced("replies-stopped-delivery").await?;
    let alice = alice();
    let sent = send(&fixture.app, Some(&alice), "alpha", "stopped-delivery").await;
    let interaction = interaction_of(&sent);
    let replies = fixture.replies();
    let first = replies.deliver(&interaction, "reply-1", REPLY_TEXT).await;
    let Ok(first) = first else {
        panic!("the reply is delivered: {first:?}");
    };
    let ConsoleReplyDelivery::Attention { item_id } = &first.delivery else {
        panic!("the reply is an item: {first:?}");
    };
    // The stop: the item's record stays, its listing entry is gone.
    let live: Vec<String> = attention_keys(&fixture, "/live/")
        .await
        .into_iter()
        .filter(|key| key.ends_with(item_id.as_str()))
        .collect();
    assert_eq!(live.len(), 1, "one listing entry: {live:?}");
    fixture
        .owner
        .persistent_metadata()
        .set_realm_document(&live[0], None)
        .await
        .map_err(|error| error.to_string())?;

    assert_eq!(
        replies.delivered(&interaction, "reply-1").await,
        Ok(None),
        "the stopped delivery reads as not delivered"
    );
    let listed = attention(&fixture.app, &alice).await;
    assert_eq!(
        listed.as_ref().map(Vec::len),
        Ok(0),
        "the stopped delivery lists nothing: {listed:?}"
    );
    let again = replies.deliver(&interaction, "reply-1", REPLY_TEXT).await;
    assert_eq!(
        again,
        Ok(first.clone()),
        "the next delivery completes it with the first receipt"
    );
    let listed = attention(&fixture.app, &alice).await;
    assert_eq!(listed.as_ref().map(Vec::len), Ok(1), "{listed:?}");
    assert_eq!(
        replies.delivered(&interaction, "reply-1").await,
        Ok(Some(first)),
        "the completed delivery reads as delivered"
    );
    fixture.stop().await;
    Ok(())
}

/// A request whose sender names no person has no private reply route: a
/// service's send on a console with sign-in and an anonymous send on an open
/// console are refused `NoAddressee`, an interaction no send recorded is
/// `UnknownThread`, and the route says it cannot deliver either.
#[tokio::test]
async fn a_request_without_an_addressee_has_no_private_reply_route() -> TestResult {
    let fixture = Fixture::enforced("mu16-no-addressee").await?;
    let sent = send(&fixture.app, Some(&robot()), "alpha", "robot-question").await;
    let replies = fixture.replies();
    assert_eq!(
        replies.can_deliver(&interaction_of(&sent)).await,
        Ok(false),
        "a service's request has no private reply route"
    );
    assert_eq!(
        replies
            .deliver(&interaction_of(&sent), "reply-1", REPLY_TEXT)
            .await,
        Err(ConsoleReplyError::NoAddressee),
        "a reply to a service's request is refused"
    );
    assert_eq!(
        replies
            .deliver(
                "00000000-0000-5000-8000-000000000000",
                "reply-1",
                REPLY_TEXT
            )
            .await,
        Err(ConsoleReplyError::UnknownThread),
        "a reply to an interaction no send recorded is refused"
    );
    fixture.stop().await;

    let open = Fixture::new("mu16-no-addressee-open", false, None).await?;
    let anonymous = send(&open.app, None, "alpha", "anonymous-question").await;
    let replies = open.replies();
    assert_eq!(
        replies.can_deliver(&interaction_of(&anonymous)).await,
        Ok(false)
    );
    assert_eq!(
        replies
            .deliver(&interaction_of(&anonymous), "reply-1", REPLY_TEXT)
            .await,
        Err(ConsoleReplyError::NoAddressee),
        "a reply to an open console's anonymous request is refused"
    );
    open.stop().await;
    Ok(())
}

/// Only the addressee dismisses an attention item: Bob's dismiss of Alice's
/// item dismisses nothing, Alice's hides it from her list, and the reply
/// stays delivered.
#[tokio::test]
async fn only_the_addressee_dismisses_an_attention_item() -> TestResult {
    let fixture = Fixture::enforced("mu16-dismiss").await?;
    let (alice, bob) = (alice(), bob());
    let sent = send(&fixture.app, Some(&alice), "alpha", "dismiss-question").await;
    let replies = fixture.replies();
    let delivered = replies
        .deliver(&interaction_of(&sent), "reply-1", REPLY_TEXT)
        .await;
    assert!(delivered.is_ok(), "the reply is delivered: {delivered:?}");
    let items = attention(&fixture.app, &alice)
        .await
        .expect("Alice's attention list");
    let item_id = items
        .first()
        .and_then(|item| item["id"].as_str())
        .unwrap_or_else(|| panic!("Alice holds the item: {items:#?}"))
        .to_string();

    let by_bob = console_rpc_as(
        &fixture.app,
        Some(&bob),
        "meta/console/attention/dismiss",
        json!({ "item_id": item_id }),
    )
    .await;
    assert_eq!(
        by_bob["result"],
        json!({ "item_id": item_id, "dismissed": false }),
        "Bob dismisses none of Alice's items: {by_bob:#}"
    );
    assert_eq!(
        attention(&fixture.app, &alice)
            .await
            .map(|items| items.len()),
        Ok(1),
        "Alice still holds it"
    );
    let by_alice = console_rpc_as(
        &fixture.app,
        Some(&alice),
        "meta/console/attention/dismiss",
        json!({ "item_id": item_id }),
    )
    .await;
    assert_eq!(
        by_alice["result"],
        json!({ "item_id": item_id, "dismissed": true }),
        "{by_alice:#}"
    );
    assert_eq!(
        attention(&fixture.app, &alice)
            .await
            .map(|items| items.len()),
        Ok(0),
        "a dismissed item is no longer listed"
    );
    assert!(
        matches!(
            replies.delivered(&interaction_of(&sent), "reply-1").await,
            Ok(Some(_))
        ),
        "the reply stays delivered"
    );
    fixture.stop().await;
    Ok(())
}

/// No param names whose attention items are read, and a dismissal made for
/// another caller is refused: Bob passes Alice's caller scope, principal or
/// agent under every plausible name and reads nothing of hers, and Alice's
/// dismissal that carries Bob's caller scope is refused (`caller_changed`),
/// her item still listed.
#[tokio::test]
async fn no_param_reads_or_dismisses_another_persons_items() -> TestResult {
    let fixture = Fixture::enforced("mu16-params").await?;
    let (alice, bob) = (alice(), bob());
    let alice_scope = caller_scope(&fixture.app, &alice).await;
    let bob_scope = caller_scope(&fixture.app, &bob).await;
    let sent = send(&fixture.app, Some(&alice), "alpha", "params-question").await;
    let delivered = fixture
        .replies()
        .deliver(&interaction_of(&sent), "reply-1", REPLY_TEXT)
        .await;
    assert!(is_attention(&delivered), "{delivered:?}");
    for params in [
        json!({ "addressee": alice_scope }),
        json!({ "caller_scope": alice_scope }),
        json!({ "expected_caller_scope": alice_scope }),
        json!({ "private_owner_key": alice_scope }),
        json!({ "principal": ALICE }),
        json!({ "identity": "alpha" }),
    ] {
        let read = console_rpc_as(
            &fixture.app,
            Some(&bob),
            "meta/console/attention",
            params.clone(),
        )
        .await;
        assert!(
            !carries_reply(&read),
            "Bob reads none of Alice's items with {params}: {read:#}"
        );
    }
    let items = attention(&fixture.app, &alice).await.expect("Alice's list");
    let item_id = items[0]["id"].as_str().expect("an item id").to_string();
    let refused = console_rpc_as(
        &fixture.app,
        Some(&alice),
        "meta/console/attention/dismiss",
        json!({ "item_id": item_id, "expected_caller_scope": bob_scope }),
    )
    .await;
    assert_eq!(
        refused["error"]["code"],
        json!(-32056),
        "a dismissal made for another caller is refused: {refused:#}"
    );
    assert_eq!(
        attention(&fixture.app, &alice)
            .await
            .map(|items| items.len()),
        Ok(1),
        "Alice still holds the item"
    );
    fixture.stop().await;
    Ok(())
}

/// A read-only console lists the attention read without the dismissal, and
/// refuses a dismissal (`-32010`), the item still listed.
#[tokio::test]
async fn a_read_only_console_refuses_a_dismissal() -> TestResult {
    let fixture = Fixture::enforced("mu16-read-only").await?;
    let read_only = fixture.router(
        decisions(true, true),
        Arc::new(AllowAllConsoleVisibilityPolicy),
    );
    let alice = alice();
    let sent = send(&fixture.app, Some(&alice), "alpha", "read-only-question").await;
    let delivered = fixture
        .replies()
        .deliver(&interaction_of(&sent), "reply-1", REPLY_TEXT)
        .await;
    assert!(is_attention(&delivered), "{delivered:?}");
    let capabilities =
        console_rpc_as(&read_only, Some(&alice), "meta/capabilities", json!({})).await;
    let methods = capabilities["result"]["methods"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        methods.contains(&json!("meta/console/attention")),
        "{methods:?}"
    );
    assert!(
        !methods.contains(&json!("meta/console/attention/dismiss")),
        "{methods:?}"
    );
    let items = attention(&read_only, &alice).await.expect("Alice's list");
    let item_id = items[0]["id"].as_str().expect("an item id").to_string();
    let refused = console_rpc_as(
        &read_only,
        Some(&alice),
        "meta/console/attention/dismiss",
        json!({ "item_id": item_id }),
    )
    .await;
    assert_eq!(refused["error"]["code"], json!(-32010), "{refused:#}");
    assert_eq!(
        attention(&fixture.app, &alice)
            .await
            .map(|items| items.len()),
        Ok(1),
        "the item is still listed"
    );
    fixture.stop().await;
    Ok(())
}

/// A reply to a request made in a private side chat that is gone when the
/// reply comes becomes the person's attention item, and no one else's.
#[tokio::test]
async fn a_reply_to_a_retired_side_chat_becomes_an_item() -> TestResult {
    let fixture = Fixture::enforced("mu16-thread-gone").await?;
    let (alice, bob) = (alice(), bob());
    fork_side_chat(&fixture.app, &alice, "alpha", "alpha-side").await;
    let sent = send(&fixture.app, Some(&alice), "alpha-side", "gone-question").await;
    let retired = console_rpc_as(
        &fixture.app,
        Some(&alice),
        "meta/retire",
        json!({ "identity": "alpha-side" }),
    )
    .await;
    assert!(retired["error"].is_null(), "{retired:#}");
    let gone = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let member = fixture
                .owner
                .mob_runtime()
                .handle()
                .get_member(&meerkat_mob::ids::AgentIdentity::from("alpha-side"))
                .await
                .expect("roster read");
            if member.is_none() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(gone.is_ok(), "the side chat leaves the roster");
    let receipt = fixture
        .replies()
        .deliver(&interaction_of(&sent), "reply-1", REPLY_TEXT)
        .await;
    assert!(
        is_attention(&receipt),
        "the reply to a request in a side chat that is gone is an item: {receipt:?}"
    );
    assert_eq!(
        attention(&fixture.app, &alice)
            .await
            .map(|items| items.len()),
        Ok(1)
    );
    assert_eq!(
        attention(&fixture.app, &bob).await.map(|items| items.len()),
        Ok(0)
    );
    fixture.stop().await;
    Ok(())
}

/// A reply appended to a person's private thread reaches that person's
/// timeline stream and no other person's.
#[tokio::test]
async fn a_person_thread_reply_streams_to_its_person_only() -> TestResult {
    let fixture = Fixture::enforced("mu16-thread-stream").await?;
    let (alice, bob) = (alice(), bob());
    fork_side_chat(&fixture.app, &alice, "alpha", "alpha-side").await;
    let sent = send(&fixture.app, Some(&alice), "alpha-side", "stream-question").await;
    let mut bob_stream = TimelineStream::open(&fixture.app, &bob).await;
    // Alice's stream is scoped to her side chat: a global stream may miss
    // the first live frame of an identity its read model has not listed yet.
    let mut alice_stream = TimelineStream::open_at(
        &fixture.app,
        &alice,
        "/console/timeline/stream?identity=alpha-side",
    )
    .await;
    let receipt = fixture
        .replies()
        .deliver(&interaction_of(&sent), "reply-1", REPLY_TEXT)
        .await;
    assert!(is_thread(&receipt), "{receipt:?}");
    let alice_events = alice_stream.events_for(Duration::from_secs(3)).await;
    let bob_events = bob_stream.events_for(Duration::from_secs(3)).await;
    assert!(
        alice_events.iter().any(|event| event.contains(REPLY_TEXT)),
        "Alice's stream carries her reply: {alice_events:?}"
    );
    assert!(
        !bob_events.iter().any(|event| event.contains(REPLY_TEXT)),
        "Bob's stream carries no reply: {bob_events:?}"
    );
    fixture.stop().await;
    Ok(())
}

/// The reply's frame carries the request frame's captured member context and
/// answers the request frame.
#[tokio::test]
async fn a_thread_reply_frame_carries_the_request_context() -> TestResult {
    let fixture = Fixture::enforced("mu16-thread-context").await?;
    let alice = alice();
    fork_side_chat(&fixture.app, &alice, "alpha", "alpha-side").await;
    let sent = send(&fixture.app, Some(&alice), "alpha-side", "context-question").await;
    let receipt = fixture
        .replies()
        .deliver(&interaction_of(&sent), "reply-1", REPLY_TEXT)
        .await;
    assert!(is_thread(&receipt), "{receipt:?}");
    let store = fixture.owner.console_log_store();
    let request = store
        .send_frame_by_interaction(&interaction_of(&sent))
        .await
        .map_err(|error| error.to_string())?
        .expect("the send record");
    let page = store
        .query_frames(ConsoleTimelineQuery {
            identity: Some("alpha-side".to_string()),
            limit: 500,
            ..ConsoleTimelineQuery::default()
        })
        .await
        .map_err(|error| error.to_string())?;
    let reply = page
        .frames
        .iter()
        .find(|frame| frame.kind == "private_reply")
        .expect("the reply frame");
    assert!(request.source.member_provenance.is_some());
    assert_eq!(
        reply.source.member_provenance, request.source.member_provenance,
        "the reply carries the request's captured member context"
    );
    assert_eq!(
        reply.caused_by_frame_id.as_deref(),
        Some(request.id.as_str())
    );
    fixture.stop().await;
    Ok(())
}

/// A candidate launch refuses a dismissal, which writes the metadata store
/// the authoritative launch reads, and still answers the list.
#[test]
fn a_candidate_launch_refuses_an_attention_dismissal() {
    let refused = crate::rpc::CANDIDATE_LAUNCH_REFUSED_METHODS;
    assert!(refused.contains(&crate::rpc::CONSOLE_ATTENTION_DISMISS_METHOD));
    assert!(!refused.contains(&crate::rpc::CONSOLE_ATTENTION_METHOD));
}

/// The console gateway's composition (the profile `meta_gateway` runs) of the
/// mob `mob_id`, keeping its metadata and its console log in the state
/// directory `dir` as a persistent `meta_gateway` launch keeps them (its
/// mob and sessions stay in memory), with the agent `alpha` seeded, and the
/// console its router serves under sign-in.
async fn console_gateway_profile(
    dir: &std::path::Path,
    mob_id: &str,
) -> Result<(Arc<UnifiedRuntime>, Router), BoxError> {
    let layout =
        crate::storage_layout::MetaStorageLayout::with_injected_roots(dir.to_path_buf(), None);
    let metadata: Arc<dyn PersistentMetadataStore> = Arc::new(
        crate::runtime::SqliteMetadataStore::open(layout.metadata_db()?.path)?,
    );
    let console_log = Arc::new(crate::console_aggregator::SqliteConsoleLogStore::open(
        layout.console_db()?.path,
    )?);
    let sessions = dir.join("sessions");
    std::fs::create_dir_all(&sessions)?;
    let service: Arc<dyn meerkat_mob::MobSessionService> =
        Arc::new(meerkat::build_ephemeral_service(
            meerkat::AgentFactory::new(&sessions),
            meerkat::Config::default(),
            4,
        ));
    let definition =
        meerkat_mob::MobDefinition::from_toml(&format!("[mob]\nid = \"{mob_id}\"\n{PROFILES}"))?;
    let spec = crate::mob_handle_runtime::MobBootstrapSpec::new(
        definition,
        meerkat_mob::MobStorage::in_memory(),
        service,
    )
    .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
        allow_ephemeral_sessions: true,
        notify_orchestrator_on_resume: true,
        default_llm_client: Some(Arc::new(meerkat_client::TestClient::default())),
    });
    let plan = crate::gateway_composition::GatewayRuntimeBootstrapPlan::console_http(
        spec,
        crate::types::MetaConfig {
            modules: Vec::new(),
            discovery: crate::types::DiscoverySpec {
                namespace: mob_id.to_string(),
                modules: Vec::new(),
            },
            pre_spawn: Vec::new(),
        },
        Duration::from_secs(10),
    )
    .with_persistent_metadata(metadata);
    let mut composition = crate::gateway_composition::GatewayComposition::prepare(
        crate::gateway_composition::GatewayCompatibilityProfile::ConsoleHttp,
        plan,
    )
    .bootstrap()
    .await?;
    composition.runtime_mut().set_console_log_store(console_log);
    composition
        .runtime_mut()
        .activate_without_identity_context()
        .await?;
    let owner = composition.into_shared_runtime();
    seeded_member(owner.mob_runtime(), "worker", "alpha", &[]).await?;
    let app = owner.build_console_json_router_with_policy(
        decisions(true, false),
        Arc::new(AllowAllConsoleVisibilityPolicy),
    );
    Ok((owner, app))
}

/// The console gateway's composition over a state directory's metadata store
/// and console log keeps a person's request across restarts: after a
/// restart the request is known, its reply is delivered once (the same
/// reply again answers the first delivery's receipt), as an item of the
/// person's attention list, and the list still holds the item after the next
/// restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_console_gateway_profile_keeps_requests_and_replies_across_restarts() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mob_id = format!("console-profile-durable-{}", uuid::Uuid::new_v4().simple());
    let alice = alice();
    let interaction = {
        let (owner, app) = console_gateway_profile(dir.path(), &mob_id).await?;
        let sent = send(&app, Some(&alice), "alpha", "profile-request").await;
        let _ = owner.shutdown().await;
        interaction_of(&sent)
    };

    let delivered = {
        let (owner, app) = console_gateway_profile(dir.path(), &mob_id).await?;
        let replies = owner.console_replies().expect("replies");
        let delivered = replies.deliver(&interaction, "reply-1", REPLY_TEXT).await;
        assert!(
            is_attention(&delivered),
            "the request made before the restart is known after it, and its reply is an item \
             of the person's list: {delivered:?}"
        );
        assert_eq!(
            replies.deliver(&interaction, "reply-1", REPLY_TEXT).await,
            delivered,
            "the same reply again answers the first delivery's receipt"
        );
        let items = attention(&app, &alice).await.expect("Alice's list");
        assert!(
            items.len() == 1 && carries_reply(&items[0]),
            "Alice's list holds the reply: {items:#?}"
        );
        let _ = owner.shutdown().await;
        delivered
    };

    let (owner, app) = console_gateway_profile(dir.path(), &mob_id).await?;
    let items = attention(&app, &alice).await.expect("Alice's list");
    assert!(
        items.len() == 1 && carries_reply(&items[0]),
        "the list still holds the item after a restart: {items:#?}"
    );
    assert_eq!(
        owner
            .console_replies()
            .expect("replies")
            .deliver(&interaction, "reply-1", REPLY_TEXT)
            .await,
        delivered,
        "the reply stays delivered once across a restart"
    );
    let _ = owner.shutdown().await;
    Ok(())
}

mod alert_rows {
    //! The alerts a member raises to a person (`crate::ask_user::alerts`),
    //! at the Console's door: the read `meta/gating/alerts` and the alert
    //! branch of `meta/gating/decide`. An alert is held as the member's own
    //! tool host holds one; the rows judge what the door answers and what
    //! the decision then records.

    use meerkat_core::approval::decision::{DecisionId, DecisionPhase, StoredDecision};

    use super::*;
    use crate::ask_user::alerts::{alert_user_notice_key, hold_alert_for_tests, open_alerts};
    use crate::ask_user::{
        EndedPrivateMemberQuestionSets, QuestionSetAsker, question_set_asker, question_set_askers,
    };
    use crate::durable_decisions::RuntimeDecisions;
    use crate::private_owners::{EndedPrivateMember, PrivateMemberEndFollower};

    const ALERTS: &str = "meta/gating/alerts";
    const QUESTIONS: &str = "meta/gating/questions";
    const DECIDE: &str = "meta/gating/decide";

    /// What the alert says. No frame of a send or a turn carries it.
    const ALERT_TEXT: &str = "The nightly export failed twice (alert marker 51c9).";

    /// An id of a decision's shape that no decision has.
    const NO_SUCH_ALERT: &str =
        "decision:0000000000000000000000000000000000000000000000000000000000000000";

    /// Alice may do everything to every agent; Alice and Bob may both read
    /// and decide the gating lists. So Bob is signed in, holds the gating
    /// rights and sees no agent: the outsider of the rows. Root is the
    /// admin.
    fn only_alice_sees_the_agents() -> AccessController {
        access_of_the_rows(false)
    }

    /// The same people, and Bob may also read every decision and administer
    /// them (`decisions.view`, `decisions.admin`). He still sees no agent:
    /// what a read of decisions keeps from him, it keeps by the raising
    /// member alone.
    fn bob_administers_decisions_and_sees_no_agent() -> AccessController {
        access_of_the_rows(true)
    }

    fn access_of_the_rows(bob_administers_decisions: bool) -> AccessController {
        let mut rules = vec![
            AccessRule {
                id: "alice-drives-every-agent".to_string(),
                subjects: vec![ALICE.to_string()],
                actions: vec!["agent.*".to_string()],
                agents: vec!["*".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "alice-and-bob-read-and-decide-gating".to_string(),
                subjects: vec![ALICE.to_string(), BOB.to_string()],
                actions: vec!["gating.view".to_string(), "gating.decide".to_string()],
                ..AccessRule::default()
            },
        ];
        if bob_administers_decisions {
            rules.push(AccessRule {
                id: "bob-administers-decisions".to_string(),
                subjects: vec![BOB.to_string()],
                actions: vec!["decisions.view".to_string(), "decisions.admin".to_string()],
                ..AccessRule::default()
            });
        }
        AccessController::new(crate::access::AccessControlConfig {
            enabled: true,
            admins: vec![ROOT.to_string()],
            rules,
            ..crate::access::AccessControlConfig::default()
        })
        .expect("access controller")
    }

    /// The console of the rows, and the durable decisions its members'
    /// alerts are held in: the runtime's own, in the slot its members'
    /// tools and its doors read. The fixture's launch has no roster, so the
    /// rows fill the slot themselves, as a launch with one fills it; the
    /// doors read the slot's decisions and nothing else of it.
    async fn console(mob_id: &str) -> Result<(Fixture, RuntimeDecisions), BoxError> {
        console_under(mob_id, only_alice_sees_the_agents()).await
    }

    /// [`console`] under the access configuration `access`.
    async fn console_under(
        mob_id: &str,
        access: AccessController,
    ) -> Result<(Fixture, RuntimeDecisions), BoxError> {
        let fixture = Fixture::new(mob_id, true, Some(access)).await?;
        let slot = fixture.owner.ask_user_slot();
        if slot.decisions().is_none() {
            slot.fill(crate::ask_user::AskUserSurface::new(
                fixture.owner.durable_decisions().clone(),
                crate::console_schedules::ConsoleScheduleDoorSlot::default().served(),
                mob_id,
            ));
        }
        let decisions = slot
            .decisions()
            .ok_or("the slot holds the runtime's durable decisions")?;
        if !decisions.is_available() {
            return Err("the runtime keeps durable decisions".into());
        }
        Ok((fixture, decisions))
    }

    /// The alert `alpha` raises in the call `call`, as its tool's host
    /// holds it.
    fn raise(decisions: &RuntimeDecisions, mob_id: &str, call: &str) -> StoredDecision {
        hold_alert_for_tests(decisions, mob_id, "alpha", ALERT_TEXT, call)
            .unwrap_or_else(|error| panic!("the alert is held: {error}"))
    }

    fn stored(decisions: &RuntimeDecisions, alert: &StoredDecision) -> StoredDecision {
        decisions
            .owner()
            .get(&alert.decision_id)
            .unwrap_or_else(|error| panic!("the alert's decision is read: {error}"))
    }

    /// The door's params that acknowledge `alert` as it was presented.
    fn acknowledge(alert: &StoredDecision) -> Value {
        json!({
            "pending_id": alert.decision_id.as_str(),
            "decision": "approve",
            "presented_digest": alert.descriptor.subject_digest.to_string(),
        })
    }

    /// One request at the Console's door as the holder of `bearer`. Shortly
    /// after a start the door answers a caller who is no administrator that
    /// it cannot say yet whose a gating entry is (`-32052`, retryable): the
    /// rows ask again until it can.
    async fn rpc(app: &Router, bearer: &str, method: &str, params: Value) -> Value {
        for _ in 0..100 {
            let answer = console_rpc_as(app, Some(bearer), method, params.clone()).await;
            if answer["error"]["code"] != json!(-32052) {
                return answer;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        console_rpc_as(app, Some(bearer), method, params).await
    }

    /// An open alert is listed to a person who may see the member that
    /// raised it, with these members and no other, under the id the tool
    /// answered; the question read does not hold it; the selector of every
    /// mob changes nothing.
    #[tokio::test]
    async fn an_alert_is_listed_to_who_may_see_its_raiser_and_is_no_question_set() -> TestResult {
        let (fixture, decisions) = console("w5-alert-listed").await?;
        let alert = raise(&decisions, "w5-alert-listed", "call-1");
        let alice = alice();
        let list = rpc(&fixture.app, &alice, ALERTS, json!({})).await;
        assert_eq!(
            list["result"],
            json!({ "alerts": [{
                "pending_id": alert.decision_id.as_str(),
                "origin": { "identity": "alpha" },
                "text": ALERT_TEXT,
                "created_at_ms": alert.descriptor.created_at_ms,
                "deadline_at_ms": alert.descriptor.deadline_at_ms,
                "subject_digest": alert.descriptor.subject_digest.to_string(),
            }] }),
            "{list:#}"
        );
        let waits_ms = alert
            .descriptor
            .deadline_at_ms
            .saturating_sub(alert.descriptor.created_at_ms);
        assert!(
            (3_590_000..=3_610_000).contains(&waits_ms),
            "the deadline is the call's timeout after the hold: {waits_ms} ms"
        );
        let every_mob = rpc(&fixture.app, &alice, ALERTS, json!({ "mobs": "*" })).await;
        assert_eq!(every_mob["result"], list["result"], "{every_mob:#}");
        let questions = rpc(&fixture.app, &alice, QUESTIONS, json!({})).await;
        assert_eq!(
            questions["result"],
            json!({ "question_sets": [] }),
            "an alert is no question set: {questions:#}"
        );
        fixture.stop().await;
        Ok(())
    }

    /// A signed-in person who holds the gating rights and may not see the
    /// raising member reads an empty list, with no count; its
    /// acknowledgement is answered byte for byte as that of an id nobody
    /// holds, and changes nothing.
    #[tokio::test]
    async fn an_outsider_reads_no_alert_and_its_decide_is_an_id_nobody_holds() -> TestResult {
        let (fixture, decisions) = console("w5-alert-outsider").await?;
        let alert = raise(&decisions, "w5-alert-outsider", "call-1");
        let (alice, bob) = (alice(), bob());
        let list = rpc(&fixture.app, &bob, ALERTS, json!({})).await;
        assert_eq!(list["result"], json!({ "alerts": [] }), "{list:#}");
        let tried = rpc(&fixture.app, &bob, DECIDE, acknowledge(&alert)).await;
        let mut of_none = acknowledge(&alert);
        of_none["pending_id"] = json!(NO_SUCH_ALERT);
        let tried_of_none = rpc(&fixture.app, &bob, DECIDE, of_none).await;
        assert_eq!(
            tried["error"],
            json!({ "code": -32602, "message": "gating decision failed" }),
            "{tried:#}"
        );
        assert_eq!(
            tried
                .to_string()
                .replace(alert.decision_id.as_str(), NO_SUCH_ALERT),
            tried_of_none.to_string(),
            "the outsider cannot tell the alert from an id nobody holds"
        );
        assert_eq!(
            stored(&decisions, &alert).state.phase,
            DecisionPhase::Open,
            "the outsider's request decided nothing"
        );
        let still = rpc(&fixture.app, &alice, ALERTS, json!({})).await;
        assert_eq!(
            still["result"]["alerts"].as_array().map(Vec::len),
            Some(1),
            "{still:#}"
        );
        fixture.stop().await;
        Ok(())
    }

    /// An alert takes one decision. A reject, its alias, an escalation, a
    /// request with answers, one without the digest and one that names an
    /// approver are invalid params, and none decides anything.
    #[tokio::test]
    async fn an_alert_takes_no_decision_but_its_acknowledgement() -> TestResult {
        let (fixture, decisions) = console("w5-alert-refusals").await?;
        let alert = raise(&decisions, "w5-alert-refusals", "call-1");
        let alice = alice();
        let with = |change: &dyn Fn(&mut Value)| {
            let mut params = acknowledge(&alert);
            change(&mut params);
            params
        };
        for (what, params) in [
            (
                "reject",
                with(&|params: &mut Value| params["decision"] = json!("reject")),
            ),
            (
                "deny",
                with(&|params: &mut Value| params["decision"] = json!("deny")),
            ),
            (
                "escalate",
                with(&|params: &mut Value| params["decision"] = json!("escalate")),
            ),
            (
                "answers",
                with(&|params: &mut Value| params["answers"] = json!([])),
            ),
            (
                "no digest",
                with(&|params: &mut Value| {
                    params
                        .as_object_mut()
                        .expect("an object")
                        .remove("presented_digest");
                }),
            ),
            (
                "an approver",
                with(&|params: &mut Value| params["approver_id"] = json!("alert_user")),
            ),
        ] {
            let refused = rpc(&fixture.app, &alice, DECIDE, params).await;
            assert_eq!(
                refused["error"]["code"],
                json!(-32602),
                "{what}: {refused:#}"
            );
            assert_eq!(
                stored(&decisions, &alert).state.phase,
                DecisionPhase::Open,
                "{what} decided nothing"
            );
        }
        // The digest of something else is the decision's own refusal, typed.
        let other = raise(&decisions, "w5-alert-refusals", "call-2");
        let mut changed = acknowledge(&alert);
        changed["presented_digest"] = json!(format!("sha256:{}", "0".repeat(64)));
        let refused = rpc(&fixture.app, &alice, DECIDE, changed).await;
        assert_eq!(refused["error"]["code"], json!(-32602), "{refused:#}");
        assert_eq!(
            refused["error"]["data"]["decision_refusal"]["kind"],
            json!("subject_changed"),
            "{refused:#}"
        );
        assert_eq!(
            open_alerts(&decisions).map(|alerts| alerts.len()).ok(),
            Some(2),
            "both alerts are still open ({})",
            other.decision_id
        );
        fixture.stop().await;
        Ok(())
    }

    /// The acknowledgement of a person who may see the raising member is
    /// answered with the alert's id, the kind's own token, the outcome and
    /// its time, and nothing of who gave it. The alert is then no longer
    /// listed, a second acknowledgement is the decision's own refusal, and
    /// the decision records the person's own act: an approval without an
    /// answer, on the Console, with what was presented.
    #[tokio::test]
    async fn an_acknowledgement_is_the_persons_own_act_and_is_answered_with_its_time() -> TestResult
    {
        let (fixture, decisions) = console("w5-alert-acknowledged").await?;
        let alert = raise(&decisions, "w5-alert-acknowledged", "call-1");
        let alice = alice();
        let acknowledged = rpc(&fixture.app, &alice, DECIDE, acknowledge(&alert)).await;
        let decided_at_ms = acknowledged["result"]["decided_at_ms"].clone();
        assert!(decided_at_ms.is_u64(), "{acknowledged:#}");
        assert_eq!(
            acknowledged["result"],
            json!({
                "pending_id": alert.decision_id.as_str(),
                "kind": "alert",
                "outcome": "acknowledged",
                "decided_at_ms": decided_at_ms,
            }),
            "{acknowledged:#}"
        );
        let after = rpc(&fixture.app, &alice, ALERTS, json!({})).await;
        assert_eq!(after["result"], json!({ "alerts": [] }), "{after:#}");
        let again = rpc(&fixture.app, &alice, DECIDE, acknowledge(&alert)).await;
        assert_eq!(
            again["error"]["data"]["decision_refusal"]["kind"],
            json!("not_open"),
            "{again:#}"
        );
        let row = stored(&decisions, &alert);
        assert_ne!(row.state.phase, DecisionPhase::Open, "the alert is decided");
        assert_eq!(
            row.state.decided_at_ms,
            decided_at_ms.as_u64(),
            "the door answers the decision's own time"
        );
        let evidence = serde_json::to_value(
            &row.outcome
                .as_ref()
                .expect("a decided alert has an outcome")
                .evidence,
        )?;
        assert_eq!(evidence["kind"], json!("human"), "{evidence:#}");
        assert_eq!(evidence["approve"], json!(true), "{evidence:#}");
        assert_eq!(evidence["ingress"], json!("console"), "{evidence:#}");
        assert_eq!(
            evidence["assurance"],
            json!("person_authenticated"),
            "{evidence:#}"
        );
        assert!(
            evidence.get("answer").is_none(),
            "an acknowledgement carries no answer: {evidence:#}"
        );
        assert_eq!(
            evidence["presented_digest"],
            json!(alert.descriptor.subject_digest.to_string()),
            "{evidence:#}"
        );
        assert!(
            evidence["presentation"].is_object(),
            "the route states what was presented: {evidence:#}"
        );
        fixture.stop().await;
        Ok(())
    }

    /// A caller who is no person reads the alerts it may see and
    /// acknowledges none.
    #[tokio::test]
    async fn a_caller_who_is_no_person_acknowledges_no_alert() -> TestResult {
        let (fixture, decisions) = console("w5-alert-service").await?;
        let alert = raise(&decisions, "w5-alert-service", "call-1");
        let by_root = rpc(&fixture.app, &root(), DECIDE, acknowledge(&alert)).await;
        assert!(
            by_root["result"].is_object(),
            "the admin, a person, acknowledges: {by_root:#}"
        );
        let other = raise(&decisions, "w5-alert-service", "call-2");
        let by_robot = rpc(&fixture.app, &robot(), DECIDE, acknowledge(&other)).await;
        assert!(by_robot["result"].is_null(), "{by_robot:#}");
        assert_eq!(
            stored(&decisions, &other).state.phase,
            DecisionPhase::Open,
            "a service decided nothing: {by_robot:#}"
        );
        fixture.stop().await;
        Ok(())
    }

    /// A read of decisions judges an alert by the member that raised it, as
    /// it judges a question set by its asker, and the names with gating
    /// records hold that member. At the door the reader is one who may read
    /// and administer every decision and sees no agent: what he is not
    /// shown, he is not shown for the raising member's sake alone.
    #[tokio::test]
    async fn an_alert_is_its_raising_members_for_every_read_of_decisions() -> TestResult {
        let (fixture, decisions) = console_under(
            "w5-alert-asker",
            bob_administers_decisions_and_sees_no_agent(),
        )
        .await?;
        let alert = raise(&decisions, "w5-alert-asker", "call-1");
        assert_eq!(
            question_set_asker(&stored(&decisions, &alert)),
            QuestionSetAsker::Asker("alpha".to_owned()),
            "the decision reads hide an alert from who may not see its raiser"
        );
        assert_eq!(
            question_set_askers(&decisions)
                .map_err(|error| error.to_string())?
                .into_iter()
                .collect::<Vec<_>>(),
            ["alpha".to_owned()]
        );
        let listed = |answer: &Value| answer.to_string().contains(alert.decision_id.as_str());
        let page = json!({ "phase": "open", "limit": 50 });
        let get = |decision_id: &str| json!({ "decision_id": decision_id });
        // Bob reads decisions (his list is answered, with no error) and may
        // not see alpha: the list holds neither the alert's id nor its text.
        let by_bob = rpc(&fixture.app, &bob(), "meta/decisions/list", page.clone()).await;
        assert!(by_bob["error"].is_null(), "{by_bob:#}");
        assert!(by_bob["result"].is_object(), "{by_bob:#}");
        assert!(!listed(&by_bob), "{by_bob:#}");
        assert!(!by_bob.to_string().contains("51c9"), "{by_bob:#}");
        // His get of the alert's id answers as his get of an id no decision
        // has, member for member.
        let hidden = rpc(
            &fixture.app,
            &bob(),
            "meta/decisions/get",
            get(alert.decision_id.as_str()),
        )
        .await;
        let absent = rpc(
            &fixture.app,
            &bob(),
            "meta/decisions/get",
            get(NO_SUCH_ALERT),
        )
        .await;
        assert!(hidden["result"].is_null(), "{hidden:#}");
        assert!(hidden["error"].is_object(), "{hidden:#}");
        assert_eq!(hidden["error"], absent["error"], "{hidden:#}");
        assert!(!hidden.to_string().contains("51c9"), "{hidden:#}");
        // Root, the admin, is shown the alert's decision by both reads.
        let by_root = rpc(&fixture.app, &root(), "meta/decisions/list", page).await;
        assert!(listed(&by_root), "{by_root:#}");
        let whole = rpc(
            &fixture.app,
            &root(),
            "meta/decisions/get",
            get(alert.decision_id.as_str()),
        )
        .await;
        assert!(whole["error"].is_null(), "{whole:#}");
        assert!(listed(&whole), "{whole:#}");
        fixture.stop().await;
        Ok(())
    }

    /// The stdio host reads every open alert and acknowledges one as the
    /// host: `approver_id` is required as for every decide, a reject is
    /// refused, and the acknowledgement is recorded as the host's, device
    /// trusted, on the ingress `host`. Whom the host vouched for stays in
    /// the decision's evidence.
    #[tokio::test]
    async fn the_stdio_host_reads_every_alert_and_acknowledges_naming_its_approver() -> TestResult {
        use crate::rpc::alert_methods::{
            gating_alerts_response, gating_decide_alert, gating_decide_names_alert,
        };
        let (fixture, decisions) = console("w5-alert-stdio").await?;
        let alert = raise(&decisions, "w5-alert-stdio", "call-1");
        let slot = fixture.owner.ask_user_slot();
        let answer = |response| serde_json::to_value(response).expect("a JSON-RPC answer");

        let none = answer(gating_alerts_response(None, &json!({}), json!(1)));
        assert_eq!(none["result"], json!({ "alerts": [] }), "{none:#}");
        let listed = answer(gating_alerts_response(
            Some(&decisions),
            &json!({}),
            json!(2),
        ));
        assert_eq!(
            listed["result"]["alerts"],
            json!([{
                "pending_id": alert.decision_id.as_str(),
                "origin": { "identity": "alpha" },
                "text": ALERT_TEXT,
                "created_at_ms": alert.descriptor.created_at_ms,
                "deadline_at_ms": alert.descriptor.deadline_at_ms,
                "subject_digest": alert.descriptor.subject_digest.to_string(),
            }]),
            "{listed:#}"
        );

        let mut named = acknowledge(&alert);
        named["approver_id"] = json!("on-call");
        assert!(gating_decide_names_alert(slot, &named));
        let mut of_none = named.clone();
        of_none["pending_id"] = json!(NO_SUCH_ALERT);
        assert!(!gating_decide_names_alert(slot, &of_none));

        // Without the approver, and as a reject: refused, nothing decided.
        let mut reject = named.clone();
        reject["decision"] = json!("reject");
        for (what, params) in [("no approver", acknowledge(&alert)), ("reject", reject)] {
            let refused = answer(gating_decide_alert(slot, &params, json!(3)));
            assert!(refused["error"].is_object(), "{what}: {refused:#}");
            assert_eq!(
                stored(&decisions, &alert).state.phase,
                DecisionPhase::Open,
                "{what} decided nothing"
            );
        }

        let acknowledged = answer(gating_decide_alert(slot, &named, json!(4)));
        let decided_at_ms = acknowledged["result"]["decided_at_ms"].clone();
        assert_eq!(
            acknowledged["result"],
            json!({
                "pending_id": alert.decision_id.as_str(),
                "kind": "alert",
                "outcome": "acknowledged",
                "decided_at_ms": decided_at_ms,
            }),
            "{acknowledged:#}"
        );
        assert!(
            !acknowledged.to_string().contains("on-call"),
            "the answer names no approver: {acknowledged:#}"
        );
        let row = stored(&decisions, &alert);
        let evidence = serde_json::to_value(
            &row.outcome
                .as_ref()
                .expect("a decided alert has an outcome")
                .evidence,
        )?;
        assert_eq!(evidence["ingress"], json!("host"), "{evidence:#}");
        assert_eq!(
            evidence["assurance"],
            json!("device_trusted"),
            "{evidence:#}"
        );
        assert_eq!(evidence["approve"], json!(true), "{evidence:#}");
        assert!(evidence.get("answer").is_none(), "{evidence:#}");
        assert!(
            evidence["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("on-call")),
            "whom the host vouched for is kept with the evidence: {evidence:#}"
        );
        let after = answer(gating_alerts_response(
            Some(&decisions),
            &json!({}),
            json!(5),
        ));
        assert_eq!(after["result"], json!({ "alerts": [] }), "{after:#}");
        fixture.stop().await;
        Ok(())
    }

    /// When the member that raised an alert, private to a person, ends, its
    /// open alerts are withdrawn through the decision's own lifecycle, with
    /// its open question sets; another member's alert stays.
    #[tokio::test]
    async fn an_ended_private_members_open_alerts_are_withdrawn() -> TestResult {
        let (fixture, decisions) = console("w5-alert-withdrawn").await?;
        let alert = raise(&decisions, "w5-alert-withdrawn", "call-1");
        let of_another = hold_alert_for_tests(
            &decisions,
            "w5-alert-withdrawn",
            "beta",
            ALERT_TEXT,
            "call-1",
        )
        .map_err(|error| error.to_string())?;
        let follower = EndedPrivateMemberQuestionSets::over(fixture.owner.ask_user_slot());
        follower
            .member_ended(&EndedPrivateMember {
                mob_id: "w5-alert-withdrawn".to_owned(),
                member: "alpha".to_owned(),
                session: None,
                ended_at: chrono::Utc::now() + chrono::Duration::seconds(1),
            })
            .await;
        assert_eq!(
            stored(&decisions, &alert).state.phase,
            DecisionPhase::Withdrawn,
            "the ended member's alert is withdrawn"
        );
        assert_eq!(
            stored(&decisions, &of_another).state.phase,
            DecisionPhase::Open,
            "another member's alert stays open"
        );
        let open: Vec<DecisionId> = open_alerts(&decisions)
            .map_err(|error| error.to_string())?
            .iter()
            .map(|alert| alert.decision_id().clone())
            .collect();
        assert_eq!(open, std::slice::from_ref(&of_another.decision_id));
        // The notice of the withdrawn alert is its own, keyed by its id.
        assert_eq!(
            alert_user_notice_key(alert.decision_id.as_str()),
            format!("alert-user:{}", alert.decision_id)
        );
        fixture.stop().await;
        Ok(())
    }
}
