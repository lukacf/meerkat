//! Meta-side sidecar table for mob- and run-level labels.
//!
//! Member-level labels are owned by `meerkat-mob` (they flow through
//! `SpawnMemberSpec.with_labels()` and out via `MobMemberListEntry.labels`).
//! Mob-level and run-level labels — for associating an external context like
//! `repo`, `branch`, `customer`, `deployment`, or `environment` with a mob or
//! a flow run — have nowhere to live in the upstream model. This module owns
//! that side table.
//!
//! For v1 the table is in-memory only. Persistence behind `MobStorage` is a
//! future enhancement; restarts wipe the labels. The table is keyed by
//! [`MetadataScope`] so the same surface can serve mobs and runs uniformly.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use rusqlite::Connection;
use serde_json::Value;
use tokio::sync::RwLock;

mod approval_rows;
#[doc(hidden)]
pub use approval_rows::ApprovalRowWriter;

/// Scope of a label set.
///
/// Mob scope holds labels keyed by `mob_id`; run scope holds labels keyed by
/// `(mob_id, run_id)`. The mob id is part of the run scope so two mobs with
/// overlapping run identifiers stay isolated.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MetadataScope {
    Mob(String),
    Run(String, String),
}

impl MetadataScope {
    /// Return the mob id this scope belongs to.
    pub fn mob_id(&self) -> &str {
        match self {
            Self::Mob(mob) => mob,
            Self::Run(mob, _) => mob,
        }
    }

    /// Return the run id, if this scope is run-scoped.
    pub fn run_id(&self) -> Option<&str> {
        match self {
            Self::Mob(_) => None,
            Self::Run(_, run) => Some(run),
        }
    }
}

/// In-memory label table keyed by [`MetadataScope`].
///
/// Operations replace label sets wholesale (no merge). Callers wanting
/// merge semantics should read first, mutate the map, then write it back.
#[derive(Debug, Clone, Default)]
pub struct RuntimeMetadataTable {
    inner: Arc<RwLock<BTreeMap<MetadataScope, BTreeMap<String, String>>>>,
}

impl RuntimeMetadataTable {
    /// Create an empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace the label set for `scope`. An empty `labels` map clears
    /// the entry.
    pub async fn set_labels(&self, scope: MetadataScope, labels: BTreeMap<String, String>) {
        let mut guard = self.inner.write().await;
        if labels.is_empty() {
            guard.remove(&scope);
        } else {
            guard.insert(scope, labels);
        }
    }

    /// Return the label set for `scope`, or an empty map if none is set.
    pub async fn get_labels(&self, scope: &MetadataScope) -> BTreeMap<String, String> {
        let guard = self.inner.read().await;
        guard.get(scope).cloned().unwrap_or_default()
    }

    /// Remove the label set for `scope`. Returns the previous value if any.
    pub async fn delete_labels(&self, scope: &MetadataScope) -> Option<BTreeMap<String, String>> {
        let mut guard = self.inner.write().await;
        guard.remove(scope)
    }

    /// Return all label sets associated with a mob — both the mob-scoped
    /// entry (if any) and every run-scoped entry whose mob id matches.
    pub async fn list_labels_for_mob(
        &self,
        mob_id: &str,
    ) -> Vec<(MetadataScope, BTreeMap<String, String>)> {
        let guard = self.inner.read().await;
        guard
            .iter()
            .filter(|(scope, _)| scope.mob_id() == mob_id)
            .map(|(scope, labels)| (scope.clone(), labels.clone()))
            .collect()
    }

    /// Remove every label set kept under the mob `mob_id`: the mob's own
    /// and those of its runs. Returns how many sets went. A host calls it
    /// where it releases what it keeps under a mob's id, so a mob created
    /// under the id of an earlier mob answers none of that mob's labels
    /// and carries none on its events.
    pub async fn release_mob(&self, mob_id: &str) -> usize {
        let mut guard = self.inner.write().await;
        let before = guard.len();
        guard.retain(|scope, _| scope.mob_id() != mob_id);
        before - guard.len()
    }
}

/// Parse a JSON `labels` field as a string→string map.
///
/// Accepts a missing field, `null`, or an empty object — all yield an empty
/// map. Anything else must deserialize cleanly or returns a human-readable
/// error string suitable for a JSON-RPC `Invalid params` reply.
pub fn parse_labels_param(value: Option<&Value>) -> Result<BTreeMap<String, String>, String> {
    match value {
        None | Some(Value::Null) => Ok(BTreeMap::new()),
        Some(v) => serde_json::from_value::<BTreeMap<String, String>>(v.clone())
            .map_err(|err| format!("labels must be a map of string to string: {err}")),
    }
}

/// Render a label map as a JSON object suitable for the wire format.
pub fn labels_to_json_value(labels: &BTreeMap<String, String>) -> Value {
    let mut map = serde_json::Map::with_capacity(labels.len());
    for (k, v) in labels {
        map.insert(k.clone(), Value::String(v.clone()));
    }
    Value::Object(map)
}

/// Outcome of dispatching a label RPC against a [`RuntimeMetadataTable`].
///
/// Both transports (the unified-runtime JSON-RPC and the HTTP-console JSON-RPC)
/// project this into their own response envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LabelRpcResult {
    /// `set` / `delete`: returns `{"accepted": true}`.
    Accepted,
    /// `get`: returns `{"labels": {...}}`.
    Labels(BTreeMap<String, String>),
    /// Validation error — `Invalid params: <message>`.
    InvalidParams(String),
}

/// Dispatch one mob/run label method through the transport-neutral domain.
///
/// HTTP and stdio deliberately keep their own access checks, notification
/// behavior, error-message decoration, and JSON envelope serialization. This
/// function is the single authority for the six methods' scope selection,
/// parameter validation, and metadata mutation. `None` means `method` does
/// not belong to the labels domain and must be handled by the caller's normal
/// method-not-found path.
pub async fn dispatch_label_method(
    table: &RuntimeMetadataTable,
    mob_id: &str,
    method: &str,
    params: &Value,
) -> Option<LabelRpcResult> {
    let scope = match method {
        "meta/mob_labels/set" | "meta/mob_labels/get" | "meta/mob_labels/delete" => {
            MetadataScope::Mob(mob_id.to_string())
        }
        "meta/run_labels/set" | "meta/run_labels/get" | "meta/run_labels/delete" => {
            match parse_run_id_param(params) {
                Ok(run_id) => MetadataScope::Run(mob_id.to_string(), run_id.to_string()),
                Err(message) => return Some(LabelRpcResult::InvalidParams(message)),
            }
        }
        _ => return None,
    };

    let outcome = match method {
        "meta/mob_labels/set" | "meta/run_labels/set" => {
            dispatch_labels_set(table, scope, params).await
        }
        "meta/mob_labels/get" | "meta/run_labels/get" => dispatch_labels_get(table, scope).await,
        "meta/mob_labels/delete" | "meta/run_labels/delete" => {
            dispatch_labels_delete(table, scope).await
        }
        _ => return None,
    };
    Some(outcome)
}

/// Replace the label set for `scope`, parsing `labels` from RPC params.
pub async fn dispatch_labels_set(
    table: &RuntimeMetadataTable,
    scope: MetadataScope,
    params: &Value,
) -> LabelRpcResult {
    match parse_labels_param(params.get("labels")) {
        Ok(labels) => {
            table.set_labels(scope, labels).await;
            LabelRpcResult::Accepted
        }
        Err(message) => LabelRpcResult::InvalidParams(message),
    }
}

/// Read the label set for `scope`.
pub async fn dispatch_labels_get(
    table: &RuntimeMetadataTable,
    scope: MetadataScope,
) -> LabelRpcResult {
    LabelRpcResult::Labels(table.get_labels(&scope).await)
}

/// Remove the label set for `scope`.
pub async fn dispatch_labels_delete(
    table: &RuntimeMetadataTable,
    scope: MetadataScope,
) -> LabelRpcResult {
    let _ = table.delete_labels(&scope).await;
    LabelRpcResult::Accepted
}

/// Pull a non-empty `run_id` string from RPC params.
pub fn parse_run_id_param(params: &Value) -> Result<&str, String> {
    match params.get("run_id").and_then(Value::as_str) {
        Some(s) if !s.is_empty() => Ok(s),
        _ => Err("run_id required".to_string()),
    }
}

// ---------------------------------------------------------------------------
// Persistent metadata adapter
// ---------------------------------------------------------------------------
//
// Distinct from the in-memory `RuntimeMetadataTable` above. The label sidecar
// resets on restart (acceptable — labels are app-injected runtime metadata).
// The structural-events subscription cursor must survive restart so a
// restarted gateway resumes from where it left off rather than dropping
// events emitted between processes. This adapter owns that durable state.

/// Errors raised by [`PersistentMetadataStore`] implementations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetadataStoreError {
    /// Underlying I/O or storage failure (sqlite open, schema, query, ...).
    Io(String),
    /// A persisted value couldn't be parsed back into the typed shape — the
    /// store was probably written by a future meta version.
    Decode(String),
}

impl std::fmt::Display for MetadataStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "metadata store io: {msg}"),
            Self::Decode(msg) => write!(f, "metadata store decode: {msg}"),
        }
    }
}

impl std::error::Error for MetadataStoreError {}

/// What a metadata store did with the records of a destroyed mob
/// ([`PersistentMetadataStore::release_mob_records`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MobRecordsRelease {
    /// No record is kept under the mob's id any more; `records` of them
    /// were removed by this call.
    Released { records: u64 },
    /// The store removed nothing: it has no release, and whatever it kept
    /// under the mob's id is still there.
    NotReleased,
}

/// How long records are kept: for the life of the process, or across
/// restarts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RecordRetention {
    /// For the life of the process: the records end with it.
    Process,
    /// Across restarts: the records are kept in durable storage.
    Durable,
}

/// One spawned member's durable idle-retirement opt-in.
///
/// A member seated in the primary mob is idle-retired only when its spawning
/// call opted it in (a `fork_off` child always is). The opt-in has to outlive
/// the process: after a restart the restored child is swept again only if its
/// opt-in is restored with it.
///
/// The opt-in belongs to one member instance, identified by the bridge
/// session it ran when the opt-in was recorded. A member id can be reused
/// after its member is retired; the sweep honours the record only while the
/// member seated under the id still runs `session_id`, and drops it
/// otherwise.
///
/// `recorded_at` orders the opt-in against mob events (a reset or destroy
/// releases only opt-ins recorded before it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberIdleRetireOverrideRecord {
    pub mob_id: String,
    pub member_id: String,
    pub session_id: meerkat_core::types::SessionId,
    pub policy: crate::mob_handle_runtime::DelegateIdleRetireOverride,
    pub recorded_at: chrono::DateTime<chrono::Utc>,
}

/// Stored value of a member idle-retirement row (the key carries the member
/// id, the row's `mob_id` column the mob). Rows written before `recorded_at`
/// existed decode as recorded at the epoch.
#[derive(serde::Serialize, serde::Deserialize)]
struct StoredMemberIdleRetireOverride {
    session_id: meerkat_core::types::SessionId,
    policy: crate::mob_handle_runtime::DelegateIdleRetireOverride,
    #[serde(default)]
    recorded_at: chrono::DateTime<chrono::Utc>,
}

/// The one field a delete matches on, decoded from any version's row.
#[derive(serde::Deserialize)]
struct StoredMemberIdleRetireSession {
    session_id: meerkat_core::types::SessionId,
}

impl StoredMemberIdleRetireOverride {
    fn encode(record: &MemberIdleRetireOverrideRecord) -> Result<String, MetadataStoreError> {
        serde_json::to_string(&Self {
            session_id: record.session_id.clone(),
            policy: record.policy,
            recorded_at: record.recorded_at,
        })
        .map_err(|err| MetadataStoreError::Io(format!("encode idle-retire opt-in: {err}")))
    }
}

/// The visible tools of an identity's member as of its last build, which
/// `meta/identity/resolved_tools` answers for a member Core holds Dormant
/// without materializing it. `meta/identity/warm` answers a member inside a
/// run with the record the process that is asked remembers writing, never
/// with one it reads from the store. Written from Core's report
/// of each build, and from the member's live tools by a warm that finds the
/// member idle and by the publication of a held build's tools, before that
/// publication releases the build's hold; a read never refreshes it. Kept in
/// Meta's own record placements, which a rollback to an earlier Meta
/// ignores: rows of the `meta_metadata` table (key
/// `identity_tools/<identity>`) and, on a host store realm, a Meta document
/// (`tools/...`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IdentityToolRecord {
    pub mob_id: String,
    pub identity: String,
    /// The session the recorded build ran on.
    pub session_id: meerkat_core::types::SessionId,
    /// The built session's visible tool names, sorted.
    pub tools: Vec<String>,
    /// How many times the store recorded the identity's tools, this time
    /// included: it increases with every record written. It counts record
    /// writes only, and is not the identity's generation that status and
    /// inspect report. A record stored before the field's rename reads its
    /// `generation`.
    #[serde(alias = "generation")]
    pub record_revision: u64,
    /// When this record was written, in Unix milliseconds.
    pub published_at_ms: u64,
}

/// A fresh life (`reset`, `delete_identity`) Meta asked Core to start for an
/// identity, recorded before Core is asked and removed once Core answers.
/// A record that survives a restart names a rotation whose steps a crash
/// interrupted, which Core finishes from its own record; the record stays
/// written for a rollback, whose roster pass drives the rotation to its end
/// or settles it. Kept in the same placements as [`IdentityToolRecord`] (key
/// `identity_rotation/<identity>`; host store document `rotation/...`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IdentityRotationIntent {
    pub mob_id: String,
    pub identity: String,
    /// The verb that asked for the fresh life: `reset` or `delete_identity`.
    pub verb: String,
    /// The generation of Core's binding of the identity when the rotation
    /// was asked; `None` when Core held none.
    pub from_generation: Option<u64>,
    /// When the rotation was asked, in Unix milliseconds.
    pub recorded_at_ms: u64,
}

/// A compaction floor that a maintenance rebuild (`meta/compact_member`) is
/// about to put on an identity's seat, recorded before Core is asked for the
/// step that seats the member with it, and removed once no seat of the
/// identity carries the floor. A record that a restart finds names a floor
/// that may still be on the seat: the identity runtime reads the records
/// once per process, before its first delivery or compaction call, and owes
/// the removal of each. Where Core's journal holds no seat of the member
/// after `asked_after`, the step never reached Core and the record is
/// dropped with nothing owed. The record is written by hand and reconciled
/// against Core's journal, as a lifecycle effect intent is. Kept in the same
/// placements as [`IdentityToolRecord`] (key `compaction_floor/<identity>`;
/// host store document `floor/...`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct CompactionFloorRecord {
    pub mob_id: String,
    /// The incarnation of the mob the step runs in (see
    /// [`LifecycleProjectionCursor::incarnation`]); `None` when the runtime
    /// that wrote the record did not know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incarnation: Option<String>,
    pub identity: String,
    /// The generation of the incarnation the floor's step ends: the seat
    /// with the floor is its successor's. `None` when Core held none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    /// The session the member is seated on, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<meerkat_core::types::SessionId>,
    /// The floor, in tokens.
    pub floor: std::num::NonZeroU64,
    /// The compaction operation that asked for the floor.
    pub operation_id: String,
    /// The cursor of the head of Core's member lifecycle journal, read
    /// before Core was asked for the step. `None` when it did not read: the
    /// removal is then owed whatever the journal holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_after: Option<u64>,
    /// When the record was written, in Unix milliseconds.
    pub recorded_at_ms: u64,
}

impl CompactionFloorRecord {
    /// The record of `floor`, which `operation_id` is about to put on
    /// `identity`'s seat in `mob_id`.
    pub fn new(
        mob_id: impl Into<String>,
        identity: impl Into<String>,
        floor: std::num::NonZeroU64,
        operation_id: impl Into<String>,
        recorded_at_ms: u64,
    ) -> Self {
        Self {
            mob_id: mob_id.into(),
            incarnation: None,
            identity: identity.into(),
            generation: None,
            session_id: None,
            floor,
            operation_id: operation_id.into(),
            asked_after: None,
            recorded_at_ms,
        }
    }

    /// The record, with the incarnation of the mob its step runs in.
    #[must_use]
    pub fn with_incarnation(mut self, incarnation: Option<String>) -> Self {
        self.incarnation = incarnation;
        self
    }

    /// The record, with the member's seat before the step: the generation
    /// of the incarnation the step ends and the session it is seated on.
    #[must_use]
    pub fn with_seat(
        mut self,
        generation: Option<u64>,
        session_id: Option<meerkat_core::types::SessionId>,
    ) -> Self {
        self.generation = generation;
        self.session_id = session_id;
        self
    }

    /// The record, with the head of Core's journal its step read before
    /// Core was asked (`asked_after`).
    #[must_use]
    pub fn with_asked_after(mut self, asked_after: Option<u64>) -> Self {
        self.asked_after = asked_after;
        self
    }
}

/// Where an identity runtime's lifecycle projection stands in its mob's
/// journal: every lifecycle side effect of the journal's events up to
/// `cursor` ran (the host's retirement hook, the distillation of a retired
/// session, the exit interview, `after_create`), except those of the events
/// `backlog` names, which a process stopped before their side effects ran
/// still owes. Written only after the side effects of the events it covers
/// ran, so a process that stops between the two runs them again at its next
/// start. Kept in the same placements as [`IdentityToolRecord`] (key
/// `lifecycle_projection/cursor`; host store document `lifecycle/...`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct LifecycleProjectionCursor {
    pub mob_id: String,
    /// The incarnation of the mob whose journal the cursor reads. A mob
    /// destroyed and created again under the same id starts a new journal,
    /// whose cursors start again, so a cursor of another incarnation names
    /// nothing in it.
    pub incarnation: String,
    /// The journal cursor of the last event whose side effects ran, apart
    /// from those `backlog` still owes.
    pub cursor: u64,
    /// The ranges of events before `cursor` whose side effects a stopped
    /// process still owed when this process started, in journal order: they
    /// run in the background, and each range goes once they ran.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub backlog: Vec<LifecycleProjectionBacklog>,
    /// The intents of the retirements whose side effects ran, which may not
    /// be removed yet: the next start removes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncleared: Vec<LifecycleIntentKey>,
    /// When the cursor was written, in Unix milliseconds.
    pub recorded_at_ms: u64,
}

impl LifecycleProjectionCursor {
    /// A cursor at `cursor` of `mob_id`'s journal in the mob incarnation
    /// `incarnation`, with nothing owed before it.
    pub fn new(
        mob_id: impl Into<String>,
        incarnation: impl Into<String>,
        cursor: u64,
        recorded_at_ms: u64,
    ) -> Self {
        Self {
            mob_id: mob_id.into(),
            incarnation: incarnation.into(),
            cursor,
            backlog: Vec::new(),
            uncleared: Vec::new(),
            recorded_at_ms,
        }
    }
}

/// The events of a mob's journal after `after`, up to `until`, whose
/// lifecycle side effects a stopped process still owed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct LifecycleProjectionBacklog {
    pub after: u64,
    pub until: u64,
}

impl LifecycleProjectionBacklog {
    pub fn new(after: u64, until: u64) -> Self {
        Self { after, until }
    }

    /// How many journal events the range still covers.
    pub fn events(&self) -> u64 {
        self.until.saturating_sub(self.after)
    }
}

/// The key of a lifecycle effect intent: the identity, the generation of
/// the incarnation its step ends or follows, and which of that
/// incarnation's two intents it is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct LifecycleIntentKey {
    pub identity: String,
    pub generation: u64,
    #[serde(default)]
    pub slot: LifecycleIntentSlot,
}

impl LifecycleIntentKey {
    /// The key of the intent of the step that ends `identity`'s incarnation
    /// `generation`.
    pub fn new(identity: impl Into<String>, generation: u64) -> Self {
        Self {
            identity: identity.into(),
            generation,
            slot: LifecycleIntentSlot::End,
        }
    }

    /// The key of the intent of a reset or a delete that seats `identity`'s
    /// fresh life after its incarnation `generation`, which Core had
    /// already retired.
    pub fn fresh_life_after(identity: impl Into<String>, generation: u64) -> Self {
        Self {
            identity: identity.into(),
            generation,
            slot: LifecycleIntentSlot::FreshLifeAfter,
        }
    }
}

/// Which of an incarnation's two lifecycle effect intents a key names. The
/// two are kept apart, so consuming one never removes the other.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LifecycleIntentSlot {
    /// The intent of the step that ends the incarnation, read at its
    /// retirement.
    #[default]
    End,
    /// The intent of a reset or a delete that seats the identity's fresh
    /// life after the incarnation, which Core had already retired, read at
    /// that fresh life's seat.
    FreshLifeAfter,
}

/// What one lifecycle step a Meta verb asks Core for owes beyond what Core's
/// journal records of it. Core journals that the step happened; this names
/// the verb that asked for it, since a reset and a delete are the same
/// rotation to Core, and the roster's unlisting the same retirement as any
/// other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LifecycleEffectVerb {
    /// The roster no longer lists the identity: Core retires its member.
    Unlisted,
    /// A reset: Core rotates the identity onto a fresh session.
    Reset,
    /// A delete: Core rotates the identity onto a fresh session, and the
    /// identity's memory continuity ends with the session it leaves.
    Delete,
    /// A role move: Core rotates the identity onto a fresh session under the
    /// role the roster now names, since its session has nothing to carry
    /// over (it lives in memory only, or no wake created it).
    RoleMove,
    /// A replacement on the identity's own session (a reload, a respawn, a
    /// compaction owner's rebuild): Core ends the member's incarnation and
    /// the identity is seated on the same session. It owes no side effect.
    Reload,
}

/// The side effects a Meta verb owes for one lifecycle step it asks Core
/// for, recorded before Core is asked. The identity runtime's lifecycle
/// projection reads it when it reaches the end of `generation` in Core's
/// journal (or, for a fresh life after an incarnation Core had already
/// retired, that fresh life's seat), and removes it once that step's side
/// effects ran. Kept in the same placements as [`IdentityToolRecord`] (key
/// `lifecycle_intent/<generation>/<identity>`, or
/// `lifecycle_intent/<generation>.after/<identity>` for a fresh life's;
/// host store document `effect/...`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct LifecycleEffectIntent {
    pub mob_id: String,
    /// The incarnation of the mob the step runs in (see
    /// [`LifecycleProjectionCursor::incarnation`]).
    pub incarnation: String,
    pub identity: String,
    /// The generation of the incarnation the step ends.
    pub generation: u64,
    pub verb: LifecycleEffectVerb,
    /// The session of the incarnation the step ends, when it has one.
    pub session_id: Option<meerkat_core::types::SessionId>,
    /// When the step was asked, in Unix milliseconds. The exit interview the
    /// step queues is keyed by it, so a replay of the step queues it once.
    pub recorded_at_ms: u64,
    /// The cursor of the head of Core's member lifecycle journal, read
    /// before Core was asked for the step: a fact of the identity's member
    /// that Core journaled after it is the step's (or another step's of the
    /// same member), so a step that failed tells from the journal, after the
    /// head it read, whether any of it reached Core. A rotation's intent (a
    /// reset's, a delete's, a role move's) that replaced an earlier
    /// rotation's intent for the same incarnation, in the same incarnation
    /// of the mob, keeps the earlier, smaller head: Core may finish the
    /// earlier rotation for the later step without journaling a new start.
    /// `None` for an intent recorded without it (by an earlier build, or
    /// when the head did not read): a step that failed then keeps its
    /// intent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_after: Option<u64>,
    /// Core had retired the incarnation `generation` before the step was
    /// asked: the step (a reset, a delete) seats the identity's fresh life
    /// after it, and Core journals that seat as a fresh life after
    /// `generation`. The projection reads the intent at that seat, not at
    /// the incarnation's retirement, and runs the verb's memory side effects
    /// on `session_id`, with no retirement hook. Such an intent has a key
    /// of its own ([`LifecycleIntentSlot::FreshLifeAfter`]), apart from
    /// the intent of the step that ended the incarnation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub predecessor_retired: bool,
}

impl LifecycleEffectIntent {
    /// The intent of `verb` for `identity`'s incarnation `generation` (on
    /// `session_id`) in `mob_id`'s incarnation `incarnation`.
    pub fn new(
        mob_id: impl Into<String>,
        incarnation: impl Into<String>,
        identity: impl Into<String>,
        generation: u64,
        verb: LifecycleEffectVerb,
        session_id: Option<meerkat_core::types::SessionId>,
        recorded_at_ms: u64,
    ) -> Self {
        Self {
            mob_id: mob_id.into(),
            incarnation: incarnation.into(),
            identity: identity.into(),
            generation,
            verb,
            session_id,
            recorded_at_ms,
            asked_after: None,
            predecessor_retired: false,
        }
    }

    /// The intent, with the head of Core's journal its step read before
    /// Core was asked (`asked_after`).
    #[must_use]
    pub fn with_asked_after(mut self, asked_after: Option<u64>) -> Self {
        self.asked_after = asked_after;
        self
    }

    /// The intent, for a step whose incarnation Core had already retired
    /// before it was asked (`predecessor_retired`).
    #[must_use]
    pub fn with_predecessor_retired(mut self, predecessor_retired: bool) -> Self {
        self.predecessor_retired = predecessor_retired;
        self
    }

    /// The intent's key: the fresh life's slot for a step whose
    /// incarnation Core had already retired.
    pub fn key(&self) -> LifecycleIntentKey {
        if self.predecessor_retired {
            LifecycleIntentKey::fresh_life_after(self.identity.clone(), self.generation)
        } else {
            LifecycleIntentKey::new(self.identity.clone(), self.generation)
        }
    }
}

/// A lifecycle side effect the identity runtime's projection could not run.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LifecycleEffectKind {
    /// The customizer's `after_create` for a seat.
    AfterCreate,
    /// The host's retirement hook for an incarnation Core ended.
    RetirementHook,
    /// The queueing of a retired identity's exit interview.
    ExitInterview,
    /// The distillation of a retired session.
    Distillation,
    /// The harvest of the compactions a retired session holds: the batch
    /// the step's settle answered, then a fallback read of the session's
    /// memory. Its record is removed once the fallback harvested them.
    CompactionHarvest,
    /// Reclaiming an abandoned session's semantic-memory rows.
    SessionScopeDrop,
}

impl LifecycleEffectKind {
    /// The side effect's wire name: `after_create`, `retirement_hook`,
    /// `exit_interview`, `distillation`, `compaction_harvest` or `session_scope_drop`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AfterCreate => "after_create",
            Self::RetirementHook => "retirement_hook",
            Self::ExitInterview => "exit_interview",
            Self::Distillation => "distillation",
            Self::CompactionHarvest => "compaction_harvest",
            Self::SessionScopeDrop => "session_scope_drop",
        }
    }
}

/// Why a lifecycle side effect ended without running to its answer.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LifecycleEffectFailureCause {
    /// It failed: each attempt it was allowed answered an error or did not
    /// answer within its deadline, or the host answered it with an error.
    #[default]
    Failed,
    /// It did not run: the realm's agent memory background budget did not
    /// admit its run within the side effect's wait for it. A denial of the
    /// budget is no failed attempt; the attempts recorded beside this cause
    /// are those that ran and failed before it.
    BudgetBusy,
}

impl LifecycleEffectFailureCause {
    /// The cause's wire name: `failed` or `budget_busy`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::BudgetBusy => "budget_busy",
        }
    }

    /// Whether the side effect failed, the cause a record or an event
    /// written without one reads as. Such a cause is left off the wire.
    pub fn is_failed(&self) -> bool {
        matches!(self, Self::Failed)
    }
}

/// A lifecycle side effect Core's journal owed an identity that failed: its
/// every attempt missed its deadline or failed, or the host answered it with
/// an error; or that did not run, the realm's agent memory background
/// budget not admitting its run within its wait (its `cause`). The
/// projection recorded it before its cursor moved past the
/// event that owed it, and reported it on the error hook; the side effect
/// is not run again, except a compaction harvest, whose fallback runs
/// after it and removes the record once it harvested the discards. Kept in
/// the same placements as [`IdentityToolRecord`] (key
/// `lifecycle_failure/<generation>/<effect>/<identity>`, a compaction
/// harvest's `lifecycle_harvest_failure/<generation>/<identity>`, a scope
/// drop's `lifecycle_scope_failure/<generation>/<identity>`, host store
/// documents under `failure/`, `harvest-failure/` and `scope-failure/`).
/// Each new kind has a prefix separate from those older builds decode.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct LifecycleEffectFailure {
    pub mob_id: String,
    /// The incarnation of the mob whose journal owed the side effect.
    pub incarnation: String,
    /// The cursor of the journal event that owed it.
    pub cursor: u64,
    pub identity: String,
    /// The generation of the incarnation it was owed for.
    pub generation: u64,
    pub effect: LifecycleEffectKind,
    /// The incarnation's session, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<meerkat_core::types::SessionId>,
    /// How many attempts were made.
    pub attempts: u32,
    /// What the last attempt failed with.
    pub error: String,
    /// Why it ended: it failed, or the realm's background budget kept it
    /// from running. Left out while it is `failed`, so a record written
    /// before the field existed reads as failed.
    #[serde(
        default,
        skip_serializing_if = "LifecycleEffectFailureCause::is_failed"
    )]
    pub cause: LifecycleEffectFailureCause,
    /// When the failure was recorded, in Unix milliseconds.
    pub recorded_at_ms: u64,
}

impl LifecycleEffectFailure {
    /// The failure of `effect`, owed by the event at `cursor` of `mob_id`'s
    /// journal in the incarnation `incarnation` to `identity`'s incarnation
    /// `generation`, after `attempts` attempts, the last failing with
    /// `error`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        mob_id: impl Into<String>,
        incarnation: impl Into<String>,
        cursor: u64,
        identity: impl Into<String>,
        generation: u64,
        effect: LifecycleEffectKind,
        attempts: u32,
        error: impl Into<String>,
        recorded_at_ms: u64,
    ) -> Self {
        Self {
            mob_id: mob_id.into(),
            incarnation: incarnation.into(),
            cursor,
            identity: identity.into(),
            generation,
            effect,
            session_id: None,
            attempts,
            error: error.into(),
            cause: LifecycleEffectFailureCause::Failed,
            recorded_at_ms,
        }
    }

    /// The failure, naming the incarnation's session.
    #[must_use]
    pub fn with_session(mut self, session_id: Option<meerkat_core::types::SessionId>) -> Self {
        self.session_id = session_id;
        self
    }

    /// The failure, with why it ended (`failed` unless set).
    #[must_use]
    pub fn with_cause(mut self, cause: LifecycleEffectFailureCause) -> Self {
        self.cause = cause;
        self
    }
}

/// The stored form of an identity record: the record and its format
/// version.
#[derive(serde::Serialize, serde::Deserialize)]
struct StoredIdentityRecord<T> {
    v: u32,
    #[serde(flatten)]
    record: T,
}

/// The format version of the identity records this build writes and reads.
const IDENTITY_RECORD_VERSION: u32 = 1;

/// Encode an identity record for the store.
pub(crate) fn encode_identity_record<T: serde::Serialize + Clone>(
    record: &T,
) -> Result<String, MetadataStoreError> {
    serde_json::to_string(&StoredIdentityRecord {
        v: IDENTITY_RECORD_VERSION,
        record: record.clone(),
    })
    .map_err(|err| MetadataStoreError::Io(format!("encode identity record: {err}")))
}

/// Decode an identity record; a record of another format version is
/// refused, never guessed.
pub(crate) fn decode_identity_record<T: serde::de::DeserializeOwned>(
    value: &[u8],
) -> Result<T, MetadataStoreError> {
    let stored: StoredIdentityRecord<T> = serde_json::from_slice(value)
        .map_err(|err| MetadataStoreError::Decode(format!("identity record: {err}")))?;
    if stored.v != IDENTITY_RECORD_VERSION {
        return Err(MetadataStoreError::Decode(format!(
            "identity record of format version {}",
            stored.v
        )));
    }
    Ok(stored.record)
}

/// Key of an identity's tool record in the `meta_metadata` table.
const IDENTITY_TOOLS_KEY_PREFIX: &str = "identity_tools/";

/// Key prefix of the identity rotation intents in the `meta_metadata` table.
const IDENTITY_ROTATION_KEY_PREFIX: &str = "identity_rotation/";

/// Key prefix of an identity's compaction floor record
/// ([`CompactionFloorRecord`]); the identity follows.
const COMPACTION_FLOOR_KEY_PREFIX: &str = "compaction_floor/";

/// Key of a mob's lifecycle projection cursor in the `meta_metadata` table.
const LIFECYCLE_CURSOR_KEY: &str = "lifecycle_projection/cursor";

/// Key prefix of the lifecycle effect intents in the `meta_metadata` table.
const LIFECYCLE_INTENT_KEY_PREFIX: &str = "lifecycle_intent/";

/// Key prefix of the lifecycle effect failures in the `meta_metadata` table.
const LIFECYCLE_FAILURE_KEY_PREFIX: &str = "lifecycle_failure/";

/// Key prefix of the compaction harvest failures in the `meta_metadata`
/// table: apart from [`LIFECYCLE_FAILURE_KEY_PREFIX`], whose rows a build
/// without [`LifecycleEffectKind::CompactionHarvest`] reads and decodes
/// strictly, so such a build never reads one.
const LIFECYCLE_HARVEST_FAILURE_KEY_PREFIX: &str = "lifecycle_harvest_failure/";
/// Keep scope failures outside both ranges decoded by earlier readers.
const LIFECYCLE_SCOPE_FAILURE_KEY_PREFIX: &str = "lifecycle_scope_failure/";

/// The key of the lifecycle effect intent `key` names: the generation and
/// the slot first, so the key is unambiguous whatever the identity holds
/// (a generation's digits end at `/` for the intent of the step that ends
/// the incarnation, and at `.after/` for a fresh life's).
fn lifecycle_intent_key(key: &LifecycleIntentKey) -> String {
    let generation = key.generation;
    let identity = &key.identity;
    match key.slot {
        LifecycleIntentSlot::End => format!("{LIFECYCLE_INTENT_KEY_PREFIX}{generation}/{identity}"),
        LifecycleIntentSlot::FreshLifeAfter => {
            format!("{LIFECYCLE_INTENT_KEY_PREFIX}{generation}.after/{identity}")
        }
    }
}

/// The key of `failure` ([`lifecycle_failure_key_of`]).
fn lifecycle_failure_key(failure: &LifecycleEffectFailure) -> String {
    lifecycle_failure_key_of(failure.generation, failure.effect, &failure.identity)
}

/// The key of the failure of `effect` owed to `identity`'s incarnation
/// `generation`: its generation and effect first, both free of `/`, so the
/// key is unambiguous whatever the identity holds. A compaction harvest's
/// is under a prefix of its own
/// ([`LIFECYCLE_HARVEST_FAILURE_KEY_PREFIX`]).
fn lifecycle_failure_key_of(
    generation: u64,
    effect: LifecycleEffectKind,
    identity: &str,
) -> String {
    match effect {
        LifecycleEffectKind::CompactionHarvest => {
            format!("{LIFECYCLE_HARVEST_FAILURE_KEY_PREFIX}{generation}/{identity}")
        }
        LifecycleEffectKind::SessionScopeDrop => {
            format!("{LIFECYCLE_SCOPE_FAILURE_KEY_PREFIX}{generation}/{identity}")
        }
        LifecycleEffectKind::AfterCreate
        | LifecycleEffectKind::RetirementHook
        | LifecycleEffectKind::ExitInterview
        | LifecycleEffectKind::Distillation => format!(
            "{LIFECYCLE_FAILURE_KEY_PREFIX}{generation}/{}/{identity}",
            effect.as_str()
        ),
    }
}

/// The order a mob's lifecycle effect failures read in: oldest first, then
/// by generation, effect and identity.
pub(crate) fn lifecycle_effect_failure_order(
    a: &LifecycleEffectFailure,
    b: &LifecycleEffectFailure,
) -> std::cmp::Ordering {
    (a.recorded_at_ms, a.generation, a.effect, &a.identity).cmp(&(
        b.recorded_at_ms,
        b.generation,
        b.effect,
        &b.identity,
    ))
}

/// The first key past every key that starts with `prefix`, a key prefix
/// ending with `/`: the same prefix ending with the byte after `/`, `0`. A
/// prefix read as the key range from `prefix` to this one keeps to the
/// `(mob_id, key)` index.
fn key_range_end(prefix: &str) -> String {
    format!("{}0", prefix.strip_suffix('/').unwrap_or(prefix))
}

/// Persistent storage for meta runtime metadata that must survive a
/// gateway restart: the structural-events subscription cursor and spawned
/// members' idle-retirement opt-ins.
///
/// Two impls live in this module: [`InMemoryMetadataStore`] (no
/// persistence; used when no SQLite mob storage is configured) and
/// [`SqliteMetadataStore`] (writes a small `meta_metadata` table next
/// to the mob's own SQLite store). The `UnifiedRuntime` builder picks
/// the impl based on the configured `MobBootstrapSpec`.
#[async_trait]
pub trait PersistentMetadataStore: Send + Sync {
    /// Read the last-projected mob events cursor for `mob_id`. Returns
    /// `Ok(None)` when no cursor has been written yet (fresh deploy or
    /// in-memory deployment that just started).
    async fn get_subscription_cursor(
        &self,
        mob_id: &str,
    ) -> Result<Option<u64>, MetadataStoreError>;

    /// Persist the last-projected mob events cursor for `mob_id`.
    async fn set_subscription_cursor(
        &self,
        mob_id: &str,
        cursor: u64,
    ) -> Result<(), MetadataStoreError>;

    /// Every recorded member idle-retirement opt-in, across all mobs.
    ///
    /// The default records nothing: a store that predates this seam keeps
    /// opt-ins for the life of the process only, as before.
    async fn load_member_idle_retire_overrides(
        &self,
    ) -> Result<Vec<MemberIdleRetireOverrideRecord>, MetadataStoreError> {
        Ok(Vec::new())
    }

    /// Record (or replace) one member's idle-retirement opt-in.
    async fn set_member_idle_retire_override(
        &self,
        _record: &MemberIdleRetireOverrideRecord,
    ) -> Result<(), MetadataStoreError> {
        Ok(())
    }

    /// Forget this member instance's opt-in: the row is removed only while it
    /// is still bound to `record.session_id`, so an opt-in recorded for a
    /// newer member under the same id survives. Clearing an absent or
    /// different row is not an error.
    async fn clear_member_idle_retire_override(
        &self,
        _record: &MemberIdleRetireOverrideRecord,
    ) -> Result<(), MetadataStoreError> {
        Ok(())
    }

    /// `identity`'s last-published tool record in `mob_id`, if any.
    ///
    /// Required: a store that keeps no tool records would make every
    /// identity's resolved tools read `no_build_recorded` forever.
    async fn identity_tool_record(
        &self,
        mob_id: &str,
        identity: &str,
    ) -> Result<Option<IdentityToolRecord>, MetadataStoreError>;

    /// Record (or replace) an identity's last-published tool record. An
    /// error is the store's: the runtime logs it and keeps serving.
    async fn set_identity_tool_record(
        &self,
        record: &IdentityToolRecord,
    ) -> Result<(), MetadataStoreError>;

    /// Every rotation intent recorded for `mob_id`'s identities.
    ///
    /// Required: the records carry a rotation (a reset, a delete) that may
    /// have started, which a rollback's roster pass (Meta 0.9.10's) drives to
    /// its end. This Meta writes them for that rollback and never reads them.
    async fn load_identity_rotation_intents(
        &self,
        mob_id: &str,
    ) -> Result<Vec<IdentityRotationIntent>, MetadataStoreError>;

    /// Record (or replace) an identity's rotation intent, durably: the
    /// identity runtime writes it after Core's answer to a rotation that may
    /// have started, for a rollback. An error is logged.
    async fn set_identity_rotation_intent(
        &self,
        intent: &IdentityRotationIntent,
    ) -> Result<(), MetadataStoreError>;

    /// Remove an identity's rotation intent; removing an absent one is not
    /// an error.
    async fn clear_identity_rotation_intent(
        &self,
        mob_id: &str,
        identity: &str,
    ) -> Result<(), MetadataStoreError>;

    /// Record (or replace) the compaction floor that a maintenance rebuild
    /// is about to put on `record.identity`'s seat
    /// ([`CompactionFloorRecord`]), before Core is asked for that step, and
    /// say how long the record is kept: across restarts
    /// ([`RecordRetention::Durable`]) or for the life of the process
    /// ([`RecordRetention::Process`]). An error refuses the step: nothing
    /// is asked of Core.
    ///
    /// The default keeps none and says so (`None`): over a store without
    /// the three compaction floor methods a restart forgets a removal that
    /// is owed, as before.
    async fn set_compaction_floor_record(
        &self,
        _record: &CompactionFloorRecord,
    ) -> Result<Option<RecordRetention>, MetadataStoreError> {
        Ok(None)
    }

    /// Remove `identity`'s compaction floor record in `mob_id`: no seat of
    /// the identity carries the floor. Removing an absent one is not an
    /// error. The default keeps none.
    async fn clear_compaction_floor_record(
        &self,
        _mob_id: &str,
        _identity: &str,
    ) -> Result<(), MetadataStoreError> {
        Ok(())
    }

    /// Every compaction floor record kept for `mob_id`, in no promised
    /// order: what the identity runtime reads once per process, before its
    /// first delivery or compaction call, to owe the removals a stopped
    /// process left. The default keeps none.
    async fn compaction_floor_records(
        &self,
        _mob_id: &str,
    ) -> Result<Vec<CompactionFloorRecord>, MetadataStoreError> {
        Ok(Vec::new())
    }

    /// `mob_id`'s lifecycle projection cursor, if one was written.
    ///
    /// Required: the cursor is what makes the identities' lifecycle side
    /// effects (the retirement hook, the distillation of a retired session,
    /// the exit interview, `after_create`) run at least once across a
    /// restart. A store that lost it would let the next start skip the
    /// effects a stopped process still owed.
    async fn lifecycle_projection_cursor(
        &self,
        mob_id: &str,
    ) -> Result<Option<LifecycleProjectionCursor>, MetadataStoreError>;

    /// Record (or replace) `cursor.mob_id`'s lifecycle projection cursor,
    /// durably, before this answers.
    async fn set_lifecycle_projection_cursor(
        &self,
        cursor: &LifecycleProjectionCursor,
    ) -> Result<(), MetadataStoreError>;

    /// The lifecycle effect intent `key` names in `mob_id`, if one was
    /// recorded.
    ///
    /// Required: the intent carries what a reset, a delete or the roster's
    /// unlisting owes across a restart that came between the step and its
    /// side effects.
    async fn lifecycle_effect_intent(
        &self,
        mob_id: &str,
        key: &LifecycleIntentKey,
    ) -> Result<Option<LifecycleEffectIntent>, MetadataStoreError>;

    /// Record (or replace) a lifecycle effect intent under its key
    /// ([`LifecycleEffectIntent::key`]), durably, before the step it names
    /// is asked of Core. An error refuses the step: nothing starts.
    async fn set_lifecycle_effect_intent(
        &self,
        intent: &LifecycleEffectIntent,
    ) -> Result<(), MetadataStoreError>;

    /// Remove the lifecycle effect intent `key` names; removing an absent
    /// one is not an error.
    async fn clear_lifecycle_effect_intent(
        &self,
        mob_id: &str,
        key: &LifecycleIntentKey,
    ) -> Result<(), MetadataStoreError>;

    /// Every lifecycle effect intent recorded for `mob_id`, in no promised
    /// order: what the start of a projection sweeps, and what a roster pass
    /// reads to take back an unlisting the roster undid.
    async fn lifecycle_effect_intents(
        &self,
        mob_id: &str,
    ) -> Result<Vec<LifecycleEffectIntent>, MetadataStoreError>;

    /// Record (or replace) the failure of one lifecycle side effect, durably,
    /// before the projection's cursor moves past the event that owed it.
    ///
    /// Required: a side effect the projection gives up on is recorded, so
    /// no failure is lost with the cursor that moved past it.
    async fn record_lifecycle_effect_failure(
        &self,
        failure: &LifecycleEffectFailure,
    ) -> Result<(), MetadataStoreError>;

    /// One page of the lifecycle effect failures recorded for `mob_id`,
    /// oldest first (then by generation, effect and identity): at most
    /// `limit` of them, after the first `skip`.
    async fn lifecycle_effect_failures(
        &self,
        mob_id: &str,
        skip: usize,
        limit: usize,
    ) -> Result<Vec<LifecycleEffectFailure>, MetadataStoreError>;

    /// Keep the `keep` latest lifecycle effect failures recorded for
    /// `mob_id`, in the order [`Self::lifecycle_effect_failures`] reads them,
    /// and remove the older ones: how many it removed.
    ///
    /// Required: one failure is recorded per failed side effect, so a host
    /// hook that fails every retirement would otherwise leave one record per
    /// retirement for good. The projection's start prunes them.
    async fn prune_lifecycle_effect_failures(
        &self,
        mob_id: &str,
        keep: usize,
    ) -> Result<usize, MetadataStoreError>;

    /// Remove the recorded failure of `effect` owed to `identity`'s
    /// incarnation `generation` of `mob_id`, if one is recorded: a later
    /// attempt made it good (a compaction harvest's fallback harvested the
    /// discards). Removing none is no error.
    ///
    /// The default removes nothing: a store without it keeps the record of
    /// a failure that was made good since.
    async fn clear_lifecycle_effect_failure(
        &self,
        _mob_id: &str,
        _generation: u64,
        _effect: LifecycleEffectKind,
        _identity: &str,
    ) -> Result<(), MetadataStoreError> {
        Ok(())
    }

    /// Remove every record this store keeps under `mob_id`: what a mob that
    /// was destroyed leaves behind (its cursors, its members' idle
    /// retirement opt-ins, its identities' tool records, rotation intents,
    /// lifecycle intents and failures). A mob created later under the same
    /// id then starts from no record of the destroyed one. Realm documents
    /// are kept under no mob and are not touched, and an empty `mob_id`
    /// names no mob: nothing is removed for it.
    ///
    /// Every store answers for itself: a store that keeps records under a
    /// mob's id removes them and says how many went
    /// ([`MobRecordsRelease::Released`]); a store that keeps nothing under
    /// a mob's id answers that zero went. A store that cannot remove what
    /// it keeps says so ([`MobRecordsRelease::NotReleased`]): its host
    /// must not let a new mob under that id read them, so the runtime
    /// refuses every create of a mob beside the launch mob on such a
    /// store.
    async fn release_mob_records(
        &self,
        mob_id: &str,
    ) -> Result<MobRecordsRelease, MetadataStoreError>;

    /// Wait until the writes this store runs off its callers' tasks (such as
    /// coalesced cursor writes) have landed. Shutdown calls it once the last
    /// writer stopped, under its own bound. The default runs no write off
    /// its callers, so it returns at once.
    async fn settle_detached_writes(&self) {}

    /// How long this store keeps realm documents ([`Self::realm_document`]):
    /// named documents of the realm as a whole, beside every mob's records.
    /// The console audit log is kept as realm documents, and so is the
    /// gating state of a runtime that keeps it. They are the host's: one
    /// set for all the mobs a host serves, never one mob's. A document that
    /// names a member names it by its mob and its identity (a gating
    /// request's origin, an audit row's target).
    ///
    /// The default keeps none (`None`): a store that keeps none has no
    /// console audit log and leaves gating in memory.
    fn realm_document_retention(&self) -> Option<RecordRetention> {
        None
    }

    /// Optional incremental projection of the approval document for
    /// stores that can atomically replace its head and changed rows.
    #[doc(hidden)]
    fn approval_row_writer(self: Arc<Self>) -> Option<ApprovalRowWriter> {
        None
    }

    /// The realm document `key`, `None` when the realm holds none.
    async fn realm_document(&self, _key: &str) -> Result<Option<String>, MetadataStoreError> {
        Ok(None)
    }

    /// Replace the realm document `key` (`None` removes it), durably when
    /// the store is durable, before this answers. The default keeps no
    /// realm documents and refuses.
    async fn set_realm_document(
        &self,
        key: &str,
        _document: Option<&str>,
    ) -> Result<(), MetadataStoreError> {
        Err(MetadataStoreError::Io(format!(
            "realm document {key}: this metadata store keeps no realm documents"
        )))
    }

    /// Atomically create an absent document or replace the exact version
    /// read under this writer. Durable approval storage requires this
    /// capability. Implementations without a write fence fail closed.
    async fn compare_exchange_realm_document(
        self: std::sync::Arc<Self>,
        key: &str,
        _expected: Option<std::sync::Arc<str>>,
        _replacement: std::sync::Arc<str>,
    ) -> Result<bool, MetadataStoreError> {
        Err(MetadataStoreError::Io(format!(
            "no atomic realm document writer for {key}"
        )))
    }

    /// The keys of the realm documents that start with `prefix`, in no
    /// promised order. A key may name a document removed since, which
    /// [`Self::realm_document`] answers `None` for.
    async fn realm_document_keys(&self, _prefix: &str) -> Result<Vec<String>, MetadataStoreError> {
        Ok(Vec::new())
    }

    /// Bind the attested decide event `event_ref` of the decision ingress
    /// `ingress` to `decision_id`, durably and once: the first decision that
    /// uses an event keeps it. Answers the id of the decision the event is
    /// bound to, which is `decision_id` when it was bound now or before.
    ///
    /// The default keeps no such record and refuses, so an attested decide
    /// never runs unrecorded on a store that cannot keep the binding.
    async fn bind_decision_event(
        &self,
        mob_id: &str,
        ingress: &str,
        event_ref: &str,
        decision_id: &str,
    ) -> Result<String, MetadataStoreError> {
        let _ = (mob_id, ingress, event_ref, decision_id);
        Err(MetadataStoreError::Io(
            "this metadata store keeps no decision events".to_string(),
        ))
    }
}

/// Key prefix of the decision events attested decides used, in the
/// `meta_metadata` table: the ingress (an ingress name, free of `/`) and the
/// event reference follow.
const DECISION_EVENT_KEY_PREFIX: &str = "decision_event/";

fn decision_event_key(ingress: &str, event_ref: &str) -> String {
    format!("{DECISION_EVENT_KEY_PREFIX}{ingress}/{event_ref}")
}

/// In-memory persistent metadata store.
///
/// "Persistent" is aspirational here — the values survive `Arc<...>` clones
/// but reset to empty on process restart. Used when no SQLite mob storage
/// is configured. The structural-events subscription falls back to "start
/// at latest" on restart in this case, which is the right behaviour:
/// in-memory deployments don't have a persistent ledger to replay against
/// either. It keeps no attested decision events (`bind_decision_event`
/// refuses): a record a restart forgets cannot keep an event to one
/// decision, so a runtime built with it refuses the attested decide.
#[derive(Debug, Default)]
pub struct InMemoryMetadataStore {
    cursors: RwLock<BTreeMap<String, u64>>,
    idle_retire_overrides: RwLock<BTreeMap<(String, String), MemberIdleRetireOverrideRecord>>,
    identity_tool_records: RwLock<BTreeMap<(String, String), IdentityToolRecord>>,
    identity_rotation_intents: RwLock<BTreeMap<(String, String), IdentityRotationIntent>>,
    compaction_floor_records: RwLock<BTreeMap<(String, String), CompactionFloorRecord>>,
    lifecycle_cursors: RwLock<BTreeMap<String, LifecycleProjectionCursor>>,
    lifecycle_intents: RwLock<BTreeMap<(String, LifecycleIntentKey), LifecycleEffectIntent>>,
    lifecycle_failures: RwLock<BTreeMap<(String, String), LifecycleEffectFailure>>,
    realm_documents: RwLock<BTreeMap<String, String>>,
}

impl InMemoryMetadataStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl PersistentMetadataStore for InMemoryMetadataStore {
    async fn get_subscription_cursor(
        &self,
        mob_id: &str,
    ) -> Result<Option<u64>, MetadataStoreError> {
        Ok(self.cursors.read().await.get(mob_id).copied())
    }

    async fn set_subscription_cursor(
        &self,
        mob_id: &str,
        cursor: u64,
    ) -> Result<(), MetadataStoreError> {
        self.cursors
            .write()
            .await
            .insert(mob_id.to_string(), cursor);
        Ok(())
    }

    async fn load_member_idle_retire_overrides(
        &self,
    ) -> Result<Vec<MemberIdleRetireOverrideRecord>, MetadataStoreError> {
        Ok(self
            .idle_retire_overrides
            .read()
            .await
            .values()
            .cloned()
            .collect())
    }

    async fn set_member_idle_retire_override(
        &self,
        record: &MemberIdleRetireOverrideRecord,
    ) -> Result<(), MetadataStoreError> {
        self.idle_retire_overrides.write().await.insert(
            (record.mob_id.clone(), record.member_id.clone()),
            record.clone(),
        );
        Ok(())
    }

    async fn clear_member_idle_retire_override(
        &self,
        record: &MemberIdleRetireOverrideRecord,
    ) -> Result<(), MetadataStoreError> {
        let mut overrides = self.idle_retire_overrides.write().await;
        let key = (record.mob_id.clone(), record.member_id.clone());
        if overrides
            .get(&key)
            .is_some_and(|stored| stored.session_id == record.session_id)
        {
            overrides.remove(&key);
        }
        Ok(())
    }

    async fn identity_tool_record(
        &self,
        mob_id: &str,
        identity: &str,
    ) -> Result<Option<IdentityToolRecord>, MetadataStoreError> {
        Ok(self
            .identity_tool_records
            .read()
            .await
            .get(&(mob_id.to_string(), identity.to_string()))
            .cloned())
    }

    async fn set_identity_tool_record(
        &self,
        record: &IdentityToolRecord,
    ) -> Result<(), MetadataStoreError> {
        self.identity_tool_records.write().await.insert(
            (record.mob_id.clone(), record.identity.clone()),
            record.clone(),
        );
        Ok(())
    }

    async fn load_identity_rotation_intents(
        &self,
        mob_id: &str,
    ) -> Result<Vec<IdentityRotationIntent>, MetadataStoreError> {
        Ok(self
            .identity_rotation_intents
            .read()
            .await
            .values()
            .filter(|intent| intent.mob_id == mob_id)
            .cloned()
            .collect())
    }

    async fn set_identity_rotation_intent(
        &self,
        intent: &IdentityRotationIntent,
    ) -> Result<(), MetadataStoreError> {
        self.identity_rotation_intents.write().await.insert(
            (intent.mob_id.clone(), intent.identity.clone()),
            intent.clone(),
        );
        Ok(())
    }

    async fn clear_identity_rotation_intent(
        &self,
        mob_id: &str,
        identity: &str,
    ) -> Result<(), MetadataStoreError> {
        self.identity_rotation_intents
            .write()
            .await
            .remove(&(mob_id.to_string(), identity.to_string()));
        Ok(())
    }

    /// Kept for the life of the process.
    async fn set_compaction_floor_record(
        &self,
        record: &CompactionFloorRecord,
    ) -> Result<Option<RecordRetention>, MetadataStoreError> {
        self.compaction_floor_records.write().await.insert(
            (record.mob_id.clone(), record.identity.clone()),
            record.clone(),
        );
        Ok(Some(RecordRetention::Process))
    }

    async fn clear_compaction_floor_record(
        &self,
        mob_id: &str,
        identity: &str,
    ) -> Result<(), MetadataStoreError> {
        self.compaction_floor_records
            .write()
            .await
            .remove(&(mob_id.to_string(), identity.to_string()));
        Ok(())
    }

    async fn compaction_floor_records(
        &self,
        mob_id: &str,
    ) -> Result<Vec<CompactionFloorRecord>, MetadataStoreError> {
        Ok(self
            .compaction_floor_records
            .read()
            .await
            .values()
            .filter(|record| record.mob_id == mob_id)
            .cloned()
            .collect())
    }

    async fn lifecycle_projection_cursor(
        &self,
        mob_id: &str,
    ) -> Result<Option<LifecycleProjectionCursor>, MetadataStoreError> {
        Ok(self.lifecycle_cursors.read().await.get(mob_id).cloned())
    }

    async fn set_lifecycle_projection_cursor(
        &self,
        cursor: &LifecycleProjectionCursor,
    ) -> Result<(), MetadataStoreError> {
        self.lifecycle_cursors
            .write()
            .await
            .insert(cursor.mob_id.clone(), cursor.clone());
        Ok(())
    }

    async fn lifecycle_effect_intent(
        &self,
        mob_id: &str,
        key: &LifecycleIntentKey,
    ) -> Result<Option<LifecycleEffectIntent>, MetadataStoreError> {
        Ok(self
            .lifecycle_intents
            .read()
            .await
            .get(&(mob_id.to_string(), key.clone()))
            .cloned())
    }

    async fn set_lifecycle_effect_intent(
        &self,
        intent: &LifecycleEffectIntent,
    ) -> Result<(), MetadataStoreError> {
        self.lifecycle_intents
            .write()
            .await
            .insert((intent.mob_id.clone(), intent.key()), intent.clone());
        Ok(())
    }

    async fn clear_lifecycle_effect_intent(
        &self,
        mob_id: &str,
        key: &LifecycleIntentKey,
    ) -> Result<(), MetadataStoreError> {
        self.lifecycle_intents
            .write()
            .await
            .remove(&(mob_id.to_string(), key.clone()));
        Ok(())
    }

    async fn lifecycle_effect_intents(
        &self,
        mob_id: &str,
    ) -> Result<Vec<LifecycleEffectIntent>, MetadataStoreError> {
        Ok(self
            .lifecycle_intents
            .read()
            .await
            .values()
            .filter(|intent| intent.mob_id == mob_id)
            .cloned()
            .collect())
    }

    async fn record_lifecycle_effect_failure(
        &self,
        failure: &LifecycleEffectFailure,
    ) -> Result<(), MetadataStoreError> {
        self.lifecycle_failures.write().await.insert(
            (failure.mob_id.clone(), lifecycle_failure_key(failure)),
            failure.clone(),
        );
        Ok(())
    }

    async fn lifecycle_effect_failures(
        &self,
        mob_id: &str,
        skip: usize,
        limit: usize,
    ) -> Result<Vec<LifecycleEffectFailure>, MetadataStoreError> {
        let mut failures = self
            .lifecycle_failures
            .read()
            .await
            .values()
            .filter(|failure| failure.mob_id == mob_id)
            .cloned()
            .collect::<Vec<_>>();
        failures.sort_by(lifecycle_effect_failure_order);
        Ok(failures.into_iter().skip(skip).take(limit).collect())
    }

    async fn prune_lifecycle_effect_failures(
        &self,
        mob_id: &str,
        keep: usize,
    ) -> Result<usize, MetadataStoreError> {
        let mut stored = self.lifecycle_failures.write().await;
        let mut failures = stored
            .values()
            .filter(|failure| failure.mob_id == mob_id)
            .cloned()
            .collect::<Vec<_>>();
        failures.sort_by(lifecycle_effect_failure_order);
        let older = failures.len().saturating_sub(keep);
        for failure in &failures[..older] {
            stored.remove(&(failure.mob_id.clone(), lifecycle_failure_key(failure)));
        }
        Ok(older)
    }

    async fn clear_lifecycle_effect_failure(
        &self,
        mob_id: &str,
        generation: u64,
        effect: LifecycleEffectKind,
        identity: &str,
    ) -> Result<(), MetadataStoreError> {
        self.lifecycle_failures.write().await.remove(&(
            mob_id.to_string(),
            lifecycle_failure_key_of(generation, effect, identity),
        ));
        Ok(())
    }

    async fn release_mob_records(
        &self,
        mob_id: &str,
    ) -> Result<MobRecordsRelease, MetadataStoreError> {
        if mob_id.is_empty() {
            return Ok(MobRecordsRelease::Released { records: 0 });
        }
        /// Remove every entry of `map` whose key's mob is `mob_id`: how
        /// many went.
        fn release<K: Ord, V>(map: &mut BTreeMap<(String, K), V>, mob_id: &str) -> u64 {
            let before = map.len();
            map.retain(|(mob, _), _| mob != mob_id);
            u64::try_from(before - map.len()).unwrap_or(u64::MAX)
        }
        let mut records = 0;
        records += u64::from(self.cursors.write().await.remove(mob_id).is_some());
        records += u64::from(
            self.lifecycle_cursors
                .write()
                .await
                .remove(mob_id)
                .is_some(),
        );
        records += release(&mut *self.idle_retire_overrides.write().await, mob_id);
        records += release(&mut *self.identity_tool_records.write().await, mob_id);
        records += release(&mut *self.identity_rotation_intents.write().await, mob_id);
        records += release(&mut *self.compaction_floor_records.write().await, mob_id);
        records += release(&mut *self.lifecycle_intents.write().await, mob_id);
        records += release(&mut *self.lifecycle_failures.write().await, mob_id);
        Ok(MobRecordsRelease::Released { records })
    }

    /// Kept for the life of the process.
    fn realm_document_retention(&self) -> Option<RecordRetention> {
        Some(RecordRetention::Process)
    }

    async fn realm_document(&self, key: &str) -> Result<Option<String>, MetadataStoreError> {
        Ok(self.realm_documents.read().await.get(key).cloned())
    }

    async fn set_realm_document(
        &self,
        key: &str,
        document: Option<&str>,
    ) -> Result<(), MetadataStoreError> {
        let mut documents = self.realm_documents.write().await;
        match document {
            Some(document) => {
                documents.insert(key.to_string(), document.to_string());
            }
            None => {
                documents.remove(key);
            }
        }
        Ok(())
    }

    async fn compare_exchange_realm_document(
        self: std::sync::Arc<Self>,
        key: &str,
        expected: Option<std::sync::Arc<str>>,
        replacement: std::sync::Arc<str>,
    ) -> Result<bool, MetadataStoreError> {
        let mut documents = self.realm_documents.write().await;
        if documents.get(key).map(String::as_str) != expected.as_deref() {
            return Ok(false);
        }
        documents.insert(key.to_owned(), replacement.to_string());
        Ok(true)
    }

    async fn realm_document_keys(&self, prefix: &str) -> Result<Vec<String>, MetadataStoreError> {
        Ok(self
            .realm_documents
            .read()
            .await
            .keys()
            .filter(|key| key.starts_with(prefix))
            .cloned()
            .collect())
    }
}

/// SQLite-backed persistent metadata store.
///
/// Opens its own `rusqlite::Connection` to the supplied database path —
/// the same path the mob's `MobStorage` uses, but with a separate handle.
/// Cross-handle access is safe; meerkat #445's `notify`-based event-store
/// watcher already runs in this configuration. The `meta_metadata`
/// table is independent of meerkat-mob's own schema, so opening order
/// doesn't matter; in the shared file's migration ledger the table lives
/// under meta's own `meta-metadata` domain, co-tenanting meerkat-mob's
/// `mob` domain (the ledger keys strictly by domain name, so the two
/// crates stamp and migrate independently).
///
/// Schema:
/// ```text
/// CREATE TABLE meta_metadata (
///     mob_id  TEXT NOT NULL,
///     key     TEXT NOT NULL,
///     value   TEXT NOT NULL,
///     PRIMARY KEY (mob_id, key)
/// )
/// ```
///
/// The subscription cursor lives at `key = "subscription_cursor"`,
/// stored as a base-10 string for simple human inspection. Future
/// metadata fields land here under their own keys.
pub struct SqliteMetadataStore {
    conn: Mutex<Connection>,
    /// Database file path; `:memory:` for in-memory stores (where the
    /// per-operation fence guard degrades to a no-op).
    db_path: PathBuf,
}

const SUBSCRIPTION_CURSOR_KEY: &str = "subscription_cursor";

/// Key prefix of a member idle-retirement opt-in row: the member id follows
/// the prefix and the value is the JSON-serialized bound session and policy
/// (`StoredMemberIdleRetireOverride`).
const MEMBER_IDLE_RETIRE_KEY_PREFIX: &str = "member_idle_retire/";

fn member_idle_retire_key(member_id: &str) -> String {
    format!("{MEMBER_IDLE_RETIRE_KEY_PREFIX}{member_id}")
}

/// The `mob_id` of a realm document's row: empty, for the realm as a whole.
/// The rows' own key prefix keeps them apart from any mob's records.
const REALM_DOCUMENT_MOB_ID: &str = "";

/// Key prefix of a realm document's row: the document's key follows.
const REALM_DOCUMENT_KEY_PREFIX: &str = "realm_document/";

fn realm_document_row_key(key: &str) -> String {
    format!("{REALM_DOCUMENT_KEY_PREFIX}{key}")
}

/// The runtime-metadata store's schema domain in the per-file migration
/// ledger. Migration 0001 is the historical one-table DDL.
const META_METADATA_DOMAIN: meerkat_sqlite::SchemaDomain = meerkat_sqlite::SchemaDomain {
    name: "meta-metadata",
    migrations: &[meerkat_sqlite::Migration {
        version: 1,
        name: "base-schema",
        apply: migration_0001_metadata_schema,
    }],
    initialize_current: migration_0001_metadata_schema,
    allowed_existing_versions: &[1],
    // Unledgered meta files are refused at open (below the 0.8.8 ledger
    // floor) and meta never runs the offline bridge, so no source
    // version is inferable.
    bridge_recoverable_versions: &[],
    released_predecessors: &[],
    owned_objects: &[meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: METADATA_TABLE,
    }],
    // The predecessor (pre-0.9) table name stays reserved: a file that
    // still carries it has not been adopted, and opening it must refuse
    // rather than start an empty table beside it.
    retired_objects: &[meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: crate::storage_predecessor::PREDECESSOR_METADATA_TABLE,
    }],
};

/// The runtime-metadata table name.
pub(crate) const METADATA_TABLE: &str = "meta_metadata";

/// Create the runtime-metadata table with the current DDL (shared with the
/// predecessor adoption so an adopted catalog matches a fresh one).
pub(crate) fn create_metadata_table(tx: &rusqlite::Transaction<'_>) -> Result<(), rusqlite::Error> {
    migration_0001_metadata_schema(tx)
}

fn migration_0001_metadata_schema(tx: &rusqlite::Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS meta_metadata (
            mob_id TEXT NOT NULL,
            key    TEXT NOT NULL,
            value  TEXT NOT NULL,
            PRIMARY KEY (mob_id, key)
        );",
    )
}

impl SqliteMetadataStore {
    /// Open (or create) a SQLite metadata store at `path`.
    ///
    /// `path` should typically be the same database the mob's `MobStorage`
    /// uses; the table is `meta_metadata` and won't collide with
    /// meerkat-mob's own tables.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, MetadataStoreError> {
        let path = path.as_ref().to_path_buf();
        let mut conn = meerkat_sqlite::open(&path, meerkat_sqlite::ConnectionProfile::PRIMARY)
            .map_err(|err| MetadataStoreError::Io(format!("open: {err}")))?;
        meerkat_sqlite::apply_domain_migrations(&mut conn, &META_METADATA_DOMAIN)
            .map_err(|err| MetadataStoreError::Io(format!("schema: {err}")))?;
        Ok(Self {
            conn: Mutex::new(conn),
            db_path: path,
        })
    }

    /// Open an in-memory SQLite store (for tests).
    pub fn in_memory() -> Result<Self, MetadataStoreError> {
        let mut conn = Connection::open_in_memory()
            .map_err(|err| MetadataStoreError::Io(format!("in-memory open: {err}")))?;
        meerkat_sqlite::apply_domain_migrations(&mut conn, &META_METADATA_DOMAIN)
            .map_err(|err| MetadataStoreError::Io(format!("schema: {err}")))?;
        Ok(Self {
            conn: Mutex::new(conn),
            db_path: PathBuf::from(":memory:"),
        })
    }

    /// How long this store keeps its rows: a store on a file across
    /// restarts, a store opened in memory ([`Self::in_memory`]) for the
    /// life of the process.
    fn retention(&self) -> RecordRetention {
        if self.db_path.as_os_str() == ":memory:" {
            RecordRetention::Process
        } else {
            RecordRetention::Durable
        }
    }

    /// Per-operation maintenance-fence guard: the connection is held for
    /// the store's lifetime, so the fence cannot ride the open — every
    /// operation takes its own shared guard.
    fn operation_fence(&self) -> Result<meerkat_sqlite::OperationGuard, MetadataStoreError> {
        meerkat_sqlite::OperationGuard::for_database(&self.db_path)
            .map_err(|err| MetadataStoreError::Io(format!("operation fence: {err}")))
    }

    fn lock_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>, MetadataStoreError> {
        self.conn
            .lock()
            .map_err(|err| MetadataStoreError::Io(format!("connection mutex poisoned: {err}")))
    }
}

#[async_trait]
impl PersistentMetadataStore for SqliteMetadataStore {
    fn approval_row_writer(self: Arc<Self>) -> Option<ApprovalRowWriter> {
        Some(ApprovalRowWriter(self))
    }

    async fn bind_decision_event(
        &self,
        mob_id: &str,
        ingress: &str,
        event_ref: &str,
        decision_id: &str,
    ) -> Result<String, MetadataStoreError> {
        let key = decision_event_key(ingress, event_ref);
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        // The first decision keeps the event: a later binding leaves the
        // row as it is and reads it back.
        conn.execute(
            "INSERT INTO meta_metadata (mob_id, key, value) VALUES (?1, ?2, ?3) \
             ON CONFLICT(mob_id, key) DO NOTHING",
            rusqlite::params![mob_id, key, decision_id],
        )
        .map_err(|err| MetadataStoreError::Io(format!("insert: {err}")))?;
        conn.query_row(
            "SELECT value FROM meta_metadata WHERE mob_id = ?1 AND key = ?2",
            rusqlite::params![mob_id, key],
            |row| row.get::<_, String>(0),
        )
        .map_err(|err| MetadataStoreError::Io(format!("query: {err}")))
    }

    async fn get_subscription_cursor(
        &self,
        mob_id: &str,
    ) -> Result<Option<u64>, MetadataStoreError> {
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT value FROM meta_metadata WHERE mob_id = ?1 AND key = ?2 LIMIT 1",
            )
            .map_err(|err| MetadataStoreError::Io(format!("prepare: {err}")))?;
        let value: Option<String> = stmt
            .query_row(rusqlite::params![mob_id, SUBSCRIPTION_CURSOR_KEY], |row| {
                row.get::<_, String>(0)
            })
            .map(Some)
            .or_else(|err| match err {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(MetadataStoreError::Io(format!("query: {other}"))),
            })?;
        match value {
            Some(s) => s
                .parse::<u64>()
                .map(Some)
                .map_err(|err| MetadataStoreError::Decode(format!("cursor parse: {err}"))),
            None => Ok(None),
        }
    }

    async fn set_subscription_cursor(
        &self,
        mob_id: &str,
        cursor: u64,
    ) -> Result<(), MetadataStoreError> {
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO meta_metadata (mob_id, key, value) VALUES (?1, ?2, ?3) \
             ON CONFLICT(mob_id, key) DO UPDATE SET value = excluded.value",
            rusqlite::params![mob_id, SUBSCRIPTION_CURSOR_KEY, cursor.to_string()],
        )
        .map_err(|err| MetadataStoreError::Io(format!("upsert: {err}")))?;
        Ok(())
    }

    async fn load_member_idle_retire_overrides(
        &self,
    ) -> Result<Vec<MemberIdleRetireOverrideRecord>, MetadataStoreError> {
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        // A prefix compare, not LIKE: member ids may carry `_` and `%`.
        let mut stmt = conn
            .prepare_cached(
                "SELECT mob_id, key, value FROM meta_metadata \
                 WHERE substr(key, 1, ?1) = ?2 ORDER BY mob_id, key",
            )
            .map_err(|err| MetadataStoreError::Io(format!("prepare: {err}")))?;
        let rows = stmt
            .query_map(
                rusqlite::params![
                    MEMBER_IDLE_RETIRE_KEY_PREFIX.len(),
                    MEMBER_IDLE_RETIRE_KEY_PREFIX
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .map_err(|err| MetadataStoreError::Io(format!("query: {err}")))?;
        let mut records = Vec::new();
        for row in rows {
            let (mob_id, key, value) =
                row.map_err(|err| MetadataStoreError::Io(format!("row: {err}")))?;
            let Some(member_id) = key.strip_prefix(MEMBER_IDLE_RETIRE_KEY_PREFIX) else {
                continue;
            };
            // One undecodable row (for instance a policy variant written by a
            // newer Meta before a rollback) costs only that member's
            // opt-in, never the whole restore.
            match serde_json::from_str::<StoredMemberIdleRetireOverride>(&value) {
                Ok(stored) => records.push(MemberIdleRetireOverrideRecord {
                    mob_id,
                    member_id: member_id.to_string(),
                    session_id: stored.session_id,
                    policy: stored.policy,
                    recorded_at: stored.recorded_at,
                }),
                Err(error) => tracing::warn!(
                    mob_id,
                    member_id,
                    error = %error,
                    "skipping an idle-retire opt-in row that cannot be decoded"
                ),
            }
        }
        Ok(records)
    }

    async fn set_member_idle_retire_override(
        &self,
        record: &MemberIdleRetireOverrideRecord,
    ) -> Result<(), MetadataStoreError> {
        let value = StoredMemberIdleRetireOverride::encode(record)?;
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO meta_metadata (mob_id, key, value) VALUES (?1, ?2, ?3) \
             ON CONFLICT(mob_id, key) DO UPDATE SET value = excluded.value",
            rusqlite::params![
                record.mob_id,
                member_idle_retire_key(&record.member_id),
                value
            ],
        )
        .map_err(|err| MetadataStoreError::Io(format!("upsert: {err}")))?;
        Ok(())
    }

    async fn clear_member_idle_retire_override(
        &self,
        record: &MemberIdleRetireOverrideRecord,
    ) -> Result<(), MetadataStoreError> {
        // Match on the key and the DECODED session id, not the stored bytes:
        // rows written by other versions (another `recorded_at` shape) must
        // stay deletable. The DELETE then pins the exact value read, so a row
        // rewritten for a newer member in between is kept.
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        let key = member_idle_retire_key(&record.member_id);
        let stored: Option<String> = conn
            .query_row(
                "SELECT value FROM meta_metadata WHERE mob_id = ?1 AND key = ?2",
                rusqlite::params![record.mob_id, key],
                |row| row.get::<_, String>(0),
            )
            .map(Some)
            .or_else(|err| match err {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(MetadataStoreError::Io(format!("query: {other}"))),
            })?;
        let Some(stored) = stored else {
            return Ok(());
        };
        let bound_to_record = serde_json::from_str::<StoredMemberIdleRetireSession>(&stored)
            .is_ok_and(|row| row.session_id == record.session_id);
        if !bound_to_record {
            return Ok(());
        }
        conn.execute(
            "DELETE FROM meta_metadata WHERE mob_id = ?1 AND key = ?2 AND value = ?3",
            rusqlite::params![record.mob_id, key, stored],
        )
        .map_err(|err| MetadataStoreError::Io(format!("delete: {err}")))?;
        Ok(())
    }

    // Identity records are ordinary rows of the `meta_metadata` table under
    // their own key prefixes: no new table, no schema version. A Meta that
    // predates them reads its rows by exact key or by its own prefixes only,
    // so it never meets these rows (rollback-safe).

    async fn identity_tool_record(
        &self,
        mob_id: &str,
        identity: &str,
    ) -> Result<Option<IdentityToolRecord>, MetadataStoreError> {
        let key = format!("{IDENTITY_TOOLS_KEY_PREFIX}{identity}");
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        let value: Option<String> = conn
            .query_row(
                "SELECT value FROM meta_metadata WHERE mob_id = ?1 AND key = ?2",
                rusqlite::params![mob_id, key],
                |row| row.get::<_, String>(0),
            )
            .map(Some)
            .or_else(|err| match err {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(MetadataStoreError::Io(format!("query: {other}"))),
            })?;
        value
            .map(|value| decode_identity_record(value.as_bytes()))
            .transpose()
    }

    async fn set_identity_tool_record(
        &self,
        record: &IdentityToolRecord,
    ) -> Result<(), MetadataStoreError> {
        let value = encode_identity_record(record)?;
        let key = format!("{IDENTITY_TOOLS_KEY_PREFIX}{}", record.identity);
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO meta_metadata (mob_id, key, value) VALUES (?1, ?2, ?3) \
             ON CONFLICT(mob_id, key) DO UPDATE SET value = excluded.value",
            rusqlite::params![record.mob_id, key, value],
        )
        .map_err(|err| MetadataStoreError::Io(format!("upsert: {err}")))?;
        Ok(())
    }

    async fn load_identity_rotation_intents(
        &self,
        mob_id: &str,
    ) -> Result<Vec<IdentityRotationIntent>, MetadataStoreError> {
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        // A key range, not LIKE (identities may carry `_` and `%`) nor a
        // compare of each key's start, which no index serves.
        let mut stmt = conn
            .prepare_cached(
                "SELECT value FROM meta_metadata \
                 WHERE mob_id = ?1 AND key >= ?2 AND key < ?3 ORDER BY key",
            )
            .map_err(|err| MetadataStoreError::Io(format!("prepare: {err}")))?;
        let rows = stmt
            .query_map(
                rusqlite::params![
                    mob_id,
                    IDENTITY_ROTATION_KEY_PREFIX,
                    key_range_end(IDENTITY_ROTATION_KEY_PREFIX)
                ],
                |row| row.get::<_, String>(0),
            )
            .map_err(|err| MetadataStoreError::Io(format!("query: {err}")))?;
        let mut intents = Vec::new();
        for row in rows {
            let value = row.map_err(|err| MetadataStoreError::Io(format!("row: {err}")))?;
            intents.push(decode_identity_record(value.as_bytes())?);
        }
        Ok(intents)
    }

    async fn set_identity_rotation_intent(
        &self,
        intent: &IdentityRotationIntent,
    ) -> Result<(), MetadataStoreError> {
        let value = encode_identity_record(intent)?;
        let key = format!("{IDENTITY_ROTATION_KEY_PREFIX}{}", intent.identity);
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO meta_metadata (mob_id, key, value) VALUES (?1, ?2, ?3) \
             ON CONFLICT(mob_id, key) DO UPDATE SET value = excluded.value",
            rusqlite::params![intent.mob_id, key, value],
        )
        .map_err(|err| MetadataStoreError::Io(format!("upsert: {err}")))?;
        Ok(())
    }

    async fn clear_identity_rotation_intent(
        &self,
        mob_id: &str,
        identity: &str,
    ) -> Result<(), MetadataStoreError> {
        let key = format!("{IDENTITY_ROTATION_KEY_PREFIX}{identity}");
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        conn.execute(
            "DELETE FROM meta_metadata WHERE mob_id = ?1 AND key = ?2",
            rusqlite::params![mob_id, key],
        )
        .map_err(|err| MetadataStoreError::Io(format!("delete: {err}")))?;
        Ok(())
    }

    /// A row of the mob under `compaction_floor/<identity>`: kept across
    /// restarts by a store on a file, and for the life of the process by a
    /// store opened in memory ([`SqliteMetadataStore::in_memory`]).
    async fn set_compaction_floor_record(
        &self,
        record: &CompactionFloorRecord,
    ) -> Result<Option<RecordRetention>, MetadataStoreError> {
        let value = encode_identity_record(record)?;
        let key = format!("{COMPACTION_FLOOR_KEY_PREFIX}{}", record.identity);
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO meta_metadata (mob_id, key, value) VALUES (?1, ?2, ?3) \
             ON CONFLICT(mob_id, key) DO UPDATE SET value = excluded.value",
            rusqlite::params![record.mob_id, key, value],
        )
        .map_err(|err| MetadataStoreError::Io(format!("upsert: {err}")))?;
        Ok(Some(self.retention()))
    }

    async fn clear_compaction_floor_record(
        &self,
        mob_id: &str,
        identity: &str,
    ) -> Result<(), MetadataStoreError> {
        let key = format!("{COMPACTION_FLOOR_KEY_PREFIX}{identity}");
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        conn.execute(
            "DELETE FROM meta_metadata WHERE mob_id = ?1 AND key = ?2",
            rusqlite::params![mob_id, key],
        )
        .map_err(|err| MetadataStoreError::Io(format!("delete: {err}")))?;
        Ok(())
    }

    async fn compaction_floor_records(
        &self,
        mob_id: &str,
    ) -> Result<Vec<CompactionFloorRecord>, MetadataStoreError> {
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        // A key range, as the rotation intents are read.
        let mut stmt = conn
            .prepare_cached(
                "SELECT value FROM meta_metadata \
                 WHERE mob_id = ?1 AND key >= ?2 AND key < ?3 ORDER BY key",
            )
            .map_err(|err| MetadataStoreError::Io(format!("prepare: {err}")))?;
        let rows = stmt
            .query_map(
                rusqlite::params![
                    mob_id,
                    COMPACTION_FLOOR_KEY_PREFIX,
                    key_range_end(COMPACTION_FLOOR_KEY_PREFIX)
                ],
                |row| row.get::<_, String>(0),
            )
            .map_err(|err| MetadataStoreError::Io(format!("query: {err}")))?;
        let mut records = Vec::new();
        for row in rows {
            let value = row.map_err(|err| MetadataStoreError::Io(format!("row: {err}")))?;
            records.push(decode_identity_record(value.as_bytes())?);
        }
        Ok(records)
    }

    // The lifecycle projection's cursor and intents are identity records as
    // well: rows under their own keys, read by exact key only.

    async fn lifecycle_projection_cursor(
        &self,
        mob_id: &str,
    ) -> Result<Option<LifecycleProjectionCursor>, MetadataStoreError> {
        self.identity_record_row(mob_id, LIFECYCLE_CURSOR_KEY)?
            .map(|value| decode_identity_record(value.as_bytes()))
            .transpose()
    }

    async fn set_lifecycle_projection_cursor(
        &self,
        cursor: &LifecycleProjectionCursor,
    ) -> Result<(), MetadataStoreError> {
        let value = encode_identity_record(cursor)?;
        self.upsert_identity_record_row(&cursor.mob_id, LIFECYCLE_CURSOR_KEY, &value)
    }

    async fn lifecycle_effect_intent(
        &self,
        mob_id: &str,
        key: &LifecycleIntentKey,
    ) -> Result<Option<LifecycleEffectIntent>, MetadataStoreError> {
        self.identity_record_row(mob_id, &lifecycle_intent_key(key))?
            .map(|value| decode_identity_record(value.as_bytes()))
            .transpose()
    }

    async fn set_lifecycle_effect_intent(
        &self,
        intent: &LifecycleEffectIntent,
    ) -> Result<(), MetadataStoreError> {
        let value = encode_identity_record(intent)?;
        self.upsert_identity_record_row(
            &intent.mob_id,
            &lifecycle_intent_key(&intent.key()),
            &value,
        )
    }

    async fn clear_lifecycle_effect_intent(
        &self,
        mob_id: &str,
        key: &LifecycleIntentKey,
    ) -> Result<(), MetadataStoreError> {
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        conn.execute(
            "DELETE FROM meta_metadata WHERE mob_id = ?1 AND key = ?2",
            rusqlite::params![mob_id, lifecycle_intent_key(key)],
        )
        .map_err(|err| MetadataStoreError::Io(format!("delete: {err}")))?;
        Ok(())
    }

    async fn lifecycle_effect_intents(
        &self,
        mob_id: &str,
    ) -> Result<Vec<LifecycleEffectIntent>, MetadataStoreError> {
        self.identity_record_rows(mob_id, LIFECYCLE_INTENT_KEY_PREFIX)?
            .iter()
            .map(|value| decode_identity_record(value.as_bytes()))
            .collect()
    }

    async fn record_lifecycle_effect_failure(
        &self,
        failure: &LifecycleEffectFailure,
    ) -> Result<(), MetadataStoreError> {
        let value = encode_identity_record(failure)?;
        self.upsert_identity_record_row(&failure.mob_id, &lifecycle_failure_key(failure), &value)
    }

    async fn lifecycle_effect_failures(
        &self,
        mob_id: &str,
        skip: usize,
        limit: usize,
    ) -> Result<Vec<LifecycleEffectFailure>, MetadataStoreError> {
        let failures = self.lifecycle_effect_failures_of(mob_id)?;
        Ok(failures.into_iter().skip(skip).take(limit).collect())
    }

    async fn prune_lifecycle_effect_failures(
        &self,
        mob_id: &str,
        keep: usize,
    ) -> Result<usize, MetadataStoreError> {
        let failures = self.lifecycle_effect_failures_of(mob_id)?;
        let older = failures.len().saturating_sub(keep);
        if older == 0 {
            return Ok(0);
        }
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        let transaction = conn
            .unchecked_transaction()
            .map_err(|err| MetadataStoreError::Io(format!("begin: {err}")))?;
        for failure in &failures[..older] {
            transaction
                .execute(
                    "DELETE FROM meta_metadata WHERE mob_id = ?1 AND key = ?2",
                    rusqlite::params![mob_id, lifecycle_failure_key(failure)],
                )
                .map_err(|err| MetadataStoreError::Io(format!("delete: {err}")))?;
        }
        transaction
            .commit()
            .map_err(|err| MetadataStoreError::Io(format!("commit: {err}")))?;
        Ok(older)
    }

    async fn clear_lifecycle_effect_failure(
        &self,
        mob_id: &str,
        generation: u64,
        effect: LifecycleEffectKind,
        identity: &str,
    ) -> Result<(), MetadataStoreError> {
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        conn.execute(
            "DELETE FROM meta_metadata WHERE mob_id = ?1 AND key = ?2",
            rusqlite::params![
                mob_id,
                lifecycle_failure_key_of(generation, effect, identity)
            ],
        )
        .map_err(|err| MetadataStoreError::Io(format!("delete: {err}")))?;
        Ok(())
    }

    /// Every record of a mob is a row under its id, so they go in one
    /// statement. Realm documents are rows under the empty id, which names
    /// no mob.
    async fn release_mob_records(
        &self,
        mob_id: &str,
    ) -> Result<MobRecordsRelease, MetadataStoreError> {
        if mob_id.is_empty() {
            return Ok(MobRecordsRelease::Released { records: 0 });
        }
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        let records = conn
            .execute(
                "DELETE FROM meta_metadata WHERE mob_id = ?1",
                rusqlite::params![mob_id],
            )
            .map_err(|err| MetadataStoreError::Io(format!("delete: {err}")))?;
        Ok(MobRecordsRelease::Released {
            records: u64::try_from(records).unwrap_or(u64::MAX),
        })
    }

    /// Kept in the store's file across restarts; a store opened in memory
    /// ([`SqliteMetadataStore::in_memory`]) keeps them for the process.
    fn realm_document_retention(&self) -> Option<RecordRetention> {
        Some(self.retention())
    }

    async fn realm_document(&self, key: &str) -> Result<Option<String>, MetadataStoreError> {
        if key == crate::gating_persistence::GATING_STATE_DOCUMENT {
            return approval_rows::document(self);
        }
        self.identity_record_row(REALM_DOCUMENT_MOB_ID, &realm_document_row_key(key))
    }

    async fn set_realm_document(
        &self,
        key: &str,
        document: Option<&str>,
    ) -> Result<(), MetadataStoreError> {
        if key == crate::gating_persistence::GATING_STATE_DOCUMENT {
            return approval_rows::replace(self, approval_rows::Expected::Any, document)
                .map(|_| ());
        }
        let row_key = realm_document_row_key(key);
        let Some(document) = document else {
            let _fence = self.operation_fence()?;
            let conn = self.lock_conn()?;
            conn.execute(
                "DELETE FROM meta_metadata WHERE mob_id = ?1 AND key = ?2",
                rusqlite::params![REALM_DOCUMENT_MOB_ID, row_key],
            )
            .map_err(|err| MetadataStoreError::Io(format!("delete: {err}")))?;
            return Ok(());
        };
        self.upsert_identity_record_row(REALM_DOCUMENT_MOB_ID, &row_key, document)
    }

    async fn compare_exchange_realm_document(
        self: std::sync::Arc<Self>,
        key: &str,
        expected: Option<std::sync::Arc<str>>,
        replacement: std::sync::Arc<str>,
    ) -> Result<bool, MetadataStoreError> {
        if key == crate::gating_persistence::GATING_STATE_DOCUMENT {
            return tokio::task::spawn_blocking(move || {
                approval_rows::replace(
                    &self,
                    approval_rows::Expected::Exact(expected.as_deref()),
                    Some(&replacement),
                )
            })
            .await
            .map_err(|err| MetadataStoreError::Io(format!("approval writer stopped: {err}")))?;
        }
        let row_key = realm_document_row_key(key);
        // The fence and the SQLite busy timeout can both block. Keep
        // them on the blocking pool, outside the module owner.
        tokio::task::spawn_blocking(move || {
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        let changed = match expected {
            Some(expected) => conn.execute(
                "UPDATE meta_metadata SET value = ?3 WHERE mob_id = ?1 AND key = ?2 AND value = ?4",
                rusqlite::params![REALM_DOCUMENT_MOB_ID,row_key,replacement.as_ref(),expected.as_ref()],
            ),
            None => conn.execute(
                "INSERT INTO meta_metadata (mob_id,key,value) VALUES (?1,?2,?3) ON CONFLICT(mob_id,key) DO NOTHING",
                rusqlite::params![REALM_DOCUMENT_MOB_ID,row_key,replacement.as_ref()],
            ),
        }.map_err(|error|MetadataStoreError::Io(format!("replace realm document: {error}")))?;
        Ok(changed == 1)
        }).await.map_err(|err|MetadataStoreError::Io(format!("approval writer stopped: {err}")))?
    }

    async fn realm_document_keys(&self, prefix: &str) -> Result<Vec<String>, MetadataStoreError> {
        let row_prefix = realm_document_row_key(prefix);
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        // A compare of each key's start, not LIKE (keys may carry `_` and
        // `%`); the realm documents' own `mob_id` keeps it to their rows.
        let mut stmt = conn
            .prepare_cached(
                "SELECT key FROM meta_metadata WHERE mob_id = ?1 AND substr(key, 1, ?2) = ?3",
            )
            .map_err(|err| MetadataStoreError::Io(format!("prepare: {err}")))?;
        let rows = stmt
            .query_map(
                rusqlite::params![
                    REALM_DOCUMENT_MOB_ID,
                    row_prefix.chars().count(),
                    row_prefix
                ],
                |row| row.get::<_, String>(0),
            )
            .map_err(|err| MetadataStoreError::Io(format!("query: {err}")))?;
        let mut keys = Vec::new();
        for row in rows {
            let row_key = row.map_err(|err| MetadataStoreError::Io(format!("row: {err}")))?;
            if let Some(key) = row_key.strip_prefix(REALM_DOCUMENT_KEY_PREFIX) {
                keys.push(key.to_string());
            }
        }
        Ok(keys)
    }
}

impl SqliteMetadataStore {
    /// Every lifecycle effect failure of `mob_id`, in the order
    /// [`PersistentMetadataStore::lifecycle_effect_failures`] reads them:
    /// the rows under every failure prefix.
    fn lifecycle_effect_failures_of(
        &self,
        mob_id: &str,
    ) -> Result<Vec<LifecycleEffectFailure>, MetadataStoreError> {
        let mut failures = Vec::new();
        for prefix in [
            LIFECYCLE_FAILURE_KEY_PREFIX,
            LIFECYCLE_HARVEST_FAILURE_KEY_PREFIX,
            LIFECYCLE_SCOPE_FAILURE_KEY_PREFIX,
        ] {
            for value in self.identity_record_rows(mob_id, prefix)? {
                failures.push(decode_identity_record::<LifecycleEffectFailure>(
                    value.as_bytes(),
                )?);
            }
        }
        failures.sort_by(lifecycle_effect_failure_order);
        Ok(failures)
    }

    /// The values of the `meta_metadata` rows of `mob_id` whose key starts
    /// with `prefix` (a key prefix ending with `/`), in key order.
    fn identity_record_rows(
        &self,
        mob_id: &str,
        prefix: &str,
    ) -> Result<Vec<String>, MetadataStoreError> {
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        // A key range, not LIKE (identities may carry `_` and `%`) nor a
        // compare of each key's start, which no index serves.
        let mut stmt = conn
            .prepare_cached(
                "SELECT value FROM meta_metadata \
                 WHERE mob_id = ?1 AND key >= ?2 AND key < ?3 ORDER BY key",
            )
            .map_err(|err| MetadataStoreError::Io(format!("prepare: {err}")))?;
        let rows = stmt
            .query_map(
                rusqlite::params![mob_id, prefix, key_range_end(prefix)],
                |row| row.get::<_, String>(0),
            )
            .map_err(|err| MetadataStoreError::Io(format!("query: {err}")))?;
        let mut values = Vec::new();
        for row in rows {
            values.push(row.map_err(|err| MetadataStoreError::Io(format!("row: {err}")))?);
        }
        Ok(values)
    }

    /// The value of the `meta_metadata` row `key` of `mob_id`, if any.
    fn identity_record_row(
        &self,
        mob_id: &str,
        key: &str,
    ) -> Result<Option<String>, MetadataStoreError> {
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT value FROM meta_metadata WHERE mob_id = ?1 AND key = ?2",
            rusqlite::params![mob_id, key],
            |row| row.get::<_, String>(0),
        )
        .map(Some)
        .or_else(|err| match err {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(MetadataStoreError::Io(format!("query: {other}"))),
        })
    }

    /// Record (or replace) the `meta_metadata` row `key` of `mob_id`.
    fn upsert_identity_record_row(
        &self,
        mob_id: &str,
        key: &str,
        value: &str,
    ) -> Result<(), MetadataStoreError> {
        let _fence = self.operation_fence()?;
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO meta_metadata (mob_id, key, value) VALUES (?1, ?2, ?3) \
             ON CONFLICT(mob_id, key) DO UPDATE SET value = excluded.value",
            rusqlite::params![mob_id, key, value],
        )
        .map_err(|err| MetadataStoreError::Io(format!("upsert: {err}")))?;
        Ok(())
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn labels(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    #[tokio::test]
    async fn set_and_get_mob_labels() {
        let table = RuntimeMetadataTable::new();
        let scope = MetadataScope::Mob("mob-a".to_string());
        table
            .set_labels(scope.clone(), labels(&[("repo", "agents"), ("env", "dev")]))
            .await;
        let got = table.get_labels(&scope).await;
        assert_eq!(got.get("repo").map(String::as_str), Some("agents"));
        assert_eq!(got.get("env").map(String::as_str), Some("dev"));
    }

    #[tokio::test]
    async fn set_replaces_rather_than_merges() {
        let table = RuntimeMetadataTable::new();
        let scope = MetadataScope::Mob("mob-a".to_string());
        table
            .set_labels(scope.clone(), labels(&[("a", "1"), ("b", "2")]))
            .await;
        table.set_labels(scope.clone(), labels(&[("a", "9")])).await;
        let got = table.get_labels(&scope).await;
        assert_eq!(got.len(), 1);
        assert_eq!(got.get("a").map(String::as_str), Some("9"));
        assert!(!got.contains_key("b"));
    }

    #[tokio::test]
    async fn delete_clears_entry() {
        let table = RuntimeMetadataTable::new();
        let scope = MetadataScope::Run("mob-a".to_string(), "run-1".to_string());
        table.set_labels(scope.clone(), labels(&[("k", "v")])).await;
        let prev = table.delete_labels(&scope).await;
        assert_eq!(prev.unwrap().get("k").map(String::as_str), Some("v"));
        let after = table.get_labels(&scope).await;
        assert!(after.is_empty());
    }

    #[tokio::test]
    async fn empty_set_clears_entry() {
        let table = RuntimeMetadataTable::new();
        let scope = MetadataScope::Mob("mob-a".to_string());
        table.set_labels(scope.clone(), labels(&[("k", "v")])).await;
        table.set_labels(scope.clone(), BTreeMap::new()).await;
        assert!(table.get_labels(&scope).await.is_empty());
    }

    #[tokio::test]
    async fn list_returns_mob_and_run_entries() {
        let table = RuntimeMetadataTable::new();
        let mob_scope = MetadataScope::Mob("mob-a".to_string());
        let run_scope = MetadataScope::Run("mob-a".to_string(), "run-1".to_string());
        let other_run = MetadataScope::Run("mob-b".to_string(), "run-1".to_string());
        table
            .set_labels(mob_scope.clone(), labels(&[("env", "dev")]))
            .await;
        table
            .set_labels(run_scope.clone(), labels(&[("trace", "abc")]))
            .await;
        table
            .set_labels(other_run, labels(&[("trace", "xyz")]))
            .await;

        let entries = table.list_labels_for_mob("mob-a").await;
        assert_eq!(entries.len(), 2);
        let scopes: Vec<&MetadataScope> = entries.iter().map(|(s, _)| s).collect();
        assert!(scopes.contains(&&mob_scope));
        assert!(scopes.contains(&&run_scope));
    }

    // ----- PersistentMetadataStore tests --------------------------------

    #[tokio::test]
    async fn in_memory_persistent_store_round_trip() {
        let store = InMemoryMetadataStore::new();
        assert_eq!(
            store.get_subscription_cursor("mob-a").await.unwrap(),
            None,
            "fresh store should have no cursor",
        );
        store.set_subscription_cursor("mob-a", 42).await.unwrap();
        assert_eq!(
            store.get_subscription_cursor("mob-a").await.unwrap(),
            Some(42),
        );
        // Per-mob isolation.
        assert_eq!(store.get_subscription_cursor("mob-b").await.unwrap(), None,);
    }

    #[tokio::test]
    async fn in_memory_persistent_store_overwrite() {
        let store = InMemoryMetadataStore::new();
        store.set_subscription_cursor("m", 1).await.unwrap();
        store.set_subscription_cursor("m", 2).await.unwrap();
        assert_eq!(store.get_subscription_cursor("m").await.unwrap(), Some(2),);
    }

    #[tokio::test]
    async fn sqlite_persistent_store_round_trip() {
        let store = SqliteMetadataStore::in_memory().unwrap();
        assert_eq!(store.get_subscription_cursor("mob-a").await.unwrap(), None,);
        store.set_subscription_cursor("mob-a", 1234).await.unwrap();
        assert_eq!(
            store.get_subscription_cursor("mob-a").await.unwrap(),
            Some(1234),
        );
        // Overwrite via UPSERT.
        store.set_subscription_cursor("mob-a", 9999).await.unwrap();
        assert_eq!(
            store.get_subscription_cursor("mob-a").await.unwrap(),
            Some(9999),
        );
        // Per-mob isolation.
        store.set_subscription_cursor("mob-b", 5).await.unwrap();
        assert_eq!(
            store.get_subscription_cursor("mob-a").await.unwrap(),
            Some(9999),
        );
        assert_eq!(
            store.get_subscription_cursor("mob-b").await.unwrap(),
            Some(5),
        );
    }

    #[tokio::test]
    async fn sqlite_store_persists_across_handles() {
        // The whole point of SQLite-backed persistence: a fresh handle to
        // the same DB sees writes from the previous handle. We can't drop
        // and reopen an in-memory DB (it disappears with the connection),
        // so write to a tempfile, drop, reopen.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meta-metadata.sqlite");
        {
            let store = SqliteMetadataStore::open(&path).unwrap();
            store.set_subscription_cursor("mob-x", 7777).await.unwrap();
        }
        // Reopen.
        let store = SqliteMetadataStore::open(&path).unwrap();
        assert_eq!(
            store.get_subscription_cursor("mob-x").await.unwrap(),
            Some(7777),
            "cursor should survive handle drop",
        );
    }

    #[tokio::test]
    async fn fresh_store_stamps_meta_metadata_domain() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meta-metadata.sqlite");
        let store = SqliteMetadataStore::open(&path).unwrap();
        store.set_subscription_cursor("mob-a", 1).await.unwrap();
        let probe = Connection::open(&path).unwrap();
        assert_eq!(
            meerkat_sqlite::domain_version(&probe, "meta-metadata").unwrap(),
            Some(1)
        );
    }

    fn tool_record(mob_id: &str, identity: &str, record_revision: u64) -> IdentityToolRecord {
        IdentityToolRecord {
            mob_id: mob_id.to_string(),
            identity: identity.to_string(),
            session_id: meerkat_core::types::SessionId::new(),
            tools: vec!["fetch".to_string(), "search".to_string()],
            record_revision,
            published_at_ms: 1_700_000_000_000,
        }
    }

    fn rotation(mob_id: &str, identity: &str) -> IdentityRotationIntent {
        IdentityRotationIntent {
            mob_id: mob_id.to_string(),
            identity: identity.to_string(),
            verb: "reset".to_string(),
            from_generation: Some(3),
            recorded_at_ms: 1_700_000_000_000,
        }
    }

    /// A tool record stored before its counter was renamed still reads: its
    /// `generation` is the record's revision.
    #[test]
    fn a_tool_record_stored_with_its_earlier_counter_name_still_reads() {
        let session_id = meerkat_core::types::SessionId::new();
        let stored = serde_json::json!({
            "v": IDENTITY_RECORD_VERSION,
            "mob_id": "mob-a",
            "identity": "personal:alice",
            "session_id": session_id.to_string(),
            "tools": ["fetch"],
            "generation": 7,
            "published_at_ms": 1_700_000_000_000_u64,
        });
        let record: IdentityToolRecord =
            decode_identity_record(stored.to_string().as_bytes()).expect("the record reads");
        assert_eq!(record.record_revision, 7);
        assert_eq!(record.session_id, session_id);
        let reencoded = encode_identity_record(&record).expect("the record encodes");
        assert!(
            reencoded.contains("\"record_revision\":7"),
            "a record is written under its current name: {reencoded}"
        );
    }

    /// What a row finds a store keeps under `mob_id`, by kind of record:
    /// whether it has a subscription cursor, how many idle-retirement
    /// opt-ins, whether `identity` has a tool record, how many rotation
    /// intents, whether it has a lifecycle cursor, how many lifecycle
    /// intents and how many lifecycle failures.
    async fn kept_under(
        store: &dyn PersistentMetadataStore,
        mob_id: &str,
        identity: &str,
    ) -> (bool, usize, bool, usize, bool, usize, usize) {
        (
            store
                .get_subscription_cursor(mob_id)
                .await
                .unwrap()
                .is_some(),
            store
                .load_member_idle_retire_overrides()
                .await
                .unwrap()
                .iter()
                .filter(|record| record.mob_id == mob_id)
                .count(),
            store
                .identity_tool_record(mob_id, identity)
                .await
                .unwrap()
                .is_some(),
            store
                .load_identity_rotation_intents(mob_id)
                .await
                .unwrap()
                .len(),
            store
                .lifecycle_projection_cursor(mob_id)
                .await
                .unwrap()
                .is_some(),
            store.lifecycle_effect_intents(mob_id).await.unwrap().len(),
            store
                .lifecycle_effect_failures(mob_id, 0, 16)
                .await
                .unwrap()
                .len(),
        )
    }

    /// The release of a destroyed mob's records removes every record the
    /// store keeps under that mob's id, of every kind, and nothing else:
    /// another mob's records of each kind and the realm's documents stay.
    /// It answers how many records went; a second release finds none, and
    /// an empty id, which names no mob, removes nothing.
    #[tokio::test]
    async fn the_release_of_a_mobs_records_removes_them_all_and_no_other_mobs() {
        use crate::mob_handle_runtime::DelegateIdleRetireOverride;
        const IDENTITY: &str = "personal:alice";
        let dir = tempfile::tempdir().unwrap();
        let sqlite = SqliteMetadataStore::open(dir.path().join("meta.sqlite")).unwrap();
        let memory = InMemoryMetadataStore::new();
        let stores: [&dyn PersistentMetadataStore; 2] = [&sqlite, &memory];
        for store in stores {
            for mob_id in ["mob-gone", "mob-kept"] {
                store.set_subscription_cursor(mob_id, 7).await.unwrap();
                store
                    .set_member_idle_retire_override(&idle_record(
                        mob_id,
                        "helper",
                        &meerkat_core::types::SessionId::new(),
                        DelegateIdleRetireOverride::Disabled,
                    ))
                    .await
                    .unwrap();
                store
                    .set_identity_tool_record(&tool_record(mob_id, IDENTITY, 1))
                    .await
                    .unwrap();
                store
                    .set_identity_rotation_intent(&rotation(mob_id, IDENTITY))
                    .await
                    .unwrap();
                store
                    .set_lifecycle_projection_cursor(&LifecycleProjectionCursor::new(
                        mob_id,
                        "incarnation-1",
                        41,
                        1_700_000_000_000,
                    ))
                    .await
                    .unwrap();
                store
                    .set_lifecycle_effect_intent(&effect_intent(
                        mob_id,
                        IDENTITY,
                        3,
                        LifecycleEffectVerb::Reset,
                    ))
                    .await
                    .unwrap();
                for effect in [
                    LifecycleEffectKind::RetirementHook,
                    LifecycleEffectKind::CompactionHarvest,
                ] {
                    store
                        .record_lifecycle_effect_failure(&LifecycleEffectFailure::new(
                            mob_id,
                            "incarnation-1",
                            12,
                            IDENTITY,
                            3,
                            effect,
                            3,
                            "timed out",
                            1_700_000_000_001,
                        ))
                        .await
                        .unwrap();
                }
            }
            store
                .set_realm_document("log/1", Some("a line"))
                .await
                .unwrap();
            let all = (true, 1, true, 1, true, 1, 2);
            assert_eq!(kept_under(store, "mob-gone", IDENTITY).await, all);

            assert_eq!(
                store.release_mob_records("").await.unwrap(),
                MobRecordsRelease::Released { records: 0 },
                "an empty id names no mob"
            );
            assert_eq!(
                store.release_mob_records("mob-gone").await.unwrap(),
                MobRecordsRelease::Released { records: 8 },
                "every record of the mob went"
            );
            assert_eq!(
                kept_under(store, "mob-gone", IDENTITY).await,
                (false, 0, false, 0, false, 0, 0),
                "nothing is kept under the released mob's id"
            );
            assert_eq!(
                kept_under(store, "mob-kept", IDENTITY).await,
                all,
                "another mob's records stay"
            );
            assert_eq!(
                store.realm_document("log/1").await.unwrap().as_deref(),
                Some("a line"),
                "the realm's documents stay"
            );
            assert_eq!(
                store.release_mob_records("mob-gone").await.unwrap(),
                MobRecordsRelease::Released { records: 0 },
                "a second release finds nothing"
            );
        }
    }

    #[tokio::test]
    async fn a_stale_approval_writer_cannot_replace_a_competing_commit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("authority.sqlite");
        let first: Arc<dyn PersistentMetadataStore> =
            Arc::new(SqliteMetadataStore::open(&path).unwrap());
        let second: Arc<dyn PersistentMetadataStore> =
            Arc::new(SqliteMetadataStore::open(&path).unwrap());
        let local: Arc<dyn PersistentMetadataStore> = Arc::new(InMemoryMetadataStore::new());
        for (a, b) in [(first, second), (local.clone(), local)] {
            let k = "test.approvals";
            let original: Arc<str> = "first".into();
            assert!(
                a.clone()
                    .compare_exchange_realm_document(k, None, original.clone())
                    .await
                    .unwrap()
            );
            assert!(
                !b.clone()
                    .compare_exchange_realm_document(k, None, "duplicate".into())
                    .await
                    .unwrap()
            );
            let (left, right) = tokio::join!(
                a.clone()
                    .compare_exchange_realm_document(k, Some(original.clone()), "left".into()),
                b.clone().compare_exchange_realm_document(
                    k,
                    Some(original.clone()),
                    "right".into()
                ),
            );
            let left = left.unwrap();
            assert_ne!(left, right.unwrap());
            assert!(
                !a.compare_exchange_realm_document(k, Some(original), "stale".into())
                    .await
                    .unwrap()
            );
            assert_eq!(
                b.realm_document(k).await.unwrap().as_deref(),
                Some(if left { "left" } else { "right" })
            );
        }
    }

    /// Realm documents round trip on the in-memory and the SQLite store
    /// alike: written, replaced, listed by prefix (a prefix with `_` and `%`
    /// matches only itself) and removed, beside a mob's records, which they
    /// leave alone. The SQLite ones are durable and survive a reopen; the
    /// in-memory ones last for the process.
    #[tokio::test]
    async fn realm_documents_round_trip_beside_mob_records() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meta.sqlite");
        let sqlite = SqliteMetadataStore::open(&path).unwrap();
        let memory = InMemoryMetadataStore::new();
        assert_eq!(
            sqlite.realm_document_retention(),
            Some(RecordRetention::Durable)
        );
        assert_eq!(
            SqliteMetadataStore::in_memory()
                .unwrap()
                .realm_document_retention(),
            Some(RecordRetention::Process)
        );
        assert_eq!(
            memory.realm_document_retention(),
            Some(RecordRetention::Process)
        );
        let stores: [&dyn PersistentMetadataStore; 2] = [&sqlite, &memory];
        for store in stores {
            store.set_subscription_cursor("", 7).await.unwrap();
            assert_eq!(store.realm_document("log/1").await.unwrap(), None);
            store
                .set_realm_document("log/1", Some("one"))
                .await
                .unwrap();
            store
                .set_realm_document("log/1", Some("first"))
                .await
                .unwrap();
            store
                .set_realm_document("log/2", Some("second"))
                .await
                .unwrap();
            store
                .set_realm_document("log_%/3", Some("other"))
                .await
                .unwrap();
            assert_eq!(
                store.realm_document("log/1").await.unwrap().as_deref(),
                Some("first")
            );
            let mut keys = store.realm_document_keys("log/").await.unwrap();
            keys.sort();
            assert_eq!(keys, vec!["log/1".to_string(), "log/2".to_string()]);
            assert_eq!(
                store.realm_document_keys("log_%/").await.unwrap(),
                vec!["log_%/3".to_string()]
            );
            store.set_realm_document("log/2", None).await.unwrap();
            assert_eq!(store.realm_document("log/2").await.unwrap(), None);
            assert_eq!(
                store.get_subscription_cursor("").await.unwrap(),
                Some(7),
                "a mob's records are left alone"
            );
        }
        drop(sqlite);
        let reopened = SqliteMetadataStore::open(&path).unwrap();
        assert_eq!(
            reopened.realm_document("log/1").await.unwrap().as_deref(),
            Some("first")
        );
    }

    /// R121 and R114: an identity's tool record and rotation intent round
    /// trip per mob, a later record replaces the earlier one, and a cleared
    /// intent is gone, on the in-memory and the SQLite store alike.
    #[tokio::test]
    async fn identity_records_round_trip_per_mob() {
        let dir = tempfile::tempdir().unwrap();
        let sqlite = SqliteMetadataStore::open(dir.path().join("meta.sqlite")).unwrap();
        let memory = InMemoryMetadataStore::new();
        let stores: [&dyn PersistentMetadataStore; 2] = [&sqlite, &memory];
        for store in stores {
            assert_eq!(
                store
                    .identity_tool_record("mob-a", "personal:alice")
                    .await
                    .unwrap(),
                None
            );
            store
                .set_identity_tool_record(&tool_record("mob-a", "personal:alice", 1))
                .await
                .unwrap();
            let newer = tool_record("mob-a", "personal:alice", 2);
            store.set_identity_tool_record(&newer).await.unwrap();
            assert_eq!(
                store
                    .identity_tool_record("mob-a", "personal:alice")
                    .await
                    .unwrap(),
                Some(newer)
            );
            assert_eq!(
                store
                    .identity_tool_record("mob-b", "personal:alice")
                    .await
                    .unwrap(),
                None,
                "records are per mob"
            );

            let intent = rotation("mob-a", "personal:alice");
            store.set_identity_rotation_intent(&intent).await.unwrap();
            store
                .set_identity_rotation_intent(&rotation("mob-b", "personal:bob"))
                .await
                .unwrap();
            assert_eq!(
                store.load_identity_rotation_intents("mob-a").await.unwrap(),
                vec![intent]
            );
            store
                .clear_identity_rotation_intent("mob-a", "personal:alice")
                .await
                .unwrap();
            assert!(
                store
                    .load_identity_rotation_intents("mob-a")
                    .await
                    .unwrap()
                    .is_empty()
            );
            store
                .clear_identity_rotation_intent("mob-a", "personal:alice")
                .await
                .expect("clearing an absent intent is no error");
        }
    }

    fn floor_record(
        mob_id: &str,
        identity: &str,
        floor: u64,
        operation: &str,
    ) -> CompactionFloorRecord {
        CompactionFloorRecord::new(
            mob_id,
            identity,
            std::num::NonZeroU64::new(floor).expect("a floor above zero"),
            operation,
            1_700_000_000_000,
        )
        .with_incarnation(Some("incarnation-1".to_string()))
        .with_seat(Some(4), Some(meerkat_core::types::SessionId::new()))
        .with_asked_after(Some(17))
    }

    /// An identity's compaction floor record round trips per mob on the
    /// SQLite and the in-memory store. Each store says how long it keeps
    /// the record (the SQLite store on a file across restarts; the SQLite
    /// store opened in memory and the in-memory store for the life of the
    /// process), a later record replaces the earlier one, and a store
    /// opened again on the SQLite file reads the record. A cleared record
    /// is gone, clearing an absent one is no error, and a mob's release
    /// removes its records.
    ///
    /// RED before the two stores kept the record: each answered that it
    /// keeps none, and listed none. RED for the SQLite store opened in
    /// memory while it answered as the store on a file does.
    #[tokio::test]
    async fn compaction_floor_records_round_trip_per_mob() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meta.sqlite");
        let sqlite = SqliteMetadataStore::open(&path).unwrap();
        let sqlite_in_memory = SqliteMetadataStore::in_memory().unwrap();
        let memory = InMemoryMetadataStore::new();
        let stores: [(&dyn PersistentMetadataStore, RecordRetention); 3] = [
            (&sqlite, RecordRetention::Durable),
            (&sqlite_in_memory, RecordRetention::Process),
            (&memory, RecordRetention::Process),
        ];
        let earlier = floor_record("mob-a", "personal:alice", 256, "operation-1");
        let later = floor_record("mob-a", "personal:alice", 512, "operation-2");
        let other = floor_record("mob-b", "personal:bob", 256, "operation-3");
        for (store, retention) in stores {
            let kept = (
                store.set_compaction_floor_record(&earlier).await.unwrap(),
                store.set_compaction_floor_record(&later).await.unwrap(),
                store.set_compaction_floor_record(&other).await.unwrap(),
            );
            assert_eq!(
                (
                    kept,
                    store.compaction_floor_records("mob-a").await.unwrap(),
                    store.compaction_floor_records("mob-b").await.unwrap(),
                ),
                (
                    (Some(retention), Some(retention), Some(retention)),
                    vec![later.clone()],
                    vec![other.clone()],
                ),
                "(how long each of three writes says its record is kept, mob-a's records, \
                 mob-b's records)"
            );
        }
        let reopened = SqliteMetadataStore::open(&path).unwrap();
        assert_eq!(
            reopened.compaction_floor_records("mob-a").await.unwrap(),
            vec![later.clone()],
            "mob-a's records as a store opened again on the file reads them"
        );
        let stores: [&dyn PersistentMetadataStore; 2] = [&reopened, &memory];
        for store in stores {
            store
                .clear_compaction_floor_record("mob-a", "personal:alice")
                .await
                .unwrap();
            store
                .clear_compaction_floor_record("mob-a", "personal:alice")
                .await
                .expect("clearing an absent record is no error");
            let released = store.release_mob_records("mob-b").await.unwrap();
            assert_eq!(
                (
                    store.compaction_floor_records("mob-a").await.unwrap(),
                    store.compaction_floor_records("mob-b").await.unwrap(),
                    released,
                ),
                (
                    Vec::new(),
                    Vec::new(),
                    MobRecordsRelease::Released { records: 1 },
                ),
                "(mob-a's records after a clear, mob-b's records after the mob's release, what \
                 the release says went)"
            );
        }
    }

    fn effect_intent(
        mob_id: &str,
        identity: &str,
        generation: u64,
        verb: LifecycleEffectVerb,
    ) -> LifecycleEffectIntent {
        LifecycleEffectIntent::new(
            mob_id,
            "incarnation-1",
            identity,
            generation,
            verb,
            Some(meerkat_core::types::SessionId::new()),
            1_700_000_000_000 + generation,
        )
    }

    /// The lifecycle projection's records are per mob, survive a reopen of
    /// a SQLite store, and an intent is keyed by its identity, the
    /// generation it ends or follows, and its slot: an identity's next
    /// generation is another intent, a fresh life's intent after a
    /// generation is apart from the intent of the step that ended it, and an
    /// identity whose name looks like a key's tail is another one.
    #[tokio::test]
    async fn lifecycle_projection_records_round_trip_per_mob_and_generation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meta.sqlite");
        let sqlite = SqliteMetadataStore::open(&path).unwrap();
        let memory = InMemoryMetadataStore::new();
        let stores: [&dyn PersistentMetadataStore; 2] = [&sqlite, &memory];
        let mut cursor =
            LifecycleProjectionCursor::new("mob-a", "incarnation-1", 41, 1_700_000_000_000);
        cursor.backlog = vec![LifecycleProjectionBacklog::new(7, 12)];
        cursor.uncleared = vec![LifecycleIntentKey::new("personal:alice", 2)];
        let unlisted = effect_intent("mob-a", "personal:alice", 3, LifecycleEffectVerb::Unlisted);
        let deleted = effect_intent("mob-a", "personal:alice", 4, LifecycleEffectVerb::Delete);
        let lookalike = effect_intent("mob-a", "3/personal:alice", 0, LifecycleEffectVerb::Reset);
        let fresh_life = effect_intent("mob-a", "personal:alice", 3, LifecycleEffectVerb::Reset)
            .with_predecessor_retired(true);
        let after_lookalike = effect_intent(
            "mob-a",
            "after/personal:alice",
            3,
            LifecycleEffectVerb::Reset,
        );
        for store in stores {
            assert_eq!(
                store.lifecycle_projection_cursor("mob-a").await.unwrap(),
                None
            );
            store
                .set_lifecycle_projection_cursor(&cursor)
                .await
                .unwrap();
            assert_eq!(
                store.lifecycle_projection_cursor("mob-a").await.unwrap(),
                Some(cursor.clone())
            );
            assert_eq!(
                store.lifecycle_projection_cursor("mob-b").await.unwrap(),
                None,
                "cursors are per mob"
            );
            for intent in [
                &unlisted,
                &deleted,
                &lookalike,
                &fresh_life,
                &after_lookalike,
            ] {
                store.set_lifecycle_effect_intent(intent).await.unwrap();
            }
            assert_eq!(
                store
                    .lifecycle_effect_intent(
                        "mob-a",
                        &LifecycleIntentKey::fresh_life_after("personal:alice", 3)
                    )
                    .await
                    .unwrap(),
                Some(fresh_life.clone()),
                "a fresh life's intent is kept apart from the unlisting's"
            );
            assert_eq!(
                store
                    .lifecycle_effect_intent(
                        "mob-a",
                        &LifecycleIntentKey::new("after/personal:alice", 3)
                    )
                    .await
                    .unwrap(),
                Some(after_lookalike.clone())
            );
            assert_eq!(
                store
                    .lifecycle_effect_intent("mob-a", &LifecycleIntentKey::new("personal:alice", 3))
                    .await
                    .unwrap(),
                Some(unlisted.clone())
            );
            assert_eq!(
                store
                    .lifecycle_effect_intent("mob-a", &LifecycleIntentKey::new("personal:alice", 4))
                    .await
                    .unwrap(),
                Some(deleted.clone())
            );
            assert_eq!(
                store
                    .lifecycle_effect_intent(
                        "mob-a",
                        &LifecycleIntentKey::new("3/personal:alice", 0)
                    )
                    .await
                    .unwrap(),
                Some(lookalike.clone())
            );
            assert_eq!(
                store
                    .lifecycle_effect_intent("mob-b", &LifecycleIntentKey::new("personal:alice", 3))
                    .await
                    .unwrap(),
                None,
                "intents are per mob"
            );
            store
                .clear_lifecycle_effect_intent(
                    "mob-a",
                    &LifecycleIntentKey::new("personal:alice", 3),
                )
                .await
                .unwrap();
            assert_eq!(
                store
                    .lifecycle_effect_intent("mob-a", &LifecycleIntentKey::new("personal:alice", 3))
                    .await
                    .unwrap(),
                None
            );
            assert_eq!(
                store
                    .lifecycle_effect_intent("mob-a", &LifecycleIntentKey::new("personal:alice", 4))
                    .await
                    .unwrap(),
                Some(deleted.clone()),
                "clearing one generation keeps the next"
            );
            assert_eq!(
                store
                    .lifecycle_effect_intent(
                        "mob-a",
                        &LifecycleIntentKey::fresh_life_after("personal:alice", 3)
                    )
                    .await
                    .unwrap(),
                Some(fresh_life.clone()),
                "clearing the unlisting's intent keeps the fresh life's"
            );
            store
                .clear_lifecycle_effect_intent(
                    "mob-a",
                    &LifecycleIntentKey::new("personal:alice", 3),
                )
                .await
                .expect("clearing an absent intent is no error");
        }
        drop(sqlite);
        let reopened = SqliteMetadataStore::open(&path).unwrap();
        assert_eq!(
            reopened.lifecycle_projection_cursor("mob-a").await.unwrap(),
            Some(cursor),
            "the cursor survives a reopen"
        );
        assert_eq!(
            reopened
                .lifecycle_effect_intent("mob-a", &LifecycleIntentKey::new("personal:alice", 4))
                .await
                .unwrap(),
            Some(deleted)
        );
    }

    /// A mob's lifecycle effect intents list with the mob's own only, and
    /// the failures the projection records list oldest first, per mob,
    /// keyed by generation, effect and identity, and survive a reopen.
    #[tokio::test]
    async fn lifecycle_intents_list_and_failures_round_trip_per_mob() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meta.sqlite");
        let sqlite = SqliteMetadataStore::open(&path).unwrap();
        let memory = InMemoryMetadataStore::new();
        let stores: [&dyn PersistentMetadataStore; 2] = [&sqlite, &memory];
        let hook = LifecycleEffectFailure::new(
            "mob-a",
            "incarnation-1",
            12,
            "personal:alice",
            3,
            LifecycleEffectKind::RetirementHook,
            3,
            "timed out",
            1_700_000_000_001,
        )
        .with_session(Some(meerkat_core::types::SessionId::new()));
        let interview = LifecycleEffectFailure::new(
            "mob-a",
            "incarnation-1",
            12,
            "personal:alice",
            3,
            LifecycleEffectKind::ExitInterview,
            3,
            "the queue refused the write",
            1_700_000_000_000,
        );
        let listed_keys = |intents: Vec<LifecycleEffectIntent>| {
            let mut keys = intents
                .iter()
                .map(LifecycleEffectIntent::key)
                .collect::<Vec<_>>();
            keys.sort();
            keys
        };
        for store in stores {
            for intent in [
                effect_intent("mob-a", "personal:alice", 3, LifecycleEffectVerb::Unlisted),
                effect_intent("mob-a", "personal:alice", 3, LifecycleEffectVerb::Delete)
                    .with_predecessor_retired(true),
                effect_intent("mob-a", "personal:bob", 1, LifecycleEffectVerb::RoleMove),
                effect_intent("mob-b", "personal:alice", 3, LifecycleEffectVerb::Reset),
            ] {
                store.set_lifecycle_effect_intent(&intent).await.unwrap();
            }
            let mut listed = store
                .lifecycle_effect_intents("mob-a")
                .await
                .unwrap()
                .into_iter()
                .map(|intent| {
                    (
                        intent.identity.clone(),
                        intent.generation,
                        intent.key().slot,
                        intent.verb,
                    )
                })
                .collect::<Vec<_>>();
            listed.sort_by(|a, b| (&a.0, a.1, a.2).cmp(&(&b.0, b.1, b.2)));
            assert_eq!(
                listed,
                vec![
                    (
                        "personal:alice".to_string(),
                        3,
                        LifecycleIntentSlot::End,
                        LifecycleEffectVerb::Unlisted
                    ),
                    (
                        "personal:alice".to_string(),
                        3,
                        LifecycleIntentSlot::FreshLifeAfter,
                        LifecycleEffectVerb::Delete
                    ),
                    (
                        "personal:bob".to_string(),
                        1,
                        LifecycleIntentSlot::End,
                        LifecycleEffectVerb::RoleMove
                    ),
                ],
                "the listing holds both of an incarnation's intents"
            );
            // Clearing the fresh life's intent leaves the end's, and the
            // listing says so.
            store
                .clear_lifecycle_effect_intent(
                    "mob-a",
                    &LifecycleIntentKey::fresh_life_after("personal:alice", 3),
                )
                .await
                .unwrap();
            assert_eq!(
                listed_keys(store.lifecycle_effect_intents("mob-a").await.unwrap()),
                vec![
                    LifecycleIntentKey::new("personal:alice", 3),
                    LifecycleIntentKey::new("personal:bob", 1),
                ]
            );
            store
                .set_lifecycle_effect_intent(
                    &effect_intent("mob-a", "personal:alice", 3, LifecycleEffectVerb::Delete)
                        .with_predecessor_retired(true),
                )
                .await
                .unwrap();
            store.record_lifecycle_effect_failure(&hook).await.unwrap();
            store
                .record_lifecycle_effect_failure(&interview)
                .await
                .unwrap();
            assert_eq!(
                store
                    .lifecycle_effect_failures("mob-a", 0, usize::MAX)
                    .await
                    .unwrap(),
                vec![interview.clone(), hook.clone()],
                "one record per effect, oldest first"
            );
            assert!(
                store
                    .lifecycle_effect_failures("mob-b", 0, usize::MAX)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
        drop(sqlite);
        let reopened = SqliteMetadataStore::open(&path).unwrap();
        assert_eq!(
            reopened
                .lifecycle_effect_failures("mob-a", 0, usize::MAX)
                .await
                .unwrap(),
            vec![interview, hook],
            "the failures survive a reopen"
        );
        assert_eq!(
            listed_keys(reopened.lifecycle_effect_intents("mob-a").await.unwrap()),
            vec![
                LifecycleIntentKey::new("personal:alice", 3),
                LifecycleIntentKey::fresh_life_after("personal:alice", 3),
                LifecycleIntentKey::new("personal:bob", 1),
            ],
            "both of an incarnation's intents survive a reopen"
        );
    }

    /// A compaction harvest's failure has a key of its own: it is listed and
    /// pruned beside the distillation's failure of the same incarnation, a
    /// clear removes it alone, and its row is outside the prefix the other
    /// failures share, which a build without its kind reads.
    #[tokio::test]
    async fn a_compaction_harvest_failure_keeps_its_own_key_and_clears_alone() {
        let dir = tempfile::tempdir().unwrap();
        let sqlite = SqliteMetadataStore::open(dir.path().join("meta.sqlite")).unwrap();
        let memory = InMemoryMetadataStore::new();
        let stores: [&dyn PersistentMetadataStore; 2] = [&sqlite, &memory];
        let failure = |effect, recorded_at_ms| {
            LifecycleEffectFailure::new(
                "mob-a",
                "incarnation-1",
                7,
                "personal:alice",
                2,
                effect,
                1,
                "failed",
                recorded_at_ms,
            )
        };
        let harvest = failure(LifecycleEffectKind::CompactionHarvest, 1_700_000_000_000);
        let distillation = failure(LifecycleEffectKind::Distillation, 1_700_000_000_001);
        for store in stores {
            store
                .record_lifecycle_effect_failure(&harvest)
                .await
                .unwrap();
            store
                .record_lifecycle_effect_failure(&distillation)
                .await
                .unwrap();
            assert_eq!(
                store
                    .lifecycle_effect_failures("mob-a", 0, usize::MAX)
                    .await
                    .unwrap(),
                vec![harvest.clone(), distillation.clone()],
                "one incarnation's harvest and distillation failures, each under its own key"
            );
            for _ in 0..2 {
                store
                    .clear_lifecycle_effect_failure(
                        "mob-a",
                        2,
                        LifecycleEffectKind::CompactionHarvest,
                        "personal:alice",
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    store
                        .lifecycle_effect_failures("mob-a", 0, usize::MAX)
                        .await
                        .unwrap(),
                    vec![distillation.clone()],
                    "the clear removes the harvest's failure alone, and clearing none is no error"
                );
            }
            store
                .record_lifecycle_effect_failure(&harvest)
                .await
                .unwrap();
            assert_eq!(
                store
                    .prune_lifecycle_effect_failures("mob-a", 1)
                    .await
                    .unwrap(),
                1,
                "a prune counts the harvest's failure among the others"
            );
            assert_eq!(
                store
                    .lifecycle_effect_failures("mob-a", 0, usize::MAX)
                    .await
                    .unwrap(),
                vec![distillation.clone()]
            );
        }
        sqlite
            .record_lifecycle_effect_failure(&harvest)
            .await
            .unwrap();
        let conn = sqlite.lock_conn().unwrap();
        let mut stmt = conn
            .prepare("SELECT key FROM meta_metadata WHERE mob_id = 'mob-a' ORDER BY key")
            .unwrap();
        let keys = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            keys,
            vec![
                "lifecycle_failure/2/distillation/personal:alice".to_string(),
                "lifecycle_harvest_failure/2/personal:alice".to_string(),
            ]
        );
    }

    #[tokio::test]
    async fn scope_failure_survives_reopen_without_entering_older_readers_ranges() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("metadata.sqlite");
        let failure = LifecycleEffectFailure::new(
            "mob-a",
            "incarnation-a",
            3,
            "personal:alice",
            7,
            LifecycleEffectKind::SessionScopeDrop,
            3,
            "unavailable",
            1234,
        );
        {
            let store = SqliteMetadataStore::open(&path).unwrap();
            store
                .record_lifecycle_effect_failure(&failure)
                .await
                .unwrap();
            for prefix in ["lifecycle_failure/", "lifecycle_harvest_failure/"] {
                assert!(
                    store
                        .identity_record_rows("mob-a", prefix)
                        .unwrap()
                        .is_empty()
                );
            }
        }
        let store = SqliteMetadataStore::open(&path).unwrap();
        assert_eq!(
            store
                .lifecycle_effect_failures("mob-a", 0, 10)
                .await
                .unwrap(),
            [failure]
        );
        assert_eq!(
            store
                .prune_lifecycle_effect_failures("mob-a", 0)
                .await
                .unwrap(),
            1
        );
        assert!(
            store
                .lifecycle_effect_failures("mob-a", 0, 10)
                .await
                .unwrap()
                .is_empty()
        );
    }

    /// A mob's lifecycle effect failures read in pages, oldest first, and a
    /// prune keeps the latest of them and leaves another mob's alone. The
    /// identity records read by key range take in the rows under their own
    /// prefix only, whatever sorts right next to it.
    #[tokio::test]
    async fn lifecycle_failures_read_in_pages_and_prune_to_the_latest() {
        let dir = tempfile::tempdir().unwrap();
        let sqlite = SqliteMetadataStore::open(dir.path().join("meta.sqlite")).unwrap();
        let memory = InMemoryMetadataStore::new();
        let stores: [&dyn PersistentMetadataStore; 2] = [&sqlite, &memory];
        let failure = |mob_id: &str, index: u64| {
            LifecycleEffectFailure::new(
                mob_id,
                "incarnation-1",
                index + 1,
                format!("personal:failed-{index}"),
                0,
                LifecycleEffectKind::AfterCreate,
                3,
                "timed out",
                1_700_000_000_000 + index,
            )
        };
        for store in stores {
            for index in (0..5).rev() {
                store
                    .record_lifecycle_effect_failure(&failure("mob-a", index))
                    .await
                    .unwrap();
            }
            store
                .record_lifecycle_effect_failure(&failure("mob-b", 0))
                .await
                .unwrap();
            assert_eq!(
                store
                    .lifecycle_effect_failures("mob-a", 0, 2)
                    .await
                    .unwrap(),
                vec![failure("mob-a", 0), failure("mob-a", 1)]
            );
            assert_eq!(
                store
                    .lifecycle_effect_failures("mob-a", 2, 2)
                    .await
                    .unwrap(),
                vec![failure("mob-a", 2), failure("mob-a", 3)]
            );
            assert_eq!(
                store
                    .lifecycle_effect_failures("mob-a", 4, 2)
                    .await
                    .unwrap(),
                vec![failure("mob-a", 4)]
            );
            assert_eq!(
                store
                    .prune_lifecycle_effect_failures("mob-a", 2)
                    .await
                    .unwrap(),
                3,
                "the three oldest go"
            );
            assert_eq!(
                store
                    .lifecycle_effect_failures("mob-a", 0, usize::MAX)
                    .await
                    .unwrap(),
                vec![failure("mob-a", 3), failure("mob-a", 4)]
            );
            assert_eq!(
                store
                    .prune_lifecycle_effect_failures("mob-a", 2)
                    .await
                    .unwrap(),
                0
            );
            assert_eq!(
                store
                    .lifecycle_effect_failures("mob-b", 0, usize::MAX)
                    .await
                    .unwrap(),
                vec![failure("mob-b", 0)],
                "another mob's failures stay"
            );
        }
        {
            let conn = sqlite.lock_conn().unwrap();
            for key in ["lifecycle_intent", "lifecycle_intent0"] {
                conn.execute(
                    "INSERT INTO meta_metadata (mob_id, key, value) VALUES ('mob-a', ?1, 'none')",
                    rusqlite::params![key],
                )
                .unwrap();
            }
        }
        assert!(
            sqlite
                .lifecycle_effect_intents("mob-a")
                .await
                .unwrap()
                .is_empty(),
            "a row beside the prefix is no intent"
        );
    }

    /// R117, the half this build can prove: the identity records are rows
    /// of the existing `meta_metadata` table under their own key prefixes,
    /// the metadata domain stays at version 1 (no schema change a Meta 0.9.5
    /// would refuse as from the future), and the reads an earlier Meta makes
    /// (its subscription cursor, its idle-retirement opt-ins) never meet
    /// them. The other half, a Meta 0.9.5 binary opening such a store, is the
    /// validation owner's cross-version run.
    #[tokio::test]
    async fn r117_identity_records_leave_the_schema_and_earlier_reads_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meta.sqlite");
        let store = SqliteMetadataStore::open(&path).unwrap();
        store.set_subscription_cursor("mob-a", 7).await.unwrap();
        store
            .set_identity_tool_record(&tool_record("mob-a", "personal:alice", 1))
            .await
            .unwrap();
        store
            .set_identity_rotation_intent(&rotation("mob-a", "personal:alice"))
            .await
            .unwrap();

        let probe = Connection::open(&path).unwrap();
        assert_eq!(
            meerkat_sqlite::domain_version(&probe, "meta-metadata").unwrap(),
            Some(1),
            "no schema change"
        );
        let mut keys = probe
            .prepare("SELECT key FROM meta_metadata WHERE mob_id = 'mob-a' ORDER BY key")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        keys.retain(|key| key != "subscription_cursor");
        assert_eq!(
            keys,
            vec![
                "identity_rotation/personal:alice".to_string(),
                "identity_tools/personal:alice".to_string(),
            ]
        );
        assert_eq!(
            store.get_subscription_cursor("mob-a").await.unwrap(),
            Some(7)
        );
        assert!(
            store
                .load_member_idle_retire_overrides()
                .await
                .unwrap()
                .is_empty(),
            "an earlier Meta's prefix read never meets the identity records"
        );
    }

    /// A pre-ledger file (bare meta_metadata table, no meerkat_schema row)
    /// is refused typed at open with its rows left untouched and no ledger
    /// stamped: pre-ledger corpora are below the mobkit 0.8.8 floor, and the
    /// 0.8.11 reset retired silent pre-floor convergence (this test pinned
    /// that convergence until then).
    #[tokio::test]
    async fn legacy_metadata_file_is_refused_with_rows_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meta-metadata.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE meta_metadata (
                    mob_id TEXT NOT NULL,
                    key    TEXT NOT NULL,
                    value  TEXT NOT NULL,
                    PRIMARY KEY (mob_id, key)
                );
                INSERT INTO meta_metadata (mob_id, key, value)
                    VALUES ('mob-legacy', 'subscription_cursor', '314');",
            )
            .unwrap();
        }
        assert!(
            SqliteMetadataStore::open(&path).is_err(),
            "opening a pre-ledger metadata database must refuse typed: unledgered owned \
             tables are below the mobkit 0.8.8 floor and must never be silently converged"
        );
        let probe = Connection::open(&path).unwrap();
        let preserved: String = probe
            .query_row(
                "SELECT value FROM meta_metadata \
                 WHERE mob_id = 'mob-legacy' AND key = 'subscription_cursor'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            preserved, "314",
            "the refusal must leave legacy rows untouched"
        );
        assert_eq!(
            meerkat_sqlite::domain_version(&probe, "meta-metadata").unwrap(),
            None,
            "a refused open must not stamp the ledger"
        );
    }

    /// The metadata table co-tenants the same database file as meerkat-mob's
    /// MobStorage. The per-file ledger keys strictly by domain, so the two
    /// crates' domains (`mob` and `meta-metadata`) must coexist in one
    /// `meerkat_schema` table without clobbering each other.
    #[tokio::test]
    async fn metadata_and_mob_domains_cotenant_one_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mob.sqlite3");
        let _mob = meerkat_mob::MobStorage::persistent(&path).expect("mob storage");
        let store = SqliteMetadataStore::open(&path).expect("metadata store");
        store.set_subscription_cursor("mob-a", 42).await.unwrap();
        assert_eq!(
            store.get_subscription_cursor("mob-a").await.unwrap(),
            Some(42)
        );
        let probe = Connection::open(&path).unwrap();
        let mob_version = meerkat_sqlite::domain_version(&probe, "mob").unwrap();
        assert!(
            mob_version.is_some_and(|version| version >= 1),
            "meerkat-mob's own domain row must be present: {mob_version:?}"
        );
        assert_eq!(
            meerkat_sqlite::domain_version(&probe, "meta-metadata").unwrap(),
            Some(1),
            "meta's domain row must coexist with meerkat-mob's"
        );
    }

    #[tokio::test]
    async fn run_scope_distinguishes_mobs() {
        let table = RuntimeMetadataTable::new();
        let scope_a = MetadataScope::Run("mob-a".to_string(), "run-1".to_string());
        let scope_b = MetadataScope::Run("mob-b".to_string(), "run-1".to_string());
        table
            .set_labels(scope_a.clone(), labels(&[("k", "a")]))
            .await;
        table
            .set_labels(scope_b.clone(), labels(&[("k", "b")]))
            .await;
        assert_eq!(
            table
                .get_labels(&scope_a)
                .await
                .get("k")
                .map(String::as_str),
            Some("a")
        );
        assert_eq!(
            table
                .get_labels(&scope_b)
                .await
                .get("k")
                .map(String::as_str),
            Some("b")
        );
    }

    fn idle_record(
        mob_id: &str,
        member_id: &str,
        session_id: &meerkat_core::types::SessionId,
        policy: crate::mob_handle_runtime::DelegateIdleRetireOverride,
    ) -> MemberIdleRetireOverrideRecord {
        MemberIdleRetireOverrideRecord {
            mob_id: mob_id.to_string(),
            member_id: member_id.to_string(),
            session_id: session_id.clone(),
            policy,
            recorded_at: chrono::DateTime::from_timestamp(1_790_000_000, 0)
                .expect("fixed timestamp"),
        }
    }

    /// Opt-ins written by one process are read back by the next one against
    /// the same file, bound sessions included, member ids with SQL wildcard
    /// characters included, and other metadata rows (the subscription
    /// cursor) never leak in.
    #[tokio::test]
    async fn sqlite_member_idle_retire_overrides_survive_reopen() {
        use crate::mob_handle_runtime::DelegateIdleRetireOverride;
        use meerkat_core::types::SessionId;

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("metadata.sqlite3");
        let (s1, s2, s3) = (SessionId::new(), SessionId::new(), SessionId::new());
        let fork_child = idle_record(
            "mob-a",
            "fork_child%1",
            &s1,
            DelegateIdleRetireOverride::Seconds(300),
        );
        let helper = idle_record("mob-b", "helper", &s2, DelegateIdleRetireOverride::Disabled);
        let newer_fork_2 = idle_record(
            "mob-a",
            "fork-2",
            &s3,
            DelegateIdleRetireOverride::RuntimeDefault,
        );
        {
            let store = SqliteMetadataStore::open(&path).expect("open metadata store");
            store
                .set_subscription_cursor("mob-a", 7)
                .await
                .expect("cursor");
            store
                .set_member_idle_retire_override(&fork_child)
                .await
                .expect("set fork child");
            store
                .set_member_idle_retire_override(&helper)
                .await
                .expect("set helper");
            let older_fork_2 = idle_record(
                "mob-a",
                "fork-2",
                &s1,
                DelegateIdleRetireOverride::Seconds(5),
            );
            store
                .set_member_idle_retire_override(&older_fork_2)
                .await
                .expect("set fork-2");
            // A later member under the same id replaces the row...
            store
                .set_member_idle_retire_override(&newer_fork_2)
                .await
                .expect("replace fork-2");
            // ...and clearing the OLDER opt-in must not remove the newer one.
            store
                .clear_member_idle_retire_override(&older_fork_2)
                .await
                .expect("clearing a superseded opt-in is not an error");
            let gone = idle_record("mob-b", "gone", &s2, DelegateIdleRetireOverride::Seconds(1));
            store
                .set_member_idle_retire_override(&gone)
                .await
                .expect("set gone");
            store
                .clear_member_idle_retire_override(&gone)
                .await
                .expect("clear gone");
            store
                .clear_member_idle_retire_override(&gone)
                .await
                .expect("clearing an absent opt-in is not an error");
        }

        let reopened = SqliteMetadataStore::open(&path).expect("reopen metadata store");
        assert_eq!(
            reopened
                .load_member_idle_retire_overrides()
                .await
                .expect("load"),
            vec![newer_fork_2, fork_child, helper]
        );
        assert_eq!(
            reopened
                .get_subscription_cursor("mob-a")
                .await
                .expect("cursor"),
            Some(7)
        );
    }

    /// One undecodable row (a policy variant from a newer Meta, say) is
    /// skipped; the rest of the restore still loads.
    #[tokio::test]
    async fn sqlite_member_idle_retire_load_skips_undecodable_rows() {
        use crate::mob_handle_runtime::DelegateIdleRetireOverride;
        use meerkat_core::types::SessionId;

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("metadata.sqlite3");
        let store = SqliteMetadataStore::open(&path).expect("open metadata store");
        let good = idle_record(
            "mob-a",
            "fork-1",
            &SessionId::new(),
            DelegateIdleRetireOverride::Seconds(300),
        );
        store
            .set_member_idle_retire_override(&good)
            .await
            .expect("set good row");
        {
            let conn = store.lock_conn().expect("connection");
            conn.execute(
                "INSERT INTO meta_metadata (mob_id, key, value) VALUES (?1, ?2, ?3)",
                rusqlite::params![
                    "mob-a",
                    member_idle_retire_key("from-the-future"),
                    r#"{"session_id":"not-a-session","policy":"hibernate"}"#
                ],
            )
            .expect("insert undecodable row");
        }
        assert_eq!(
            store
                .load_member_idle_retire_overrides()
                .await
                .expect("load"),
            vec![good]
        );
    }

    #[tokio::test]
    async fn in_memory_member_idle_retire_overrides_set_replace_and_clear() {
        use crate::mob_handle_runtime::DelegateIdleRetireOverride;
        use meerkat_core::types::SessionId;

        let store = InMemoryMetadataStore::new();
        let (s1, s2) = (SessionId::new(), SessionId::new());
        let kept = idle_record(
            "mob-a",
            "fork-1",
            &s1,
            DelegateIdleRetireOverride::Seconds(300),
        );
        store
            .set_member_idle_retire_override(&kept)
            .await
            .expect("set");
        let older = idle_record(
            "mob-a",
            "fork-2",
            &s1,
            DelegateIdleRetireOverride::Seconds(5),
        );
        let newer = idle_record(
            "mob-a",
            "fork-2",
            &s2,
            DelegateIdleRetireOverride::RuntimeDefault,
        );
        store
            .set_member_idle_retire_override(&older)
            .await
            .expect("set");
        store
            .set_member_idle_retire_override(&newer)
            .await
            .expect("replace");
        store
            .clear_member_idle_retire_override(&older)
            .await
            .expect("stale clear");
        let mut loaded = store
            .load_member_idle_retire_overrides()
            .await
            .expect("load");
        loaded.sort_by(|a, b| a.member_id.cmp(&b.member_id));
        assert_eq!(loaded, vec![kept.clone(), newer.clone()]);
        store
            .clear_member_idle_retire_override(&newer)
            .await
            .expect("clear");
        assert_eq!(
            store
                .load_member_idle_retire_overrides()
                .await
                .expect("load"),
            vec![kept]
        );
    }

    /// Review of #447: a release deletes a row by its key and the session it
    /// is bound to, whatever version wrote it. A row written by #442 (no
    /// `recorded_at`) or by a build that stored extra fields is deletable; a
    /// row bound to another session (a newer member) is kept.
    #[tokio::test]
    async fn sqlite_member_idle_retire_rows_from_other_versions_are_deletable() {
        use crate::mob_handle_runtime::DelegateIdleRetireOverride;
        use meerkat_core::types::SessionId;

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("metadata.sqlite3");
        let store = SqliteMetadataStore::open(&path).expect("open metadata store");
        let (old_format, new_format, kept) = (SessionId::new(), SessionId::new(), SessionId::new());
        {
            let conn = store.lock_conn().expect("connection");
            for (member, value) in [
                (
                    "written-by-442",
                    format!(r#"{{"session_id":"{old_format}","policy":{{"seconds":300}}}}"#),
                ),
                (
                    "written-with-extras",
                    format!(
                        r#"{{"session_id":"{new_format}","policy":"runtime_default","recorded_at":"2026-09-25T20:00:00Z","carrying":true}}"#
                    ),
                ),
                (
                    "newer-member",
                    format!(r#"{{"session_id":"{kept}","policy":"disabled"}}"#),
                ),
            ] {
                conn.execute(
                    "INSERT INTO meta_metadata (mob_id, key, value) VALUES (?1, ?2, ?3)",
                    rusqlite::params!["mob-a", member_idle_retire_key(member), value],
                )
                .expect("insert row");
            }
        }
        let loaded = store
            .load_member_idle_retire_overrides()
            .await
            .expect("load");
        assert_eq!(loaded.len(), 3, "every version's row decodes: {loaded:?}");
        for record in loaded
            .iter()
            .filter(|record| record.member_id != "newer-member")
        {
            store
                .clear_member_idle_retire_override(record)
                .await
                .expect("clear");
        }
        // A release for a gone instance of `newer-member` keeps the row.
        store
            .clear_member_idle_retire_override(&idle_record(
                "mob-a",
                "newer-member",
                &SessionId::new(),
                DelegateIdleRetireOverride::Disabled,
            ))
            .await
            .expect("stale clear");
        let remaining = store
            .load_member_idle_retire_overrides()
            .await
            .expect("load");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].member_id, "newer-member");
        assert_eq!(remaining[0].session_id, kept);
    }
}
