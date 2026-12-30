//! Session management for Meerkat
//!
//! A session represents a conversation history that can be persisted and resumed.
//!
//! # Performance
//!
//! Sessions use Arc-based copy-on-write for message storage:
//! - `fork()` shares the message buffer (O(1), no clone)
//! - Mutation (push) triggers CoW only when refcount > 1
//! - `push_batch()` adds multiple messages with a single timestamp update

use crate::Provider;
use crate::generated::{session_document, session_persistence_version_authority};
use crate::lifecycle::run_primitive::{TurnMetadataOverride, TurnRequestContext};
use crate::lifecycle::{CoreBoundaryDeliveryWitness, CoreBoundaryStageError, InputId, RunId};
use crate::peer_meta::PeerMeta;
use crate::realtime_transcript::{
    RealtimeTranscriptApplyOutcome, RealtimeTranscriptEvent, RealtimeUserContentIdentity,
    SESSION_REALTIME_TRANSCRIPT_STATE_KEY,
};
use crate::realtime_transcript_revision::{self, SessionRealtimeTranscriptState};
use crate::realtime_transcript_sidecar::{
    PreparedRealtimeTranscriptRebase, RealtimeTranscriptSidecarError,
    RealtimeTranscriptSnapshotReasonV1, SessionRealtimeTranscriptProjection,
};
use crate::service::{MobToolAuthorityContext, SessionError, SessionRestoreRecord};
use crate::session_durable_config_authority;
use crate::time_compat::SystemTime;
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use crate::tool_scope::ToolFilter;
use crate::types::{
    AssistantBlock, BlockAssistantMessage, ContentBlock, ContentInput, Message, SessionId,
    StopReason, ToolDef, ToolName, ToolProvenance, ToolResult, TurnUsage, Usage, UserMessage,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

/// Stable logical lineage selected for session identity and fork semantics.
///
/// This is domain identity only. It carries no persistence, verification, or
/// store-currentness authority.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct SessionLineageId(String);

impl SessionLineageId {
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidSessionLineageId> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(InvalidSessionLineageId);
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn for_session(session_id: &SessionId) -> Self {
        Self(format!("session:{session_id}"))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SessionLineageId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl<'de> Deserialize<'de> for SessionLineageId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidSessionLineageId;

impl std::fmt::Display for InvalidSessionLineageId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("session lineage id must not be empty")
    }
}

impl std::error::Error for InvalidSessionLineageId {}

/// Logical generation inside one session lineage.
///
/// Runtime restarts and store revisions do not change this value.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct SessionGeneration(u64);

impl SessionGeneration {
    pub const INITIAL: Self = Self(0);

    #[must_use]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod abandoned_scan_tests;
#[cfg(test)]
mod activation_places_tests;
mod activation_retirement;
#[cfg(test)]
mod assistant_message_identity_tests;
#[cfg(test)]
mod assistant_rows_pressure_tests;
pub mod context_control;
mod digest_accumulator;
mod guidance;
mod head_metadata;
mod import_0810;
#[cfg(test)]
mod inline_image_externalization_tests;
mod instruction_activation;
#[cfg(test)]
mod instruction_envelope_tests;
mod instruction_target;
#[cfg(test)]
mod instruction_target_tests;
pub mod model_routing_control;
pub mod model_routing_handoff_staging;
mod operator_instructions;
#[cfg(test)]
mod operator_instructions_tests;
#[cfg(test)]
mod reasoning_effort_carrier_tests;
mod system_prompt_update;
mod system_row_prune;
#[cfg(test)]
mod system_row_prune_tests;
mod transcript_history;

pub(crate) use activation_retirement::{ActivationRetirement, with_retired_activation_bodies};
pub use digest_accumulator::TranscriptDigestMidstate;
pub(crate) use digest_accumulator::{TranscriptMessages, TranscriptRowsStamp};
pub use guidance::{
    GuidanceBuildRoad, GuidanceDeferReason, GuidanceRoad, GuidanceRunStartOutcome,
    GuidanceStateError, GuidanceUnavailableReason, ProductGuidance, SessionGuidance,
    SessionGuidanceState, SessionGuidanceStatus,
};
pub use head_metadata::{
    SessionHeadMetadataCell, SessionHeadMetadataCellIdentity, SessionHeadMetadataCellMutation,
    SessionHeadMetadataDigest, SessionHeadMetadataIdentity, SessionHeadMetadataProjection,
    SessionHeadMetadataValueDigest,
};
pub(crate) use import_0810::is_released_checkpoint_metadata_key;
pub use import_0810::{
    ImportedReleased0810Session, Released0810ImportError, Released0810ImportEvidence,
    Released0810ImportReceipt, import_released_0810_session,
    released_0810_transcript_serialized_rows_digest,
};
pub use instruction_activation::{
    ActivationWindow, ForkInstructionPolicy, ForkInstructionRefusal, ForkInstructionRefusalCause,
    INSTRUCTION_ACTIVATION_RENDER_VERSION_V1, InstructionActivationAdmissionErrorCode,
    InstructionActivationDisposition, InstructionActivationError, InstructionActivationErrorCode,
    InstructionActivationExpectation, InstructionActivationKeyState, InstructionActivationMutation,
    InstructionActivationProjectionWitness, InstructionActivationReadPage,
    InstructionActivationReadQuery, InstructionActivationReceipt, InstructionActivationRecord,
    InstructionActivationRequest, MAX_INSTRUCTION_ACTIVATION_LINEAGE_BYTES,
    MAX_INSTRUCTION_BODY_BYTES, RETIRED_INSTRUCTION_RENDER_VERSION_V1,
    inherited_instruction_keys_requiring_activation, materialize_instruction_activation_messages,
    validate_instruction_activation_messages,
};
pub(crate) use instruction_activation::{
    instruction_activation_offsets, instruction_activation_places,
    project_instruction_activation_rows_in_place, refuse_own_retired_activation_head,
    retired_activation_row, superseded_activation_rows,
};
pub(crate) use instruction_target::InstructionFold;
pub use instruction_target::{
    InstructionDeferReason, InstructionLowering, InstructionRecordDisposition,
    InstructionRecordReceipt, InstructionReleaseDisposition, InstructionRunStart,
    InstructionSetErrorCode, InstructionStateError, InstructionTargetOwner,
    InstructionTargetRecord, InstructionTargetRecordSlot, InstructionTargetSlot,
    InstructionWriteDisposition, InstructionWriteError, RunStartInstructionOutcome,
    SessionInstructionChange, SessionInstructionReceipt, SessionInstructionState,
    SessionInstructionWrite,
};
pub use operator_instructions::{
    EffectiveInstructionSlot, EffectiveOperatorInstructions, INSTRUCTION_ENTRY_RENDER_VERSION_V1,
    InstructionActiveRef, InstructionChange, InstructionEffect, InstructionEntryIdentity,
    InstructionEntryKind, InstructionEntryLoweringRefusal, InstructionEntryPlacement,
    InstructionRevision, InstructionSlot, InvalidInstructionRevision,
    MAX_OPERATOR_INSTRUCTION_ACTIVE_BYTES, MAX_OPERATOR_INSTRUCTION_SLOTS,
    OPERATOR_INSTRUCTION_MOB_EVENT_SCHEMA_VERSION, RunStartInstructionApplication,
    effective_operator_instructions, materialize_operator_instruction_messages,
    validate_operator_instruction_messages,
};
pub(crate) use operator_instructions::{
    is_operator_instruction_entry, rows_besides_operator_instruction_entries,
};
pub use system_prompt_update::{
    SystemPromptUpdateError, SystemPromptUpdateRequest, SystemPromptUpdateResult,
    SystemPromptUpdateStatus,
};
pub use system_row_prune::{
    SYSTEM_ROW_PRUNE_REASON_KIND, SystemRowPruneCommit, SystemRowPruneRefusal, SystemRowRef,
};
#[cfg(test)]
pub(crate) use transcript_history::graph::TRANSCRIPT_DIGEST_FORMAT_RELEASED_0810;
pub(crate) use transcript_history::graph::import_released_0810_history;
pub(crate) use transcript_history::validate::validate_transcript_history_state;
use transcript_history::validate::{
    assistant_tool_use_ids, message_role_name, validate_transcript_tool_result_shape,
};
pub use transcript_history::{
    ProvenReleased0810RewriteRemap, RetiredTranscriptGraphBase, RetiredTranscriptPrefix,
    TRANSCRIPT_HISTORY_FORMAT_CURRENT, TranscriptEndpointWitness, TranscriptGraphPrefixAccumulator,
    TranscriptHistoryRetention, TranscriptHistoryState, TranscriptParentAdvance,
    TranscriptRevisionBody, TranscriptRevisionEdge, TranscriptRewriteAuditReceiptBatch,
    TranscriptRewriteCommit, TranscriptRewriteCommits, TranscriptRewriteParentTransition,
    TranscriptRewritePatch, TranscriptRewritePrefixAccumulator, TranscriptRewriteRecord,
    ValidatedTranscriptHistory, ValidatedTranscriptRewriteSuffix,
    extend_transcript_rewrite_prefix_accumulator, remap_proven_released_0810_rewrite_record,
    transcript_history_full_body_materializations, transcript_rewrite_prefix_digest,
};

/// Current session format version.
///
/// The persisted `version` is mandatory and fail-closed: missing or unsupported
/// versions are rejected at the serde boundary by the generated persistence
/// version authority. Declared older versions restore to the current version
/// in memory; new writes use the current version. The exact released 0.8.10
/// envelope crosses only the explicit one-time importer.
pub use crate::generated::session_persistence_version_authority::SESSION_VERSION;

/// The envelope version a document without any operator-instruction fact is
/// written with ([`Session::persisted_envelope_version`]): the released
/// binaries' envelope, so such a document stays byte-identical.
pub use crate::generated::session_persistence_version_authority::SESSION_ENVELOPE_BASELINE_VERSION;

/// Current `SessionMetadata` schema version. Distinct from `SESSION_VERSION`
/// so `SessionMetadata` can evolve independently of the Session envelope.
///
/// Mandatory and fail-closed on read, same contract as `SESSION_VERSION`.
pub use crate::generated::session_persistence_version_authority::SESSION_METADATA_SCHEMA_VERSION;

/// Current session format version accepted by generated persistence authority.
pub fn session_version() -> u32 {
    session_persistence_version_authority::session_envelope_version()
}

/// Current `SessionMetadata` schema version accepted by generated persistence authority.
pub fn session_metadata_schema_version() -> u32 {
    session_persistence_version_authority::session_metadata_schema_version()
}

/// Typed transcript replacement used to create an edited fork.
///
/// Replacements never mutate the source session in place. The owning service
/// applies this to a forked prefix, producing a new `SessionId`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TranscriptReplacement {
    /// Replace the addressed message with a full canonical message.
    Message { message: Message },
    /// Replace one user-message content block.
    UserContentBlock {
        block_index: usize,
        block: ContentBlock,
    },
    /// Replace one block in a block-assistant message.
    AssistantBlock {
        block_index: usize,
        block: AssistantBlock,
    },
    /// Replace one content block inside one tool-result payload.
    ToolResultContentBlock {
        result_index: usize,
        block_index: usize,
        block: ContentBlock,
    },
}

/// Session metadata key for the typed transcript revision graph head.
pub const SESSION_TRANSCRIPT_HISTORY_STATE_KEY: &str = "session_transcript_history_state_v1";

/// Rolling identity of the exact ordered rewrite-commit
/// prefix represented by this session.
///
/// Kept outside the bulky graph value so a head-canonical cold read can prove
/// replay coverage from the small head row without materializing commit
/// history. Typed graph writers update it atomically with the graph.
pub const SESSION_TRANSCRIPT_REWRITE_PREFIX_AUTHORITY_KEY: &str =
    "session_transcript_rewrite_prefix_authority_v1";

/// A concrete transcript span selected for same-session rewrite.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TranscriptRewriteSelection {
    /// Pre-semantic-marker range retained for source/API compatibility and
    /// decoding prior durable records. New commits canonicalize this input to
    /// [`TranscriptRewriteSelection::EditMessageRange`] before persistence.
    MessageRange { start: usize, end: usize },
    /// Current typed ordinary-edit semantic.
    EditMessageRange { range: TranscriptEditRewriteRange },
    /// Replace a full transcript from a core-validated compaction rebuild.
    ///
    /// The range payload has no public constructor. New values are minted only
    /// by the validated compaction path; deserialization exists solely for the
    /// durable transcript graph and is revalidated against its retained bodies.
    CompactionMessageRange { range: CompactionRewriteRange },
}

/// Opaque current-format range carried by an ordinary transcript edit.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct TranscriptEditRewriteRange {
    start: usize,
    end: usize,
}

/// Opaque range carried by the typed compaction rewrite semantic.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CompactionRewriteRange {
    start: usize,
    end: usize,
}

/// Canonical semantic class of a transcript rewrite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptRewriteSemantic {
    /// Ordinary same-session edit.
    Edit,
    /// Core-validated context compaction.
    Compaction,
}

impl TranscriptRewriteSelection {
    /// Return the selected half-open message range without exposing the
    /// authority-bearing representation used to classify the rewrite.
    pub fn bounds(&self) -> (usize, usize) {
        match self {
            Self::MessageRange { start, end } => (*start, *end),
            Self::EditMessageRange { range } => (range.start, range.end),
            Self::CompactionMessageRange { range } => (range.start, range.end),
        }
    }

    pub fn semantic(&self) -> TranscriptRewriteSemantic {
        match self {
            Self::MessageRange { .. } | Self::EditMessageRange { .. } => {
                TranscriptRewriteSemantic::Edit
            }
            Self::CompactionMessageRange { .. } => TranscriptRewriteSemantic::Compaction,
        }
    }

    fn into_current_edit_semantic(self) -> Self {
        match self {
            Self::MessageRange { start, end } => Self::EditMessageRange {
                range: TranscriptEditRewriteRange { start, end },
            },
            current => current,
        }
    }

    fn is_legacy_untyped(&self) -> bool {
        matches!(self, Self::MessageRange { .. })
    }

    fn validated_compaction(
        start: usize,
        end: usize,
        _authority: &crate::agent::compact::ValidatedCompactionRewrite,
    ) -> Self {
        Self::CompactionMessageRange {
            range: CompactionRewriteRange { start, end },
        }
    }

    fn migrated_legacy_compaction(start: usize, end: usize) -> Self {
        Self::CompactionMessageRange {
            range: CompactionRewriteRange { start, end },
        }
    }

    #[cfg(test)]
    pub(crate) fn typed_compaction_for_test(start: usize, end: usize) -> Self {
        Self::CompactionMessageRange {
            range: CompactionRewriteRange { start, end },
        }
    }
}

/// Audit annotation carried with a transcript rewrite commit.
///
/// The free-form kind is for review, debugging, and provenance only. It never
/// classifies a rewrite as compaction; [`TranscriptRewriteSelection`] owns that
/// semantic through its opaque typed compaction range.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct TranscriptRewriteReason {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl TranscriptRewriteReason {
    pub fn new(kind: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            note: None,
        }
    }
}

impl std::fmt::Display for TranscriptRewriteReason {
    /// Human-facing projection consumed by revision-list reads. The typed
    /// `{kind, note}` audit value is retained; this rendering is derived only
    /// and never supplies rewrite semantic authority.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.note {
            Some(note) => write!(f, "{}: {note}", self.kind),
            None => f.write_str(&self.kind),
        }
    }
}

/// Invalid typed transcript edit request.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum TranscriptEditError {
    #[error("message index {message_index} out of bounds for {message_count} messages")]
    MessageIndexOutOfBounds {
        message_index: usize,
        message_count: usize,
    },
    #[error("{block_kind} index {block_index} out of bounds for {block_count} blocks")]
    BlockIndexOutOfBounds {
        block_kind: &'static str,
        block_index: usize,
        block_count: usize,
    },
    #[error("replacement expected {expected} at message index {message_index}, found {actual}")]
    MessageRoleMismatch {
        message_index: usize,
        expected: &'static str,
        actual: &'static str,
    },
    #[error("invalid transcript rewrite range {start}..{end} for {message_count} messages")]
    InvalidRewriteRange {
        start: usize,
        end: usize,
        message_count: usize,
    },
    #[error("transcript rewrite does not change transcript revision {revision}")]
    NoOpRewrite { revision: String },
    #[error("transcript rewrite parent revision mismatch: expected {expected}, actual {actual}")]
    RevisionConflict { expected: String, actual: String },
    #[error("transcript history state is malformed: {0}")]
    HistoryStateMalformed(String),
    #[error("invalid transcript shape after rewrite: {0}")]
    InvalidTranscriptShape(String),
    /// The revision belongs to a rewrite occurrence the session's graph has
    /// retired under its history retention bound: its commit and digests
    /// remain, its body does not. Fork, rewind, restore and replay targets
    /// must be at or after `oldest_retained_revision`.
    #[error(
        "transcript revision {revision} was retired with {retired_rewrites} older rewrite(s); the oldest retained revision is {oldest_retained_revision}"
    )]
    TranscriptRevisionRetired {
        revision: String,
        oldest_retained_revision: String,
        retired_rewrites: u64,
    },
    /// A system-row prune ([`Session::prune_system_rows`]) refused the row it
    /// names at `index`, for `cause`; nothing was written.
    #[error("system row prune refused the row at message index {index}: {cause}")]
    SystemRowPruneRefused {
        index: usize,
        cause: SystemRowPruneRefusal,
    },
}

/// What a same-session rewrite commit checks of the instruction rows, beside
/// the shape validation every commit runs.
#[derive(Debug, Clone, Copy)]
enum RewriteCommitGuard<'a> {
    /// A generic rewrite, a keyed prompt update or a restore: every
    /// instruction activation row and operator-instruction entry row keeps
    /// its place, byte for byte.
    Generic,
    /// A system-row prune that retires the superseded activation bodies the
    /// session-document authority authorized: as [`Self::Generic`], except
    /// that each authorized row takes its exact retired form.
    Retiring(&'a ActivationRetirement),
    /// The validated compaction rebuild, bound to the revision its authority
    /// minted; its own validation owns the instruction rows.
    Compaction { expected_revision: &'a str },
}

/// Where the rows of a same-session rewrite replacement come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RewriteReplacementProvenance {
    /// Caller-authored rows: new content, so a supplied assistant occurrence
    /// id is dropped.
    CallerAuthored,
    /// Rows core read from this session's own retained revision: each is the
    /// committed occurrence, so its assistant occurrence id stays.
    RetainedRevision,
}

/// The rows of a transcript revision a session retains, read by core for a
/// restore.
///
/// Only [`Session::retained_transcript_revision_rows`] constructs it, so its
/// rows are the session's own committed rows rather than caller-authored
/// content. [`Session::commit_transcript_revision_restore`] therefore keeps
/// each restored assistant row's `assistant_message_id`, which a generic
/// [`Session::commit_transcript_rewrite`] clears.
#[derive(Debug, Clone)]
pub struct RetainedTranscriptRevisionRows {
    session_id: SessionId,
    revision: String,
    messages: Vec<Message>,
}

impl RetainedTranscriptRevisionRows {
    /// The revision these rows were read from.
    pub fn revision(&self) -> &str {
        &self.revision
    }

    /// The retained rows, in transcript order.
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// Move inline media in the rows into `blob_store`, as persistence does
    /// for every rewrite replacement. Only the media representation changes;
    /// row content and occurrence ids are untouched.
    pub async fn externalize_media(
        &mut self,
        blob_store: &dyn crate::BlobStore,
    ) -> Result<(), crate::blob::BlobStoreError> {
        crate::image_content::externalize_messages_from(blob_store, &mut self.messages, 0).await
    }
}

/// One inline image that [`Session::with_inline_images_externalized`] moved
/// out of a transcript: the bytes a blob store must hold under `blob_id`
/// before the rewritten transcript is persisted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineImagePayload {
    /// [`crate::content_blob_id`] of `media_type` and `data`.
    pub blob_id: crate::BlobId,
    /// The image block's own media type.
    pub media_type: String,
    /// The base64 image bytes.
    pub data: String,
}

/// A session whose transcript names every image it held inline by its
/// content address, and the payloads those addresses name.
#[derive(Debug, Clone)]
pub struct InlineImageExternalization {
    /// The rewritten session.
    pub session: Session,
    /// Each distinct image the rewrite moved out, in first-seen order.
    pub payloads: Vec<InlineImagePayload>,
}

fn canonicalize_digest_image_blocks(blocks: &mut [crate::types::ContentBlock]) {
    for block in blocks.iter_mut() {
        if let crate::types::ContentBlock::Image {
            media_type,
            data: crate::types::ImageData::Inline { data },
        } = block
        {
            // An inline image hydrates from its blob's own bytes, so its
            // content-addressed identity equals the blob id the store minted.
            let blob_id = crate::blob::content_blob_id(media_type, data);
            *block = crate::types::ContentBlock::Image {
                media_type: media_type.clone(),
                data: crate::types::ImageData::Blob { blob_id },
            };
        }
    }
}

/// Normalize opaque JSON payloads before they participate in transcript identity.
///
/// `Session` metadata is buffered through [`serde_json::Value`] on durable
/// ingress. That buffering is allowed to reorder object keys, while
/// [`serde_json::value::RawValue`] otherwise preserves the producer's original
/// spelling. Transcript revisions therefore must bind the JSON value, not its
/// incidental object-key order or whitespace.
fn canonicalize_raw_json_for_digest(
    raw: &serde_json::value::RawValue,
) -> Box<serde_json::value::RawValue> {
    // `RawValue` is constructible only from valid JSON. Preserve the exact
    // payload if that invariant ever changes instead of manufacturing a
    // different transcript identity.
    crate::types::canonicalize_raw_json(raw).unwrap_or_else(|_| raw.to_owned())
}

fn canonicalize_digest_structured_blocks(blocks: &mut [crate::types::ContentBlock]) {
    for block in blocks {
        if let crate::types::ContentBlock::Structured { data } = block {
            *data = canonicalize_raw_json_for_digest(data);
        }
    }
}

/// Canonicalize image payloads to their content-addressed blob identity so the
/// transcript digest is invariant to inline-vs-blob representation.
///
/// The same image hydrated inline for model execution and externalized to a
/// blob for persistence must share one transcript revision; otherwise a live
/// session and its durable snapshot would appear "diverged" purely because of
/// image storage form, and a runtime-backed live session would be discarded as
/// stale mid-turn.
fn canonicalize_message_images_for_digest(messages: &[Message]) -> Vec<Message> {
    let mut canonical = messages.to_vec();
    for message in &mut canonical {
        canonicalize_message_images_for_digest_in_place(message);
    }
    canonical
}

fn canonicalize_message_images_for_digest_in_place(message: &mut Message) {
    match message {
        Message::User(user) => canonicalize_digest_image_blocks(&mut user.content),
        Message::ToolResults { results, .. } => {
            for result in results.iter_mut() {
                canonicalize_digest_image_blocks(&mut result.content);
            }
        }
        Message::SystemNotice(notice) => {
            for block in &mut notice.blocks {
                match block {
                    crate::types::SystemNoticeBlock::Comms { content, .. }
                    | crate::types::SystemNoticeBlock::ExternalEvent { content, .. }
                    | crate::types::SystemNoticeBlock::RuntimeNotice { content, .. } => {
                        canonicalize_digest_image_blocks(content);
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn canonicalize_message_raw_json_for_digest_in_place(message: &mut Message) {
    match message {
        Message::User(user) => canonicalize_digest_structured_blocks(&mut user.content),
        Message::ToolResults { results, .. } => {
            for result in results.iter_mut() {
                canonicalize_digest_structured_blocks(&mut result.content);
            }
        }
        Message::SystemNotice(notice) => {
            for block in &mut notice.blocks {
                match block {
                    crate::types::SystemNoticeBlock::Comms { content, .. }
                    | crate::types::SystemNoticeBlock::ExternalEvent { content, .. }
                    | crate::types::SystemNoticeBlock::RuntimeNotice { content, .. } => {
                        canonicalize_digest_structured_blocks(content);
                    }
                    _ => {}
                }
            }
        }
        Message::BlockAssistant(assistant) => {
            for block in &mut assistant.blocks {
                if let crate::types::AssistantBlock::ToolUse { args, .. } = block {
                    *args = canonicalize_raw_json_for_digest(args);
                }
            }
        }
        _ => {}
    }
}

/// Validate only the compact current graph from a raw slice.
///
/// Released full-body history refuses before body decoding, making this the
/// bounded doctor/diagnostic seam.
pub fn validate_current_persisted_transcript_history_slice(
    bytes: &[u8],
) -> Result<u64, serde_json::Error> {
    let rewrite_count =
        transcript_history::graph::validate_current_transcript_history_slice(bytes)?;
    u64::try_from(rewrite_count).map_err(|_| {
        persisted_session_decode_error("persisted transcript-history occurrence count exceeds u64")
    })
}

/// Shared parsed form of the current transcript-history graph.
///
/// Guards and the per-append head refresh need the TYPED graph; parsing the
/// metadata value is O(graph), and a turn boundary parsed it twice (incoming
/// and previous) plus once more per append. The typed installer caches the
/// exact state it just serialized; readers share it by `Arc`. Every unchecked
/// write to the history key clears the parsed state.
#[derive(Debug, Default)]
pub(crate) struct SharedTranscriptHistoryState {
    inner: std::sync::Mutex<Option<std::sync::Arc<TranscriptHistoryState>>>,
}

impl Clone for SharedTranscriptHistoryState {
    fn clone(&self) -> Self {
        Self {
            inner: std::sync::Mutex::new(self.locked().clone()),
        }
    }
}

impl SharedTranscriptHistoryState {
    fn locked(&self) -> std::sync::MutexGuard<'_, Option<std::sync::Arc<TranscriptHistoryState>>> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn clear(&self) {
        *self.locked() = None;
    }

    fn set(&self, state: std::sync::Arc<TranscriptHistoryState>) {
        *self.locked() = Some(state);
    }

    fn get(&self) -> Option<std::sync::Arc<TranscriptHistoryState>> {
        self.locked().clone()
    }
}

/// Timestamp sentinel used when erasing construction bookkeeping from the
/// digest form. `created_at` always serializes, so a fixed value keeps the
/// canonical bytes deterministic.
fn digest_timestamp_sentinel() -> crate::types::MessageTimestamp {
    chrono::DateTime::<chrono::Utc>::UNIX_EPOCH
}

/// Canonicalize messages to their conversational content before hashing so the
/// transcript revision is a content address, not a construction record.
///
/// Three normalizations compose:
/// - image payloads collapse to their content-addressed blob identity
///   ([`canonicalize_message_images_for_digest`]);
/// - opaque JSON payloads bind their recursively key-sorted value rather than
///   producer spelling, so metadata buffering cannot change a revision;
/// - per-construction bookkeeping is erased: [`TranscriptMessageIdentity`]
///   (run/interaction ids are runtime-binding atoms — a re-created authority
///   re-stamps them), `created_at` timestamps, and the correlation ids of
///   notices (runtime origin, a peer message's delivery id and the delivery
///   it answers). A resume that
///   re-projects the same conversation through a new runtime authority must
///   digest to the same revision as the persisted row, or the append-only save
///   guard strands the session on restart (fails closed with
///   `TranscriptContinuityViolation`).
///
/// Typed semantic facts stay in the digest (`transcript_role`,
/// `render_metadata`, notice kinds and blocks) because changing them changes
/// the transcript's meaning. Inside a block, only correlation handles are
/// erased: a comms notice's delivery id names the delivery a reply capability
/// answers, and its `in_reply_to` names the delivery the sender says it
/// answers. Routing authority lives in the reply capability, not in the
/// transcript. Erasing them keeps the revision stable across versions: a row
/// with the fields digests like the same row without them, as a reader that
/// does not know the fields decodes it.
pub(crate) fn canonicalize_messages_for_digest(messages: &[Message]) -> Vec<Message> {
    let mut canonical = canonicalize_message_images_for_digest(messages);
    for message in &mut canonical {
        canonicalize_message_raw_json_for_digest_in_place(message);
        erase_message_construction_bookkeeping(message);
    }
    canonical
}

/// Frozen semantic projection minted by released 0.8.10 format-2 revisions.
///
/// The one-time importer uses this only while proving predecessor graph
/// identities. Current code must never mint a new revision from it.
pub(crate) fn canonicalize_released_0810_messages_for_digest(messages: &[Message]) -> Vec<Message> {
    let mut canonical = canonicalize_message_images_for_digest(messages);
    for message in &mut canonical {
        erase_message_construction_bookkeeping(message);
    }
    canonical
}

/// Concatenated display and spoken text of one assistant message, the
/// projection a run result repeats.
fn assistant_message_text(message: &crate::types::BlockAssistantMessage) -> String {
    let mut buf = String::new();
    for block in &message.blocks {
        match block {
            crate::types::AssistantBlock::Text { text, .. }
            | crate::types::AssistantBlock::Transcript { text, .. } => buf.push_str(text),
            _ => {}
        }
    }
    buf
}

fn erase_message_construction_bookkeeping(message: &mut Message) {
    match message {
        Message::System(system) => {
            system.created_at = digest_timestamp_sentinel();
        }
        Message::SystemNotice(notice) => {
            notice.created_at = digest_timestamp_sentinel();
            notice.runtime_origin = None;
            // A peer message's delivery id and the delivery it answers are
            // correlation, like the runtime origin: erasing them keeps the
            // revision of a row that carries them equal to the revision a
            // reader computes after dropping the fields (0.9.3 drops unknown
            // notice-block keys on decode), so such a reader still loads the
            // session.
            for block in &mut notice.blocks {
                if let crate::types::SystemNoticeBlock::Comms {
                    delivery_id,
                    in_reply_to,
                    ..
                } = block
                {
                    *delivery_id = None;
                    *in_reply_to = None;
                }
            }
        }
        Message::User(user) => {
            user.identity = crate::types::TranscriptMessageIdentity::default();
            user.created_at = digest_timestamp_sentinel();
        }
        Message::BlockAssistant(assistant) => {
            assistant.identity = crate::types::TranscriptMessageIdentity::default();
            // Occurrence identity is bookkeeping about WHICH commit produced
            // the row, never transcript meaning: revisions, span digests,
            // continuity guards and the provider-cache prefix stay identical
            // with or without it.
            assistant.assistant_message_id = None;
            assistant.created_at = digest_timestamp_sentinel();
        }
        Message::ToolResults { created_at, .. } => {
            *created_at = digest_timestamp_sentinel();
        }
    }
}

/// Per-message projection of [`canonicalize_messages_for_digest`].
///
/// Transcript canonicalization is element-wise, so the identity byte stream a
/// transcript digest hashes is `"[" + json(c(m0)) + "," + json(c(m1)) + ... +
/// "]"`. [`digest_accumulator`] folds exactly these per-message bytes, which
/// is why an incremental midstate reproduces the format-2 digest value
/// unchanged. `canonicalize_messages_for_digest_is_element_wise` pins the
/// equivalence.
pub(crate) fn canonicalize_message_for_digest(message: &Message) -> Message {
    let mut canonical = message.clone();
    canonicalize_message_images_for_digest_in_place(&mut canonical);
    canonicalize_message_raw_json_for_digest_in_place(&mut canonical);
    erase_message_construction_bookkeeping(&mut canonical);
    canonical
}

pub fn transcript_messages_digest(messages: &[Message]) -> Result<String, serde_json::Error> {
    sha256_json_digest(&canonicalize_messages_for_digest(messages))
}

pub(crate) fn validate_fork_transcript_boundary(
    messages: &[Message],
) -> Result<(), TranscriptEditError> {
    validate_transcript_tool_result_shape(messages)
}

/// Canonical byte identity of a transcript prefix used by provider cache
/// authoring and durable fork inheritance.
///
/// Both consumers must bind the same serialization domain. Returning the byte
/// count beside the digest makes an accidental hash-domain substitution fail
/// closed even if a caller happens to supply a digest-shaped string.
pub(crate) fn canonical_transcript_prefix_identity(
    messages: &[Message],
) -> Result<(String, u64), serde_json::Error> {
    let canonical = canonicalize_messages_for_digest(messages);
    let bytes = serde_json::to_vec(&canonical)?;
    let byte_count = u64::try_from(bytes.len()).map_err(|_| {
        <serde_json::Error as serde::ser::Error>::custom(
            "canonical transcript prefix byte count exceeds u64",
        )
    })?;
    let digest = Sha256::digest(&bytes);
    Ok((format!("sha256:{digest:x}"), byte_count))
}

/// Full transcript digest that does NOT bump the content-digest budget
/// counter.
///
/// Reserved for focused meerkat-core unit-test witness cross-checks. Downstream
/// debug/integration builds deliberately do not execute it: verification
/// scaffolding must not turn ordinary runtime work back into O(document).
pub(crate) fn transcript_messages_digest_uncounted(
    messages: &[Message],
) -> Result<String, serde_json::Error> {
    let canonical = canonicalize_messages_for_digest(messages);
    let bytes = serde_json::to_vec(&canonical)?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

fn sha256_json_digest<T: Serialize + ?Sized>(value: &T) -> Result<String, serde_json::Error> {
    crate::digest_observability::record_content_digest_computation();
    let bytes = serde_json::to_vec(value)?;
    crate::digest_observability::record_content_digest_bytes(bytes.len() as u64);
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    Ok(format!("sha256:{out}"))
}

/// A conversation session with full history
///
/// Uses Arc<Vec<Message>> internally for efficient forking (copy-on-write).
/// Process-local session state. The history fields can be reconstructed;
/// the single-use fresh allocation cannot and is never loaded from storage.
///
/// Grouped behind ONE pointer deliberately. `Session` is embedded throughout
/// the agent's nested async state machine, whose futures compose sizes
/// additively, so every inline byte here is paid again at each spawn depth —
/// and the CLI's full-tools spawn runs against a literal 2 MB production stack
/// budget, pinned by
/// `tools_full_with_explicit_auth_binding_can_spawn_within_production_stack_budget`.
/// Holding these caches inline grew `Session` from 136 to 528 bytes and
/// overflowed that stack. None of these fields is serialized.
#[derive(Debug, Default, Clone)]
pub(crate) struct SessionLocalState {
    /// Present only on the original seed and its in-process clones. The
    /// clones share one claim, bound to the ID this allocation generated.
    fresh_allocation: Option<Arc<FreshSessionAllocation>>,
    /// Shared parsed form of the current history graph.
    shared_state: SharedTranscriptHistoryState,
    /// Actor-local authenticated-map baseline and coalesced dirty-key set for
    /// metadata carried out of line by HeadCanonical persistence.
    ///
    /// This is structural continuation state rather than a value cache:
    /// ordinary preparation canonicalizes only changed cells, and a durable
    /// acknowledgement advances the exact sparse-Merkle baseline. Cold
    /// materialization and explicit 0.8.10 activation install a fully verified
    /// snapshot before ordinary delta writes are admitted.
    head_canonical_metadata: head_metadata::SessionHeadMetadataTracker,
    /// The rewrite occurrences the session's durable HeadCanonical head
    /// covers, when one does: set where the session is materialized from that
    /// head and where a HeadCanonical commit is acknowledged on it.
    /// Retirement never passes it, because the next checkpoint proves the
    /// pending rewrite suffix from that head.
    durable_rewrite_count: Option<usize>,
}

/// Process-local evidence that an ID was allocated, not supplied. Only the
/// allocating constructor issues it; holding it is not proof of membership
/// or standing. The actor registry consumes it on successful insertion.
#[doc(hidden)]
#[derive(Debug)]
#[non_exhaustive]
pub struct FreshSessionAllocation {
    id: SessionId,
    available: std::sync::atomic::AtomicBool,
}

impl FreshSessionAllocation {
    /// Claim this allocation once, for its own ID only.
    pub fn claim_for(&self, id: &SessionId) -> bool {
        &self.id == id
            && self
                .available
                .swap(false, std::sync::atomic::Ordering::AcqRel)
    }
}

fn head_canonical_metadata_cell_carries_key(key: &str) -> bool {
    !import_0810::is_released_checkpoint_metadata_key(key)
        && !matches!(
            key,
            SESSION_TRANSCRIPT_HISTORY_STATE_KEY
                | SESSION_TRANSCRIPT_REWRITE_PREFIX_AUTHORITY_KEY
                | SESSION_REALTIME_TRANSCRIPT_STATE_KEY
        )
}

#[cfg(test)]
std::thread_local! {
    /// Per-test-thread observability for exact metadata-value canonicalization.
    ///
    /// The Rust test harness runs independent tests concurrently in one
    /// process. A process-global counter lets unrelated HeadCanonical fixture
    /// construction inflate another test's O(delta) budget, so it cannot
    /// certify how much work the measured caller performed.
    static SESSION_HEAD_METADATA_CANONICALIZATION_COUNT: std::cell::Cell<u64> =
        const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn reset_session_head_metadata_canonicalization_count() {
    SESSION_HEAD_METADATA_CANONICALIZATION_COUNT.set(0);
}

#[cfg(test)]
pub(crate) fn session_head_metadata_canonicalization_count() -> u64 {
    SESSION_HEAD_METADATA_CANONICALIZATION_COUNT.get()
}

#[cfg(test)]
pub(crate) fn record_session_head_metadata_canonicalization() {
    SESSION_HEAD_METADATA_CANONICALIZATION_COUNT.set(
        SESSION_HEAD_METADATA_CANONICALIZATION_COUNT
            .get()
            .saturating_add(1),
    );
}

#[derive(Debug, Clone)]
pub struct Session {
    /// Persisted envelope format version, validated fail-closed on read by
    /// the generated persistence version authority.
    version: u32,
    /// Unique identifier
    id: SessionId,
    /// All messages in order (Arc for CoW on fork) plus the incremental
    /// transcript-digest accumulator that owns them.
    ///
    /// The buffer is deliberately wrapped: [`TranscriptMessages`] exposes no
    /// `DerefMut`, so every message mutation must name one of its typed
    /// mutators, and each mutator states whether the retained digest midstate
    /// survives. That makes the accumulator's invalidation set exhaustive by
    /// construction instead of by convention.
    pub(crate) messages: TranscriptMessages,
    /// When the session was created
    created_at: SystemTime,
    /// When the session was last updated
    updated_at: SystemTime,
    /// Arbitrary metadata
    metadata: serde_json::Map<String, serde_json::Value>,
    /// Typed in-memory realtime reducer projection plus its authenticated
    /// HeadCanonical component-event suffix.
    ///
    /// The accumulated reducer state is deliberately absent from `metadata`
    /// during ordinary operation. WholeBlob serialization injects it only at
    /// that exceptional O(document) representation boundary; HeadCanonical
    /// binds the compact event-prefix authority and persists only new typed
    /// records.
    realtime_transcript: Box<SessionRealtimeTranscriptProjection>,
    /// Process-local allocation receipt, indexes and structural continuation state.
    ///
    /// The transcript and authenticated store projections remain content authority.
    /// These caches accelerate terminal-notice membership, share the already
    /// validated compact graph, and retain the sparse HeadCanonical metadata
    /// baseline.
    local_state: Box<SessionLocalState>,
    /// Whether transcript-history metadata has already crossed a validating,
    /// compacting authority boundary in this in-memory session.
    ///
    /// This is derived cache state only, never persisted authority. Typed
    /// transcript mutations install validated state; deserialization validates
    /// before setting it. Any unchecked history mutation invalidates the cache
    /// so serialization retains the fail-closed corrupt-snapshot contract.
    transcript_history_metadata_validation: TranscriptHistoryMetadataValidation,
    /// Cumulative token usage across all LLM calls in this session
    usage: Usage,
    /// Durable append-only model-routing control history.
    ///
    /// A committed handoff log, not routing authority: the canonical routing
    /// baseline stays owned by generated machine state. Records let a run
    /// request a permanent model change that a later, different owner realizes
    /// once this run has durably committed.
    model_routing_control: Box<model_routing_control::SessionModelRoutingControlHistory>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TranscriptHistoryMetadataValidation {
    Validated,
    RequiresValidation,
}

/// Serde helper for Session serialization (flattens Arc)
#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
struct SessionSerde {
    version: u32,
    id: SessionId,
    messages: Vec<Message>,
    created_at: SystemTime,
    updated_at: SystemTime,
    #[serde(default)]
    metadata: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    usage: Usage,
    #[serde(default)]
    model_routing_control: Vec<model_routing_control::SessionModelRoutingControlRecord>,
}

/// Borrowed serialization view for Session. The persisted shape deliberately
/// stays lockstep with `SessionSerde`, but large transcripts and metadata are
/// streamed directly instead of being deep-cloned before serde sees them.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
struct SessionSerdeRef<'a> {
    version: u32,
    id: &'a SessionId,
    messages: &'a [Message],
    created_at: &'a SystemTime,
    updated_at: &'a SystemTime,
    metadata: &'a serde_json::Map<String, serde_json::Value>,
    usage: &'a Usage,
    #[serde(
        skip_serializing_if = "<[model_routing_control::SessionModelRoutingControlRecord]>::is_empty"
    )]
    model_routing_control: &'a [model_routing_control::SessionModelRoutingControlRecord],
}

/// Borrowed transient WholeBlob metadata overlay.
///
/// The live metadata map never owns the transcript graph or realtime
/// projection. WholeBlob is the one representation that needs those values
/// inline, so this serializer streams the base map and the typed projections
/// into one object without cloning the map or constructing a graph-sized
/// `serde_json::Value` shadow.
struct SessionWholeBlobMetadataRef<'a> {
    base: &'a serde_json::Map<String, serde_json::Value>,
    history: Option<&'a TranscriptHistoryState>,
    realtime: Option<&'a SessionRealtimeTranscriptState>,
}

impl Serialize for SessionWholeBlobMetadataRef<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        use serde::ser::SerializeMap;

        let mut map = serializer.serialize_map(None)?;
        for (key, value) in self.base {
            if key == SESSION_REALTIME_TRANSCRIPT_STATE_KEY
                || (self.history.is_some()
                    && (key == SESSION_TRANSCRIPT_HISTORY_STATE_KEY
                        || key == SESSION_TRANSCRIPT_REWRITE_PREFIX_AUTHORITY_KEY))
            {
                continue;
            }
            map.serialize_entry(key, value)?;
        }
        if let Some(history) = self.history {
            map.serialize_entry(SESSION_TRANSCRIPT_HISTORY_STATE_KEY, history)?;
            map.serialize_entry(
                SESSION_TRANSCRIPT_REWRITE_PREFIX_AUTHORITY_KEY,
                history.rewrite_prefix(),
            )?;
        }
        if let Some(realtime) = self.realtime {
            map.serialize_entry(SESSION_REALTIME_TRANSCRIPT_STATE_KEY, realtime)?;
        }
        map.end()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
struct SessionWholeBlobSerdeRef<'a> {
    version: u32,
    id: &'a SessionId,
    messages: &'a [Message],
    created_at: &'a SystemTime,
    updated_at: &'a SystemTime,
    metadata: SessionWholeBlobMetadataRef<'a>,
    usage: &'a Usage,
    #[serde(
        skip_serializing_if = "<[model_routing_control::SessionModelRoutingControlRecord]>::is_empty"
    )]
    model_routing_control: &'a [model_routing_control::SessionModelRoutingControlRecord],
}

/// Bind every persisted field of `session` into the borrowed encode view.
///
/// This is the exhaustiveness anchor for the durable envelope: a persisted
/// field added to [`SessionSerdeRef`] stops this construction from compiling,
/// and every site that destructures the returned view must then classify the
/// addition instead of silently dropping it. `metadata_override` substitutes
/// the compacted map the snapshot seam builds in place of the live one.
fn persisted_envelope_ref<'a>(
    session: &'a Session,
    metadata_override: Option<&'a serde_json::Map<String, serde_json::Value>>,
) -> SessionSerdeRef<'a> {
    SessionSerdeRef {
        version: session.version,
        id: &session.id,
        messages: session.messages(),
        created_at: &session.created_at,
        updated_at: &session.updated_at,
        metadata: metadata_override.unwrap_or(&session.metadata),
        usage: &session.usage,
        model_routing_control: session.model_routing_control.records(),
    }
}

impl Serialize for Session {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let _digest_site = crate::digest_observability::enter_digest_site(
            crate::digest_observability::DIGEST_SITE_ENCODE,
        );
        if import_0810::contains_released_checkpoint_metadata(&self.metadata) {
            return Err(<S::Error as serde::ser::Error>::custom(
                "released checkpoint metadata cannot be serialized by the current Session domain",
            ));
        }
        if self.transcript_history_metadata_validation
            == TranscriptHistoryMetadataValidation::RequiresValidation
            && (self
                .metadata
                .contains_key(SESSION_TRANSCRIPT_HISTORY_STATE_KEY)
                || self.local_state.shared_state.get().is_some())
        {
            return Err(<S::Error as serde::ser::Error>::custom(
                "transcript-history graph lacks verified materialization or construction authority",
            ));
        }
        let history = self.local_state.shared_state.get();
        let serde_repr = SessionWholeBlobSerdeRef {
            version: self.persisted_envelope_version(),
            id: &self.id,
            messages: self.messages(),
            created_at: &self.created_at,
            updated_at: &self.updated_at,
            metadata: SessionWholeBlobMetadataRef {
                base: &self.metadata,
                history: history.as_deref(),
                realtime: self.realtime_transcript.whole_blob_projection(),
            },
            usage: &self.usage,
            model_routing_control: self.model_routing_control.records(),
        };
        serde_repr.serialize(serializer)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TranscriptHistoryWireKind {
    Released0810,
    Current,
}

fn transcript_history_wire_kind(
    metadata: &serde_json::Map<String, serde_json::Value>,
) -> Result<Option<TranscriptHistoryWireKind>, String> {
    let Some(value) = metadata.get(SESSION_TRANSCRIPT_HISTORY_STATE_KEY) else {
        return Ok(None);
    };
    let object = value
        .as_object()
        .ok_or_else(|| "transcript-history graph must be an object".to_string())?;
    match object.get("format") {
        None => Ok(Some(TranscriptHistoryWireKind::Released0810)),
        Some(serde_json::Value::String(format)) if format == TRANSCRIPT_HISTORY_FORMAT_CURRENT => {
            Ok(Some(TranscriptHistoryWireKind::Current))
        }
        Some(serde_json::Value::String(format)) => {
            Err(format!("unsupported transcript graph format {format}"))
        }
        Some(_) => Err("transcript graph format must be a string".to_string()),
    }
}

/// Decode and compact the transient transcript-history wire value, removing it
/// from ordinary metadata and returning the singular typed in-memory graph.
///
/// Returning the proof is the sealed-capability seam: the graph this function
/// just validated used to be dropped on the floor, so the first consumer after
/// a decode re-parsed the very value serialized from it one statement earlier.
/// `Ok(None)` means the metadata carries no transcript-history graph at all.
fn compact_transcript_history_metadata_for_snapshot(
    metadata: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<Option<std::sync::Arc<TranscriptHistoryState>>, String> {
    let Some(value) = metadata.remove(SESSION_TRANSCRIPT_HISTORY_STATE_KEY) else {
        return Ok(None);
    };
    let state: TranscriptHistoryState =
        serde_json::from_value(value).map_err(|error| error.to_string())?;
    // `TranscriptHistoryState::deserialize` has already performed the full
    // current-graph validation. Current graphs carry no mechanical revision
    // bodies to prune, so validating again here only repeats every retained
    // rewrite-prefix serialization before installing the exact state that was
    // just proved.
    metadata.remove(SESSION_TRANSCRIPT_REWRITE_PREFIX_AUTHORITY_KEY);
    Ok(Some(std::sync::Arc::new(state)))
}

/// Stable prefix of the writer-side refusal so store shells can classify it
/// into a typed error without parsing the divergence text.
pub const AUDITED_ENDPOINT_WRITE_REFUSAL_PREFIX: &str =
    "refusing to persist a WholeBlob document whose ";

/// Why a live transcript does not preserve its graph-proved audited endpoint.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditedEndpointDivergenceKind {
    /// The live transcript has fewer rows than the audited endpoint.
    LiveShorterThanEndpoint,
    /// The live prefix covering the endpoint row count digests differently.
    LivePrefixDiverges,
}

/// Exact facts about a live transcript that fails the audited-endpoint
/// relation, for the writer-side guard, operator diagnostics, and recovery.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AuditedEndpointDivergence {
    pub kind: AuditedEndpointDivergenceKind,
    /// Row count of the graph head materialization.
    pub endpoint_row_count: usize,
    /// Row count of the live transcript.
    pub live_row_count: usize,
    /// First row index (within the endpoint span) whose canonical form differs
    /// from the endpoint row, when the live prefix is long enough to compare.
    pub first_divergent_row: Option<usize>,
    /// Graph head revision (canonical digest of the endpoint rows).
    pub endpoint_revision: String,
    /// Canonical digest of the live rows covering the endpoint row count, when
    /// the live transcript is long enough to have one.
    pub live_prefix_revision: Option<String>,
}

impl std::fmt::Display for AuditedEndpointDivergence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.kind {
            AuditedEndpointDivergenceKind::LiveShorterThanEndpoint => write!(
                f,
                "live transcript ({} rows) is shorter than the graph-proved audited endpoint ({} rows, revision {})",
                self.live_row_count, self.endpoint_row_count, self.endpoint_revision
            ),
            AuditedEndpointDivergenceKind::LivePrefixDiverges => write!(
                f,
                "live transcript does not preserve the graph-proved audited endpoint: {} live rows, endpoint {} rows (revision {}), live prefix revision {}, first divergent row {}",
                self.live_row_count,
                self.endpoint_row_count,
                self.endpoint_revision,
                self.live_prefix_revision.as_deref().unwrap_or("<none>"),
                self.first_divergent_row
                    .map_or_else(|| "<none>".to_string(), |index| index.to_string())
            ),
        }
    }
}

/// How a live transcript relates to a graph-proved audited endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditedEndpointRelation {
    /// Live rows are the endpoint rows byte for byte plus an append-only suffix.
    ExactAppend,
    /// Live prefix differs in bytes but digests to the endpoint revision (an
    /// image-representation or bookkeeping-only difference) plus a suffix.
    CanonicalAppend,
    /// The live transcript does not preserve the endpoint.
    Diverged(AuditedEndpointDivergence),
}

/// The ONE implementation of the audited-endpoint relation. The ingress guard
/// (`TranscriptHistoryState::derive_live_row_lineage_after_final_semantic_replay`)
/// and the writer-side guard (`Session::audited_endpoint_divergence`) both
/// call this, so they cannot drift.
pub fn audited_endpoint_relation(
    endpoint_revision: &str,
    endpoint_rows: &[Message],
    live: &[Message],
) -> Result<AuditedEndpointRelation, TranscriptEditError> {
    let endpoint_row_count = endpoint_rows.len();
    if live.len() < endpoint_row_count {
        return Ok(AuditedEndpointRelation::Diverged(
            AuditedEndpointDivergence {
                kind: AuditedEndpointDivergenceKind::LiveShorterThanEndpoint,
                endpoint_row_count,
                live_row_count: live.len(),
                first_divergent_row: first_canonically_divergent_row(endpoint_rows, live),
                endpoint_revision: endpoint_revision.to_string(),
                live_prefix_revision: None,
            },
        ));
    }
    let live_prefix = &live[..endpoint_row_count];
    if live_prefix == endpoint_rows {
        return Ok(AuditedEndpointRelation::ExactAppend);
    }
    let live_prefix_revision = transcript_messages_digest(live_prefix)
        .map_err(|error| TranscriptEditError::HistoryStateMalformed(error.to_string()))?;
    if live_prefix_revision == endpoint_revision {
        return Ok(AuditedEndpointRelation::CanonicalAppend);
    }
    Ok(AuditedEndpointRelation::Diverged(
        AuditedEndpointDivergence {
            kind: AuditedEndpointDivergenceKind::LivePrefixDiverges,
            endpoint_row_count,
            live_row_count: live.len(),
            first_divergent_row: first_canonically_divergent_row(endpoint_rows, live_prefix),
            endpoint_revision: endpoint_revision.to_string(),
            live_prefix_revision: Some(live_prefix_revision),
        },
    ))
}

/// Compute the audited-endpoint divergence between a validated transcript
/// graph and a live message vector, without needing a `Session`. `None` means
/// the live rows preserve the endpoint.
pub fn audited_endpoint_divergence(
    state: &TranscriptHistoryState,
    live: &[Message],
) -> Result<Option<AuditedEndpointDivergence>, TranscriptEditError> {
    let endpoint = state.materialize_revision(state.head())?;
    Ok(
        match audited_endpoint_relation(state.head(), &endpoint.messages, live)? {
            AuditedEndpointRelation::ExactAppend | AuditedEndpointRelation::CanonicalAppend => None,
            AuditedEndpointRelation::Diverged(divergence) => Some(divergence),
        },
    )
}

fn first_canonically_divergent_row(endpoint: &[Message], live: &[Message]) -> Option<usize> {
    endpoint
        .iter()
        .zip(live)
        .position(|(endpoint_row, live_row)| {
            canonicalize_message_for_digest(endpoint_row)
                != canonicalize_message_for_digest(live_row)
        })
        .or_else(|| (endpoint.len() != live.len()).then_some(endpoint.len().min(live.len())))
}

impl ValidatedTranscriptHistory {
    /// Seal one compact transcript graph reconstructed from exact
    /// HeadCanonical rows and persisted graph edges.
    ///
    /// This is a store-ingress capability, not a general graph constructor.
    /// The graph implementation revalidates the anchor, ordered edges, and both
    /// physical-head prefix authorities before this proof can be minted.
    #[doc(hidden)]
    pub fn from_store_replayed_compact_graph(
        anchor_revision: String,
        anchor_messages: Vec<Message>,
        anchor_row_prefix: crate::session_store::SessionMessageRowPrefixAccumulator,
        edges: Vec<TranscriptRevisionEdge>,
        expected_rewrite_prefix: &TranscriptRewritePrefixAccumulator,
        expected_graph_prefix: &TranscriptGraphPrefixAccumulator,
    ) -> Result<Self, TranscriptEditError> {
        let state = TranscriptHistoryState::from_store_replayed_compact_graph(
            anchor_revision,
            anchor_messages,
            anchor_row_prefix,
            edges,
            expected_rewrite_prefix,
            expected_graph_prefix,
        )?;
        Ok(Self::adopt_session_validated(std::sync::Arc::new(state)))
    }

    /// Seal a re-anchored graph reconstructed from a head-canonical store's
    /// persisted [`RetiredTranscriptGraphBase`] and its retained edge rows.
    #[doc(hidden)]
    pub fn from_store_replayed_retired_graph(
        base: RetiredTranscriptGraphBase,
        edges: Vec<TranscriptRevisionEdge>,
        expected_rewrite_prefix: &TranscriptRewritePrefixAccumulator,
        expected_graph_prefix: &TranscriptGraphPrefixAccumulator,
    ) -> Result<Self, TranscriptEditError> {
        let state = TranscriptHistoryState::from_store_replayed_retired_graph(
            base,
            edges,
            expected_rewrite_prefix,
            expected_graph_prefix,
        )?;
        Ok(Self::adopt_session_validated(std::sync::Arc::new(state)))
    }

    /// This graph re-anchored through absolute generation `retired_count`
    /// (a no-op at or below its current retired count).
    ///
    /// The store-side entry to the graph owner's retirement transition: a
    /// head-canonical store replays its persisted graph, retires it to the
    /// count the live session reached, and persists the resulting
    /// [`TranscriptHistoryState::retired_base`].
    pub fn retired_through(&self, retired_count: usize) -> Result<Self, TranscriptEditError> {
        let mut state = self.state().clone();
        state.retire_occurrences_through(retired_count)?;
        Ok(Self::adopt_session_validated(std::sync::Arc::new(state)))
    }

    /// Rebuild and seal a graph from generation-bearing rewrite records while
    /// reusing an optional already-proved prefix.
    ///
    /// The record builder validates every unproved endpoint body and edit
    /// relation, preserves only byte-equal bodies/commits from `proved`,
    /// checks occurrence contiguity and every bridge, and derives the rolling
    /// prefix authority as it appends. Those are exactly the facts the full
    /// graph validator would re-derive over the result, so this returns the
    /// proof-bearing capability directly instead of immediately hashing every
    /// retained body a second time.
    pub fn from_rewrite_records_with_proved<I>(
        records: I,
        proved: Option<&ValidatedTranscriptHistory>,
    ) -> Result<Option<Self>, TranscriptEditError>
    where
        I: IntoIterator<Item = TranscriptRewriteRecord>,
    {
        Ok(
            TranscriptHistoryState::from_rewrite_records_with_proved(records, proved)?.map(
                |state| {
                    ValidatedTranscriptHistory::adopt_session_validated(std::sync::Arc::new(state))
                },
            ),
        )
    }
}

impl<'de> Deserialize<'de> for Session {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let _digest_site = crate::digest_observability::enter_digest_site(
            crate::digest_observability::DIGEST_SITE_DECODE,
        );
        let serde_repr = SessionSerde::deserialize(deserializer)?;
        crate::types::validate_system_prompt_version_order(&serde_repr.messages)
            .map_err(<D::Error as serde::de::Error>::custom)?;
        validate_instruction_activation_messages(&serde_repr.messages)
            .map_err(<D::Error as serde::de::Error>::custom)?;
        let version = session_persistence_version_authority::restore_session_envelope_version(
            serde_repr.version,
        )
        .map_err(<D::Error as serde::de::Error>::custom)?;
        let mut metadata = serde_repr.metadata;
        context_control::validate_metadata(&serde_repr.id, &metadata)
            .map_err(<D::Error as serde::de::Error>::custom)?;
        if import_0810::contains_released_checkpoint_metadata(&metadata) {
            return Err(<D::Error as serde::de::Error>::custom(
                "embedded released checkpoint metadata requires the explicit one-time 0.8.10 importer",
            ));
        }
        let realtime_transcript = match metadata.remove(SESSION_REALTIME_TRANSCRIPT_STATE_KEY) {
            Some(value) => {
                let state = serde_json::from_value(value)
                    .map_err(<D::Error as serde::de::Error>::custom)?;
                SessionRealtimeTranscriptProjection::from_inline_snapshot(&serde_repr.id, state)
                    .map_err(<D::Error as serde::de::Error>::custom)?
            }
            None => SessionRealtimeTranscriptProjection::empty(&serde_repr.id),
        };
        let history_wire_kind = transcript_history_wire_kind(&metadata)
            .map_err(<D::Error as serde::de::Error>::custom)?;
        if matches!(
            history_wire_kind,
            Some(TranscriptHistoryWireKind::Released0810)
        ) {
            return Err(<D::Error as serde::de::Error>::custom(
                "released 0.8.10 transcript history requires the explicit one-time importer",
            ));
        }
        let local_state = Box::<SessionLocalState>::default();
        let model_routing_control = Box::new(
            model_routing_control::SessionModelRoutingControlHistory::from_records(
                serde_repr.model_routing_control,
            )
            .map_err(<D::Error as serde::de::Error>::custom)?,
        );
        let mut session = Session {
            version,
            id: serde_repr.id,
            messages: TranscriptMessages::from_vec(serde_repr.messages),
            created_at: serde_repr.created_at,
            updated_at: serde_repr.updated_at,
            metadata,
            realtime_transcript: Box::new(realtime_transcript),
            local_state,
            transcript_history_metadata_validation: if history_wire_kind.is_some() {
                TranscriptHistoryMetadataValidation::RequiresValidation
            } else {
                TranscriptHistoryMetadataValidation::Validated
            },
            usage: serde_repr.usage,
            model_routing_control,
        };
        if let Some(TranscriptHistoryWireKind::Current) = history_wire_kind {
            let state = compact_transcript_history_metadata_for_snapshot(&mut session.metadata)
                .map_err(<D::Error as serde::de::Error>::custom)?
                .ok_or_else(|| {
                    <D::Error as serde::de::Error>::custom(
                        "transcript-history graph disappeared during ingress",
                    )
                })?;
            let exact_live_prefix = state
                .derive_live_row_lineage_after_final_semantic_replay(session.messages())
                .map_err(<D::Error as serde::de::Error>::custom)?
                .ok_or_else(|| {
                    <D::Error as serde::de::Error>::custom(
                        "live transcript does not preserve the graph-proved audited endpoint",
                    )
                })?;
            let endpoint_prefix = state
                .final_endpoint_witness()
                .ok_or_else(|| {
                    <D::Error as serde::de::Error>::custom(
                        "compact transcript graph has no final endpoint witness",
                    )
                })?
                .row_prefix()
                .clone();
            if !session
                .install_exact_message_row_lineage(endpoint_prefix, exact_live_prefix.clone())
                && !session.install_exact_message_row_prefix(exact_live_prefix)
            {
                return Err(<D::Error as serde::de::Error>::custom(
                    "failed to install live message-row authority",
                ));
            }
            session.transcript_history_metadata_validation =
                TranscriptHistoryMetadataValidation::Validated;
            session
                .local_state
                .shared_state
                .set(std::sync::Arc::clone(&state));
        }
        Ok(session)
    }
}

/// Serde helper for the metadata-only partial decode of a persisted session
/// envelope.
///
/// LOCKSTEP with [`SessionSerde`]: this struct must decode exactly the field
/// names and serde shapes that `SessionSerde` persists for `version`, `id`,
/// and `metadata` (`rename_all = "snake_case"`, `#[serde(default)]` on
/// `metadata`). The `session_metadata_document_lockstep_with_full_envelope`
/// pin test fails if the two drift.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
struct SessionMetadataDocumentSerde {
    version: u32,
    id: SessionId,
    #[serde(default)]
    metadata: serde_json::Map<String, serde_json::Value>,
}

/// Metadata-only projection of a persisted session envelope.
///
/// Produced by [`session_metadata_document_from_slice`] without materializing
/// the transcript. Exposes ONLY the typed session-authority facts the
/// metadata read seam is allowed to observe: [`SESSION_METADATA_KEY`],
/// [`SESSION_LIFECYCLE_TERMINAL_KEY`], build state under [`SESSION_BUILD_STATE_KEY`],
/// and inherited visibility under [`SESSION_TOOL_VISIBILITY_STATE_KEY`]. There is no raw metadata-map
/// accessor, so the partial decode can never grow into an untyped side
/// channel around [`Session`]'s authority-gated reads.
#[derive(Debug, Clone)]
pub struct SessionMetadataDocument {
    session_id: SessionId,
    metadata: serde_json::Map<String, serde_json::Value>,
}

impl SessionMetadataDocument {
    /// Session identity carried by the envelope.
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    /// Raw projected [`SESSION_METADATA_KEY`] value, for divergence
    /// comparison against another projection of the same fact.
    pub fn session_metadata_value(&self) -> Option<&serde_json::Value> {
        self.metadata.get(SESSION_METADATA_KEY)
    }

    /// Raw projected [`SESSION_LIFECYCLE_TERMINAL_KEY`] value, for divergence
    /// comparison against another projection of the same fact.
    pub fn lifecycle_terminal_value(&self) -> Option<&serde_json::Value> {
        self.metadata.get(SESSION_LIFECYCLE_TERMINAL_KEY)
    }

    /// Decode the session's durable build state through the canonical
    /// map-level decoder ([`try_session_build_state_from_map`]), failing
    /// closed on a corrupt value. `None` when the document records none.
    pub fn try_build_state(&self) -> Result<Option<SessionBuildState>, serde_json::Error> {
        try_session_build_state_from_map(&self.metadata)
    }

    /// Decode the inherited tool ceiling from this document's visibility
    /// record. Neither a missing record nor a missing witness is unrestricted.
    pub fn inherited_visibility(
        &self,
    ) -> Result<InheritedVisibilityEvidence, PredecessorRestrictionsError> {
        InheritedVisibilityEvidence::from_metadata_map(&self.metadata)
    }

    /// Decode the typed metadata view through the canonical map-level
    /// decoders, failing closed on corrupt values.
    pub fn try_into_view(self) -> Result<PersistedSessionMetadataView, serde_json::Error> {
        PersistedSessionMetadataView::try_from_metadata_map(self.session_id, &self.metadata)
    }

    /// Project the committed document for a caller without returning decoder details.
    pub fn restore_into_view(self) -> Result<PersistedSessionMetadataView, SessionError> {
        PersistedSessionMetadataView::restore_from_metadata_map(self.session_id, &self.metadata)
    }
}

/// Partially decode a persisted session envelope into its metadata-only
/// document, without materializing the transcript.
///
/// Fail-closed on the envelope format version through the generated
/// persistence version authority — exactly like the full [`Session`]
/// deserializer.
pub fn session_metadata_document_from_slice(
    bytes: &[u8],
) -> Result<SessionMetadataDocument, serde_json::Error> {
    let serde_repr: SessionMetadataDocumentSerde = serde_json::from_slice(bytes)?;
    session_persistence_version_authority::restore_session_envelope_version(serde_repr.version)
        .map_err(<serde_json::Error as serde::de::Error>::custom)?;
    if import_0810::contains_released_checkpoint_metadata(&serde_repr.metadata) {
        return Err(<serde_json::Error as serde::de::Error>::custom(
            "released 0.8.10 proof metadata requires the explicit one-time importer",
        ));
    }
    let history_wire_kind = transcript_history_wire_kind(&serde_repr.metadata)
        .map_err(<serde_json::Error as serde::de::Error>::custom)?;
    if matches!(
        history_wire_kind,
        Some(TranscriptHistoryWireKind::Released0810)
    ) {
        return Err(<serde_json::Error as serde::de::Error>::custom(
            "released 0.8.10 transcript history requires the explicit one-time importer",
        ));
    }
    Ok(SessionMetadataDocument {
        session_id: serde_repr.id,
        metadata: serde_repr.metadata,
    })
}

/// One exact serialized session document plus its single-pass physical digest.
///
/// Typed producers construct this through [`Session::to_persisted_artifact`].
/// The streaming JSON writer feeds the output buffer and SHA-256 in the same
/// pass, so consumers can reuse `row_sha256_token` without scanning the full
/// document again.
#[derive(Debug, Clone)]
pub struct SerializedSessionArtifact {
    // `Arc<Vec<u8>>`, rather than `Arc<[u8]>`, is intentional: promoting a
    // completed Vec into an Arc slice may allocate and copy the full document.
    // Sharing the immutable Vec owner preserves the streaming writer's exact
    // allocation without a second O(document) memory pass.
    bytes: Arc<Vec<u8>>,
    raw_sha256: [u8; 32],
    row_sha256_token: Arc<str>,
}

/// One decoded WholeBlob document paired with its observed physical identity.
///
/// This is an observation, not persistence authority: the owning store must
/// compare [`Self::row_sha256_token`] with its transaction-issued row token
/// before exposing [`Self::session`].  Decoding through this seam also installs
/// the exact serialized-message lineage proven by those same bytes, so a
/// subsequent transcript rewrite does not depend on a self-authenticating
/// `Session` field.
#[derive(Debug)]
pub struct DecodedWholeBlobSessionDocument {
    session: Session,
    row_sha256_token: String,
}

impl DecodedWholeBlobSessionDocument {
    #[must_use]
    pub fn session(&self) -> &Session {
        &self.session
    }

    #[must_use]
    pub fn row_sha256_token(&self) -> &str {
        &self.row_sha256_token
    }

    #[must_use]
    pub fn into_session(self) -> Session {
        self.session
    }
}

/// Metadata-only sibling of [`DecodedWholeBlobSessionDocument`].
///
/// The envelope is partially decoded through
/// [`session_metadata_document_from_slice`], so the transcript rows are
/// skipped rather than materialized, while the physical identity is still the
/// digest of the exact observed bytes. Like its full-document sibling this is
/// an observation, not authority: the owning store must compare
/// [`Self::row_sha256_token`] with its transaction-issued row token before
/// exposing the metadata.
#[derive(Debug)]
pub struct DecodedWholeBlobMetadataDocument {
    document: SessionMetadataDocument,
    row_sha256_token: String,
}

impl DecodedWholeBlobMetadataDocument {
    #[must_use]
    pub fn document(&self) -> &SessionMetadataDocument {
        &self.document
    }

    #[must_use]
    pub fn row_sha256_token(&self) -> &str {
        &self.row_sha256_token
    }

    #[must_use]
    pub fn into_document(self) -> SessionMetadataDocument {
        self.document
    }
}

impl SerializedSessionArtifact {
    fn from_parts(bytes: Vec<u8>, raw_sha256: [u8; 32]) -> Self {
        Self {
            bytes: Arc::new(bytes),
            raw_sha256,
            row_sha256_token: Arc::from(row_sha256_token(raw_sha256)),
        }
    }

    pub(crate) fn from_raw_bytes(bytes: Vec<u8>) -> Self {
        let raw_sha256 = sha256_key(&bytes);
        Self::from_parts(bytes, raw_sha256)
    }

    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        self.bytes.as_ref()
    }

    #[must_use]
    pub fn bytes_arc(&self) -> Arc<Vec<u8>> {
        Arc::clone(&self.bytes)
    }

    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        Arc::try_unwrap(self.bytes).unwrap_or_else(|shared| shared.as_ref().clone())
    }

    #[must_use]
    pub const fn raw_sha256(&self) -> &[u8; 32] {
        &self.raw_sha256
    }

    #[must_use]
    pub fn row_sha256_token(&self) -> &str {
        &self.row_sha256_token
    }
}

struct SessionArtifactWriter {
    bytes: Vec<u8>,
    hasher: Sha256,
}

impl SessionArtifactWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            hasher: Sha256::new(),
        }
    }

    fn finish(self) -> SerializedSessionArtifact {
        crate::digest_observability::record_session_encode_bytes(self.bytes.len() as u64);
        let digest = self.hasher.finalize();
        let mut raw_sha256 = [0u8; 32];
        raw_sha256.copy_from_slice(&digest);
        SerializedSessionArtifact::from_parts(self.bytes, raw_sha256)
    }
}

impl std::io::Write for SessionArtifactWriter {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.bytes.extend_from_slice(buffer);
        self.hasher.update(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn sha256_key(bytes: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(bytes);
    let mut key = [0u8; 32];
    key.copy_from_slice(&digest);
    key
}

fn row_sha256_token(raw_sha256: [u8; 32]) -> String {
    use std::fmt::Write as _;

    let mut token = String::with_capacity("row-sha256:".len() + 64);
    token.push_str("row-sha256:");
    for byte in raw_sha256 {
        let _ = write!(token, "{byte:02x}");
    }
    token
}

fn persisted_session_decode_error(message: impl Into<String>) -> serde_json::Error {
    serde_json::Error::io(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        message.into(),
    ))
}

/// The settings decoded together from one snapshot before actor construction.
/// A missing record is distinct from a rejected one.
pub struct RestoredSessionSettings {
    pub metadata: Option<SessionMetadata>,
    pub deferred_turn: Option<SessionDeferredTurnState>,
    pub build_state: Option<SessionBuildState>,
}

impl Session {
    /// Install one current compact transcript graph after out-of-line domain
    /// projections have been materialized.
    ///
    /// Released 0.8.10 graphs are admitted only by the explicit one-time
    /// importer; normal current materialization never interprets them.
    pub(crate) fn normalize_persisted_transcript_history_ingress(
        &mut self,
    ) -> Result<(), TranscriptEditError> {
        let history_wire_kind = transcript_history_wire_kind(&self.metadata)
            .map_err(TranscriptEditError::HistoryStateMalformed)?;
        let Some(history_wire_kind) = history_wire_kind else {
            return Ok(());
        };
        if matches!(history_wire_kind, TranscriptHistoryWireKind::Released0810) {
            return Err(TranscriptEditError::HistoryStateMalformed(
                "released 0.8.10 transcript history requires the explicit one-time importer"
                    .to_string(),
            ));
        }
        let state = compact_transcript_history_metadata_for_snapshot(&mut self.metadata)
            .map_err(TranscriptEditError::HistoryStateMalformed)?
            .ok_or_else(|| {
                TranscriptEditError::HistoryStateMalformed(
                    "transcript-history graph disappeared during ingress".to_string(),
                )
            })?;
        let exact_live_prefix = state
            .derive_live_row_lineage_after_final_semantic_replay(self.messages())
            .map_err(|error| TranscriptEditError::HistoryStateMalformed(error.to_string()))?
            .ok_or_else(|| {
                TranscriptEditError::HistoryStateMalformed(
                    "live transcript does not preserve the graph-proved audited endpoint"
                        .to_string(),
                )
            })?;
        let endpoint_prefix = state
            .final_endpoint_witness()
            .ok_or_else(|| {
                TranscriptEditError::HistoryStateMalformed(
                    "compact transcript graph has no final endpoint witness".to_string(),
                )
            })?
            .row_prefix()
            .clone();
        if !self.install_exact_message_row_lineage(endpoint_prefix, exact_live_prefix.clone())
            && !self.install_exact_message_row_prefix(exact_live_prefix)
        {
            return Err(TranscriptEditError::HistoryStateMalformed(
                "failed to install live message-row authority".to_string(),
            ));
        }
        self.transcript_history_metadata_validation =
            TranscriptHistoryMetadataValidation::Validated;
        self.local_state
            .shared_state
            .set(std::sync::Arc::clone(&state));
        Ok(())
    }

    /// Rebuild a slim `Session` from persisted head-row parts.
    ///
    /// Used by [`crate::session_store::SessionHead::into_session`] to
    /// materialize a session from an incremental store's head row plus its
    /// strand messages. The envelope version is restored fail-closed through
    /// the generated persistence version authority, exactly like
    /// [`Session::deserialize`].
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_head_parts(
        version: u32,
        id: SessionId,
        messages: Vec<Message>,
        exact_row_prefix: Option<crate::SessionMessageRowPrefixAccumulator>,
        created_at: SystemTime,
        updated_at: SystemTime,
        metadata: serde_json::Map<String, serde_json::Value>,
        usage: Usage,
        model_routing_control: model_routing_control::SessionModelRoutingControlHistory,
        head_canonical_metadata: Option<Arc<SessionHeadMetadataProjection>>,
    ) -> Result<Self, String> {
        context_control::validate_metadata(&id, &metadata).map_err(|error| error.to_string())?;
        let version =
            session_persistence_version_authority::restore_session_envelope_version(version)
                .map_err(|err| err.to_string())?;
        if import_0810::contains_released_checkpoint_metadata(&metadata) {
            return Err(
                "embedded released checkpoint metadata requires the explicit one-time 0.8.10 importer"
                    .to_string(),
            );
        }
        crate::types::validate_system_prompt_version_order(&messages)?;
        validate_instruction_activation_messages(&messages)?;
        let transcript = TranscriptMessages::from_vec(messages);
        if let Some(prefix) = exact_row_prefix
            && !transcript.install_exact_row_prefix(prefix)
        {
            return Err(
                "exact message-row prefix count differs from materialized messages".to_string(),
            );
        }
        let realtime_transcript = Box::new(SessionRealtimeTranscriptProjection::empty(&id));
        let local_state = Box::<SessionLocalState>::default();
        let mut session = Self {
            version,
            id,
            messages: transcript,
            created_at,
            updated_at,
            transcript_history_metadata_validation: if metadata
                .contains_key(SESSION_TRANSCRIPT_HISTORY_STATE_KEY)
            {
                TranscriptHistoryMetadataValidation::RequiresValidation
            } else {
                TranscriptHistoryMetadataValidation::Validated
            },
            metadata,
            realtime_transcript,
            local_state,
            usage,
            model_routing_control: Box::new(model_routing_control),
        };
        if let Some(projection) = head_canonical_metadata {
            session
                .install_head_canonical_metadata_projection(&projection)
                .map_err(|error| {
                    format!(
                        "failed to install HeadCanonical metadata baseline for session {}: {error}",
                        session.id
                    )
                })?;
        }
        Ok(session)
    }

    /// Serialize this current Session envelope to persisted JSON bytes.
    ///
    /// This does not populate process-global identity or digest caches.
    /// Callers that also need the exact physical blob digest should use
    /// [`Self::to_persisted_artifact`] so bytes and SHA-256 are produced in one
    /// pass.
    pub fn to_persisted_bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        Ok(self.to_persisted_artifact()?.into_bytes())
    }

    /// Stream this exact Session into a sealed WholeBlob artifact.
    ///
    /// JSON bytes and their physical SHA-256 are produced in one pass. No
    /// process-global Session cache is populated: durable store authority, not
    /// process memory, owns exact byte identity.
    pub fn to_persisted_artifact(&self) -> Result<SerializedSessionArtifact, serde_json::Error> {
        // Writer-side twin of the current-envelope ingress guard: a document
        // whose live rows no longer preserve the graph-proved audited endpoint
        // would be refused at every later read, so refuse to mint it at all.
        // Failing here keeps the actor's in-memory state intact and turns a
        // permanently wedged session into one loud checkpoint failure.
        if let Some(divergence) = self
            .audited_endpoint_divergence()
            .map_err(<serde_json::Error as serde::ser::Error>::custom)?
        {
            return Err(<serde_json::Error as serde::ser::Error>::custom(format!(
                "{AUDITED_ENDPOINT_WRITE_REFUSAL_PREFIX}{divergence}"
            )));
        }
        let mut writer = SessionArtifactWriter::new();
        serde_json::to_writer(&mut writer, self)?;
        Ok(writer.finish())
    }

    /// Report how the live transcript relates to the graph-proved audited
    /// endpoint, or `None` when they agree (or when no audited graph exists).
    ///
    /// This is exactly the relation the current-envelope ingress guard
    /// enforces: the live rows must be the final endpoint materialization
    /// followed by an append-only suffix, byte-equal or canonically equal.
    pub fn audited_endpoint_divergence(
        &self,
    ) -> Result<Option<AuditedEndpointDivergence>, TranscriptEditError> {
        let Some(history) = self.validated_transcript_history_state()? else {
            return Ok(None);
        };
        audited_endpoint_divergence(history.state(), self.messages())
    }

    /// Replace the live rows without any audit or lineage bookkeeping.
    ///
    /// Test-only seam that manufactures the exact divergence the writer-side
    /// guard and the sanctioned recovery must handle; production code cannot
    /// reach it.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn replace_messages_unaudited_for_test(&mut self, messages: Vec<Message>) {
        self.messages.replace(messages);
    }

    /// Decode one supported Session envelope into the current version without
    /// a full-byte pre-hash or a process-global memo lookup.
    pub fn from_persisted_bytes(serialized: &[u8]) -> Result<Self, serde_json::Error> {
        crate::digest_observability::record_whole_blob_decode(serialized.len() as u64);
        let session: Self = serde_json::from_slice(serialized)?;
        #[cfg(any(test, feature = "test-support"))]
        crate::digest_observability::record_whole_blob_session_decode(session.id());
        Ok(session)
    }

    /// Decode an observed WholeBlob row and derive its exact physical identity.
    ///
    /// The returned token is deliberately not trusted here. `RuntimeStore`
    /// owns the transaction-issued authority and must compare it before the
    /// decoded session is usable. Once that comparison succeeds, the exact
    /// serialized message vector establishes the row-lineage origin required
    /// by later rewrite commits.
    #[doc(hidden)]
    pub fn decode_whole_blob_document(
        serialized: &[u8],
    ) -> Result<DecodedWholeBlobSessionDocument, serde_json::Error> {
        let session = Self::from_persisted_bytes(serialized)?;
        let message_count = u64::try_from(session.messages().len()).map_err(|_| {
            <serde_json::Error as serde::de::Error>::custom(
                "WholeBlob transcript row count exceeds u64",
            )
        })?;
        if session.exact_message_row_prefix_at(message_count).is_none() {
            session.messages.mark_lazy_whole_blob_row_lineage();
        }
        Ok(DecodedWholeBlobSessionDocument {
            session,
            row_sha256_token: row_sha256_token(sha256_key(serialized)),
        })
    }

    /// Metadata-only decode of an observed WholeBlob row plus its exact
    /// physical identity.
    ///
    /// Realm scans (successor search, ownership probes) only need the typed
    /// session-authority metadata facts. This seam skips the transcript rows
    /// instead of decoding, validating, and replaying them, which is what
    /// makes a metadata read of a large WholeBlob document cheap. The same
    /// envelope-version and released-importer refusals as the full decoder
    /// apply. As with [`Self::decode_whole_blob_document`], the returned token
    /// is not trusted here; the owning store must compare it.
    #[doc(hidden)]
    pub fn decode_whole_blob_metadata_document(
        serialized: &[u8],
    ) -> Result<DecodedWholeBlobMetadataDocument, serde_json::Error> {
        let document = session_metadata_document_from_slice(serialized)?;
        Ok(DecodedWholeBlobMetadataDocument {
            document,
            row_sha256_token: row_sha256_token(sha256_key(serialized)),
        })
    }

    /// Exact durable-row lineage at one prefix count, when this Session was
    /// materialized from that authority and has changed only by appends.
    pub(crate) fn exact_message_row_prefix_at(
        &self,
        row_count: u64,
    ) -> Option<crate::SessionMessageRowPrefixAccumulator> {
        self.messages.exact_row_prefix_at(row_count)
    }

    /// Adopt an exact row prefix after a prepared head-canonical boundary has
    /// been acknowledged as durable.
    pub(crate) fn install_exact_message_row_prefix(
        &self,
        prefix: crate::SessionMessageRowPrefixAccumulator,
    ) -> bool {
        self.messages.install_exact_row_prefix(prefix)
    }

    pub(crate) fn install_exact_message_row_lineage(
        &self,
        anchor: crate::SessionMessageRowPrefixAccumulator,
        current: crate::SessionMessageRowPrefixAccumulator,
    ) -> bool {
        self.messages.install_exact_row_lineage(anchor, current)
    }

    pub(crate) fn exact_message_row_lineage_extends(
        &self,
        anchor: &crate::SessionMessageRowPrefixAccumulator,
        current_count: u64,
    ) -> bool {
        self.messages
            .exact_row_lineage_extends(anchor, current_count)
    }
}

/// Metadata key used to store deferred-turn control state.
pub const SESSION_DEFERRED_TURN_STATE_KEY: &str = "session_deferred_turn_state";

/// Metadata key holding the recorded operator-instruction target state: the
/// owner, the target generation, the entry-sequence high-water and the slots
/// the next run start applies (with the bodies still pending). A separate key
/// from [`SESSION_DEFERRED_TURN_STATE_KEY`]: the target is long-lived and must
/// not change [`Session::is_deferred_template`]. A document carrying it is
/// written at envelope 5.
pub const SESSION_INSTRUCTION_STATE_KEY: &str = "session_instruction_state_v1";

/// Metadata key holding the session's product-guidance state: per guidance
/// (a compiled-in skill a build matched to the session by its composed
/// tools), the version and digest of the text the status speaks of and
/// whether the session was given it, is owed it or cannot be given it. The
/// session-document authority decides every change of it; a caller cannot
/// write it. A release that does not know the key keeps it and reads past
/// it.
pub const SESSION_GUIDANCE_STATE_KEY: &str = "session_guidance_state_v1";

/// Metadata key holding the open run cursor of a durable session.
///
/// Every round commit writes it with the round's transcript; the run's final
/// save removes it. Recovery reads it to continue the same run from its last
/// committed round instead of running its input again.
pub const SESSION_RUN_CURSOR_KEY: &str = "session_run_cursor_v1";

/// Metadata key for a mixed local/external callback batch whose completed
/// sibling outcomes must remain hidden until the external callback result can
/// complete the provider-adjacent `ToolResults` set.
pub(crate) const SESSION_PENDING_CALLBACK_BATCH_KEY: &str = "session_pending_callback_batch_v1";

/// Metadata key holding the record of a run that ended by declaring no
/// action. Written with the run's final save, read through
/// [`Session::no_action_record`].
pub(crate) const SESSION_NO_ACTION_RECORD_KEY: &str = "session_no_action_record_v1";

/// The stored form of [`crate::no_action::NoActionRecord`]. A member another
/// build adds is ignored.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredNoActionRecord {
    /// The run that ended by declaring.
    run_id: crate::lifecycle::RunId,
    /// The reason word, as declared.
    reason: crate::no_action::NoActionReason,
    /// How many messages the transcript held when the run ended. The record
    /// is answered only while the transcript still holds exactly that many:
    /// whatever a later run saved follows them.
    transcript_len: usize,
    /// What ties the three members above to this session
    /// ([`no_action_record_binding`]).
    binding: String,
}

/// The binding of a no-action record: a SHA-256 over the session, the run,
/// the reason word and the transcript's length at the run's end.
///
/// It shows that a stored record is CONSISTENT: the same reason, for the
/// same run of the same session, at the same place in the transcript as
/// when it was written. It does not show WHO wrote it. It is unkeyed, like
/// the stored digests it stands beside: whoever can write the stored
/// document can write a consistent record. In this build one function
/// writes the member ([`Session::record_declared_no_action`], called by the
/// declared end of a run) and no raw metadata call sets, backfills or
/// removes it; a document written outside this API is outside that claim.
fn no_action_record_binding(
    session_id: &SessionId,
    run_id: &crate::lifecycle::RunId,
    reason: &str,
    transcript_len: usize,
) -> String {
    let mut hasher = Sha256::new();
    for part in [
        "meerkat.no_action_record.v1",
        session_id.to_string().as_str(),
        run_id.to_string().as_str(),
        reason,
        transcript_len.to_string().as_str(),
    ] {
        hasher.update(part.as_bytes());
        hasher.update([0_u8]);
    }
    format!("sha256:{:x}", hasher.finalize())
}

/// Metadata key used to store recoverable build-only session state.
pub const SESSION_BUILD_STATE_KEY: &str = "session_build_state";

/// Metadata key used to store durable session-local tool visibility intent.
pub const SESSION_TOOL_VISIBILITY_STATE_KEY: &str = "session_tool_visibility_state_v1";

/// Reserved typed metadata key for provider-authored cache-breakpoint proofs.
pub const SESSION_AUTHORED_CACHE_BREAKPOINTS_KEY: &str = "session_authored_cache_breakpoints_v1";

/// Metadata key used to store the typed session lifecycle-terminal fact.
pub const SESSION_LIFECYCLE_TERMINAL_KEY: &str = "session_lifecycle_terminal";

/// Canonical tool name gated by `image_tool_results` capability.
pub const VIEW_IMAGE_TOOL_NAME: &str = "view_image";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("metadata key `{key}` is reserved for session authority")]
pub struct ReservedSessionMetadataKey {
    key: String,
}

impl ReservedSessionMetadataKey {
    fn new(key: &str) -> Self {
        Self {
            key: key.to_string(),
        }
    }
}

fn is_session_authority_metadata_key(key: &str) -> bool {
    // The typed classifier owns session state keys. Protected observations
    // share this raw-mutation guard but never supply execution authority.
    key == SESSION_TRANSCRIPT_REWRITE_PREFIX_AUTHORITY_KEY
        || key == SESSION_AUTHORED_CACHE_BREAKPOINTS_KEY
        // The record of a declared run's end is the session's own: no raw
        // write sets it, and a fork, another session, does not carry it.
        || key == SESSION_NO_ACTION_RECORD_KEY
        || key.starts_with(context_control::CONTEXT_CONTROL_AUDIT_PREFIX)
        || crate::surface_metadata::ReservedMetadataKey::is_session_authority(key)
}

#[allow(clippy::panic)]
fn fail_closed_generated_restore(authority: &'static str, err: serde_json::Error) -> ! {
    tracing::error!(
        authority,
        error = %err,
        "generated authority rejected durable restore"
    );
    panic!("generated {authority} authority rejected durable restore: {err}");
}

/// Cooperative model-boundary coordinator for one live actor.
///
/// This handle coordinates publication of exact runtime-owned deliveries at
/// one named model boundary. It owns no Session state and has no persistence
/// or idempotency semantics. Request-only context is never Session state;
/// durable appends become Session state only through the runner, which applies
/// them in one synchronous segment after the boundary resolves.
///
/// A window holds at most one request-only preparation and one durable
/// preparation, so a durable delivery waiting for a boundary never displaces a
/// request-only steer. A durable preparation that finds the window closed (the
/// model is streaming) or already claimed waits in a single next-boundary slot
/// of the active run; the run ending first withdraws it.
///
/// The durable preparation is one claim and one publication authority, and it
/// may carry several deliveries: once the runner has parked, the authority's
/// holder attaches the deliveries of the other inputs that join the same
/// boundary ([`crate::lifecycle::CoreBoundaryStageOutput::attach_durable_delivery`]),
/// and its one commit publishes them together, in attach order.
#[derive(Clone)]
pub struct TransientTurnContextStateHandle {
    boundary: Arc<TransientTurnContextBoundaryCoordinator>,
}

struct TransientTurnContextBoundaryCoordinator {
    incarnation_id: uuid::Uuid,
    lifecycle: std::sync::Mutex<TransientTurnContextBoundaryLifecycle>,
    notify: tokio::sync::Notify,
    /// The runtime's announcements of acknowledged durable deliveries that
    /// have not registered here yet, once bound.
    pending_admissions: std::sync::OnceLock<PendingBoundaryAdmissions>,
    /// Test-support witness: how often a take decided to keep its boundary,
    /// or its park, for an acknowledged delivery that had not registered.
    #[cfg(any(test, feature = "test-support"))]
    pending_admission_waits_entered: std::sync::atomic::AtomicU64,
}

struct TransientTurnContextBoundaryLifecycle {
    actor_live: bool,
    next_generation: u64,
    next_request_id: u64,
    /// Run whose boundaries the runner currently opens.
    active_run: Option<RunId>,
    window: TransientTurnContextBoundaryWindow,
    /// Whether the take that parked `window` accepts durable deliveries. Set
    /// by every park and read only while the window is parked.
    parked_accepts_durable: bool,
    /// One durable delivery waiting for the next boundary of `active_run`.
    next_boundary_durable: Option<RegisteredBoundaryRequest>,
    /// One request-only delivery waiting for the next boundary of
    /// `active_run` ([`crate::lifecycle::TurnBoundaryDelivery::RequestOnlyAtNextBoundary`]).
    next_boundary_request_only: Option<RegisteredBoundaryRequest>,
    /// Durable delivery witnesses registered during the most recent run. They
    /// outlive the run's close so the owning session service can report that
    /// the image carrying an applied append was discarded.
    run_durable_witnesses: Option<(RunId, Vec<CoreBoundaryDeliveryWitness>)>,
    /// Durable applies on this actor so far (orders applies against
    /// compaction rollback captures).
    durable_apply_ordinal: u64,
}

enum TransientTurnContextBoundaryWindow {
    Closed,
    Open {
        run_id: RunId,
        generation: u64,
        request_only: Option<RegisteredBoundaryRequest>,
        durable: Option<RegisteredBoundaryRequest>,
    },
    Parked {
        run_id: RunId,
        generation: u64,
        request_only: Option<ParkedBoundaryRequest>,
        durable: Option<ParkedBoundaryRequest>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoundarySlot {
    RequestOnly,
    Durable,
}

enum BoundaryPayload {
    RequestOnly(Vec<TurnRequestContext>),
    /// The durable deliveries of one claim, in the order the runner applies
    /// them: the preparer's own first, then each one its authority attached
    /// while the runner was parked.
    Durable(Vec<crate::lifecycle::boundary_delivery::AcceptedDurableTurnAppends>),
}

impl BoundaryPayload {
    fn withdraw(&self) {
        if let Self::Durable(deliveries) = self {
            for delivery in deliveries {
                delivery.witness.mark_withdrawn();
            }
        }
    }
}

struct RegisteredBoundaryRequest {
    request_id: u64,
    run_id: RunId,
    payload: BoundaryPayload,
}

struct ParkedBoundaryRequest {
    request_id: u64,
    payload: BoundaryPayload,
    resolution: Option<TransientTurnContextBoundaryResolution>,
}

impl ParkedBoundaryRequest {
    fn from_registered(request: RegisteredBoundaryRequest) -> Self {
        Self {
            request_id: request.request_id,
            payload: request.payload,
            resolution: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TransientTurnContextBoundaryResolution {
    Committed,
    Aborted,
}

impl Default for TransientTurnContextBoundaryCoordinator {
    fn default() -> Self {
        Self {
            incarnation_id: uuid::Uuid::new_v4(),
            lifecycle: std::sync::Mutex::new(TransientTurnContextBoundaryLifecycle {
                actor_live: true,
                next_generation: 0,
                next_request_id: 0,
                active_run: None,
                window: TransientTurnContextBoundaryWindow::Closed,
                parked_accepts_durable: false,
                next_boundary_durable: None,
                next_boundary_request_only: None,
                run_durable_witnesses: None,
                durable_apply_ordinal: 0,
            }),
            notify: tokio::sync::Notify::new(),
            pending_admissions: std::sync::OnceLock::new(),
            #[cfg(any(test, feature = "test-support"))]
            pending_admission_waits_entered: std::sync::atomic::AtomicU64::new(0),
        }
    }
}

/// Durable deliveries a runtime acknowledged to their senders whose boundary
/// preparation has not reached the actor's boundary coordinator yet.
///
/// A runtime commits an input and answers its sender before that input's
/// boundary preparation runs, and the preparation reaches the coordinator
/// through the executor's boundary handle, which may await first. A runner
/// that reached its boundary in between would close an empty window and fix
/// the next request's input without a delivery that was acknowledged before
/// it. The runtime therefore announces such a delivery here before it
/// answers, and a boundary with no durable delivery registered stays open
/// while an announcement is outstanding.
///
/// An announcement names no input and carries no payload: it only makes the
/// runner wait. Which input joins a run stays the runtime's decision.
#[derive(Clone, Default)]
pub struct PendingBoundaryAdmissions {
    inner: Arc<PendingBoundaryAdmissionsInner>,
}

#[derive(Default)]
struct PendingBoundaryAdmissionsInner {
    outstanding: std::sync::atomic::AtomicUsize,
    ended: tokio::sync::Notify,
}

impl PendingBoundaryAdmissions {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Announce one acknowledged durable delivery whose boundary preparation
    /// is still to register. The announcement ends when the returned value is
    /// dropped: once the delivery's boundary work is over, whether it joined
    /// the run or not.
    pub fn announce(&self) -> PendingBoundaryAdmission {
        self.inner
            .outstanding
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        PendingBoundaryAdmission {
            inner: Arc::clone(&self.inner),
        }
    }

    fn any_outstanding(&self) -> bool {
        self.outstanding() > 0
    }

    fn outstanding(&self) -> usize {
        self.inner
            .outstanding
            .load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl std::fmt::Debug for PendingBoundaryAdmissions {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PendingBoundaryAdmissions")
            .field(
                "outstanding",
                &self
                    .inner
                    .outstanding
                    .load(std::sync::atomic::Ordering::SeqCst),
            )
            .finish()
    }
}

/// One announced delivery of [`PendingBoundaryAdmissions`]. Dropping it ends
/// the announcement.
#[must_use = "dropping the announcement lets the boundary close without the delivery"]
pub struct PendingBoundaryAdmission {
    inner: Arc<PendingBoundaryAdmissionsInner>,
}

impl Drop for PendingBoundaryAdmission {
    fn drop(&mut self) {
        self.inner
            .outstanding
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.ended.notify_waiters();
    }
}

impl std::fmt::Debug for PendingBoundaryAdmission {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PendingBoundaryAdmission")
            .finish_non_exhaustive()
    }
}

/// How long a boundary waits for an acknowledged durable delivery before it
/// says so, and how often it says it again. The wait itself has no limit: the
/// delivery was acknowledged before the request's input was fixed.
const PENDING_ADMISSION_WAIT_WARNS_AFTER: std::time::Duration = std::time::Duration::from_secs(5);
const PENDING_ADMISSION_WAIT_WARNS_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

/// One boundary's wait for acknowledged durable deliveries, across its
/// wake-ups, so a wake-up that changes nothing does not reset the warning.
struct PendingAdmissionWait<'a> {
    run_id: &'a RunId,
    admissions: &'a PendingBoundaryAdmissions,
    started: Option<crate::time_compat::Instant>,
    warns_at: std::time::Duration,
}

impl<'a> PendingAdmissionWait<'a> {
    fn new(run_id: &'a RunId, admissions: &'a PendingBoundaryAdmissions) -> Self {
        Self {
            run_id,
            admissions,
            started: None,
            warns_at: PENDING_ADMISSION_WAIT_WARNS_AFTER,
        }
    }
}

/// Resolves when the coordinator reports a change (`registered`) or an
/// announcement of a bound [`PendingBoundaryAdmissions`] ends (`ended`).
/// Both must be enabled before the state they guard is read.
///
/// With `pending_admission` the boundary is waiting for an acknowledged
/// durable delivery to register: a wait that lasts is reported, never ended.
async fn registration_or_end_of_an_announcement(
    mut registered: std::pin::Pin<&mut tokio::sync::futures::Notified<'_>>,
    mut ended: std::pin::Pin<&mut Option<tokio::sync::futures::Notified<'_>>>,
    pending_admission: Option<&mut PendingAdmissionWait<'_>>,
) {
    let woken = std::future::poll_fn(|cx| {
        use std::future::Future;
        if registered.as_mut().poll(cx).is_ready() {
            return std::task::Poll::Ready(());
        }
        match ended.as_mut().as_pin_mut() {
            Some(ended) => ended.poll(cx),
            None => std::task::Poll::Pending,
        }
    });
    let Some(wait) = pending_admission else {
        return woken.await;
    };
    tokio::pin!(woken);
    loop {
        let started = *wait
            .started
            .get_or_insert_with(crate::time_compat::Instant::now);
        let until_warning = wait.warns_at.saturating_sub(started.elapsed());
        if tokio::time::timeout(until_warning, woken.as_mut())
            .await
            .is_ok()
        {
            return;
        }
        tracing::warn!(
            run_id = %wait.run_id,
            outstanding = wait.admissions.outstanding(),
            waited_secs = started.elapsed().as_secs(),
            "a model boundary is still open for an acknowledged durable steer \
             whose boundary preparation has not registered"
        );
        wait.warns_at = started.elapsed() + PENDING_ADMISSION_WAIT_WARNS_EVERY;
    }
}

impl TransientTurnContextBoundaryLifecycle {
    /// Whether the runner of `run_id` leaves its boundary open for an
    /// acknowledged durable delivery that has not registered yet: the
    /// boundary accepts durable deliveries, none is registered for it or
    /// waiting for the next one, and `admissions` holds an announcement.
    fn boundary_waits_for_pending_admission(
        &self,
        run_id: &RunId,
        acceptance: crate::lifecycle::boundary_delivery::BoundaryDeliveryAcceptance,
        admissions: Option<&PendingBoundaryAdmissions>,
    ) -> bool {
        self.actor_live
            && matches!(
                acceptance,
                crate::lifecycle::boundary_delivery::BoundaryDeliveryAcceptance::RequestOnlyAndDurable
            )
            && self.next_boundary_durable.is_none()
            && matches!(
                &self.window,
                TransientTurnContextBoundaryWindow::Open {
                    run_id: current,
                    durable: None,
                    ..
                } if current == run_id
            )
            && admissions.is_some_and(PendingBoundaryAdmissions::any_outstanding)
    }

    /// Withdraw every registered or parked durable delivery owned by `run_id`
    /// (every run when `None`) and close its window.
    fn withdraw_run(&mut self, run_id: Option<&RunId>) -> bool {
        let owns = |candidate: &RunId| run_id.is_none_or(|run_id| candidate == run_id);
        let mut changed = false;
        let owns_window = match &self.window {
            TransientTurnContextBoundaryWindow::Open {
                run_id: current, ..
            }
            | TransientTurnContextBoundaryWindow::Parked {
                run_id: current, ..
            } => owns(current),
            TransientTurnContextBoundaryWindow::Closed => false,
        };
        if owns_window {
            match std::mem::replace(&mut self.window, TransientTurnContextBoundaryWindow::Closed) {
                TransientTurnContextBoundaryWindow::Open {
                    request_only,
                    durable,
                    ..
                } => {
                    for request in request_only.iter().chain(durable.iter()) {
                        request.payload.withdraw();
                    }
                }
                TransientTurnContextBoundaryWindow::Parked {
                    request_only,
                    durable,
                    ..
                } => {
                    for request in request_only.iter().chain(durable.iter()) {
                        request.payload.withdraw();
                    }
                }
                TransientTurnContextBoundaryWindow::Closed => {}
            }
            changed = true;
        }
        if self
            .next_boundary_durable
            .as_ref()
            .is_some_and(|request| owns(&request.run_id))
            && let Some(request) = self.next_boundary_durable.take()
        {
            request.payload.withdraw();
            changed = true;
        }
        if self
            .next_boundary_request_only
            .as_ref()
            .is_some_and(|request| owns(&request.run_id))
            && let Some(request) = self.next_boundary_request_only.take()
        {
            request.payload.withdraw();
            changed = true;
        }
        if let Some((witness_run, witnesses)) = self.run_durable_witnesses.as_ref()
            && owns(witness_run)
        {
            // A delivery the runner never applied can no longer be applied
            // once its run is closed.
            for witness in witnesses {
                witness.mark_withdrawn();
            }
        }
        if self.active_run.as_ref().is_some_and(owns) {
            self.active_run = None;
            changed = true;
        }
        changed
    }
}

impl TransientTurnContextBoundaryCoordinator {
    fn lock(&self) -> std::sync::MutexGuard<'_, TransientTurnContextBoundaryLifecycle> {
        self.lifecycle.lock().unwrap_or_else(|poisoned| {
            tracing::warn!(
                "transient turn-context boundary lock poisoned; retaining exact actor authority"
            );
            poisoned.into_inner()
        })
    }

    fn abort_request(&self, request_id: u64) -> Result<(), CoreBoundaryStageError> {
        let mut lifecycle = self.lock();
        let lifecycle = &mut *lifecycle;
        let mut found = false;
        match &mut lifecycle.window {
            TransientTurnContextBoundaryWindow::Parked {
                request_only,
                durable,
                ..
            } => {
                for parked in [request_only, durable].into_iter().flatten() {
                    if parked.request_id == request_id {
                        if parked.resolution.is_none() {
                            parked.resolution =
                                Some(TransientTurnContextBoundaryResolution::Aborted);
                        }
                        found = true;
                    }
                }
            }
            TransientTurnContextBoundaryWindow::Open {
                request_only,
                durable,
                ..
            } => {
                for slot in [request_only, durable] {
                    if slot
                        .as_ref()
                        .is_some_and(|request| request.request_id == request_id)
                        && let Some(request) = slot.take()
                    {
                        request.payload.withdraw();
                        found = true;
                    }
                }
            }
            TransientTurnContextBoundaryWindow::Closed => {}
        }
        if !found
            && lifecycle
                .next_boundary_durable
                .as_ref()
                .is_some_and(|request| request.request_id == request_id)
            && let Some(request) = lifecycle.next_boundary_durable.take()
        {
            request.payload.withdraw();
            found = true;
        }
        if !found
            && lifecycle
                .next_boundary_request_only
                .as_ref()
                .is_some_and(|request| request.request_id == request_id)
            && let Some(request) = lifecycle.next_boundary_request_only.take()
        {
            request.payload.withdraw();
            found = true;
        }
        if !found {
            return Err(CoreBoundaryStageError::stale(format!(
                "transient boundary request {request_id} no longer owns its actor window"
            )));
        }
        self.notify.notify_waiters();
        Ok(())
    }

    /// The runner's parked future was dropped: nothing it parked can be
    /// applied any more.
    fn abandon_parked_generation(&self, generation: u64) {
        let mut lifecycle = self.lock();
        let owns = matches!(
            &lifecycle.window,
            TransientTurnContextBoundaryWindow::Parked {
                generation: current,
                ..
            } if *current == generation
        );
        if owns {
            if let TransientTurnContextBoundaryWindow::Parked {
                request_only,
                durable,
                ..
            } = std::mem::replace(
                &mut lifecycle.window,
                TransientTurnContextBoundaryWindow::Closed,
            ) {
                for request in request_only.iter().chain(durable.iter()) {
                    request.payload.withdraw();
                }
            }
            drop(lifecycle);
            self.notify.notify_waiters();
        }
    }

    fn close_run(&self, run_id: &RunId) {
        let mut lifecycle = self.lock();
        if lifecycle.withdraw_run(Some(run_id)) {
            drop(lifecycle);
            self.notify.notify_waiters();
        }
    }

    fn revoke_actor(&self) {
        let mut lifecycle = self.lock();
        lifecycle.actor_live = false;
        lifecycle.withdraw_run(None);
        lifecycle.window = TransientTurnContextBoundaryWindow::Closed;
        drop(lifecycle);
        self.notify.notify_waiters();
    }
}

/// Test-support wrapper around the run-scoped boundary guard.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[must_use]
pub struct TransientTurnContextBoundaryRunGuardForTest {
    // Held only for its drop, which closes the run's boundary.
    _guard: TransientTurnContextBoundaryRunGuard,
}

/// Test-support view of one consumed boundary.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[derive(Debug)]
pub struct BoundaryTakeForTest {
    pub request_only: Vec<TurnRequestContext>,
    /// The durable deliveries the boundary applied, in apply order.
    pub applied_durable: Vec<crate::lifecycle::DurableTurnBoundaryAppends>,
}

/// Run-scoped guard closing every unresolved transient-context preparation.
#[must_use]
pub(crate) struct TransientTurnContextBoundaryRunGuard {
    boundary: Arc<TransientTurnContextBoundaryCoordinator>,
    run_id: RunId,
}

impl Drop for TransientTurnContextBoundaryRunGuard {
    fn drop(&mut self) {
        self.boundary.close_run(&self.run_id);
    }
}

struct PendingTransientTurnContextBoundaryPreparation {
    boundary: Arc<TransientTurnContextBoundaryCoordinator>,
    request_id: u64,
    armed: bool,
}

impl Drop for PendingTransientTurnContextBoundaryPreparation {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.boundary.abort_request(self.request_id);
        }
    }
}

/// Unique publication authority for one exact parked request boundary.
#[must_use = "prepared transient turn context must be committed or aborted"]
pub struct PreparedTransientTurnContextBoundary {
    state: TransientTurnContextStateHandle,
    expected_run_id: RunId,
    generation: u64,
    request_id: u64,
    slot: BoundarySlot,
    delivery_witness: Option<CoreBoundaryDeliveryWitness>,
    armed: bool,
    _not_sync: std::marker::PhantomData<std::cell::Cell<()>>,
}

impl std::fmt::Debug for PreparedTransientTurnContextBoundary {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreparedTransientTurnContextBoundary")
            .field("actor_incarnation", &self.state.boundary.incarnation_id)
            .field("expected_run_id", &self.expected_run_id)
            .field("generation", &self.generation)
            .field("request_id", &self.request_id)
            .field("slot", &self.slot)
            .finish_non_exhaustive()
    }
}

impl PreparedTransientTurnContextBoundary {
    #[must_use]
    pub fn expected_run_id(&self) -> &RunId {
        &self.expected_run_id
    }

    #[must_use]
    pub fn boundary_generation(&self) -> u64 {
        self.generation
    }

    /// Witness of the durable delivery this preparation parked, `None` for
    /// request-only context.
    #[must_use]
    pub fn delivery_witness(&self) -> Option<&CoreBoundaryDeliveryWitness> {
        self.delivery_witness.as_ref()
    }

    /// Bind this preparation to the generic commit/abort carrier.
    ///
    /// Boundary deliveries never carry a Session snapshot; callers pass None.
    /// A durable delivery becomes Session state only through the runner and
    /// commits with the run's own final boundary.
    pub fn into_stage_output(
        self,
        session_snapshot: Option<Vec<u8>>,
    ) -> crate::lifecycle::CoreBoundaryStageOutput {
        debug_assert!(
            session_snapshot.is_none(),
            "a boundary delivery cannot carry a durable Session snapshot"
        );
        let witness = self.delivery_witness.clone();
        crate::lifecycle::CoreBoundaryStageOutput::prepared(None, Box::new(self))
            .with_delivery_witness(witness)
    }

    fn resolve(
        &mut self,
        resolution: TransientTurnContextBoundaryResolution,
    ) -> Result<(), CoreBoundaryStageError> {
        if !self.armed {
            return Err(CoreBoundaryStageError::stale(
                "prepared transient boundary authority was already resolved",
            ));
        }
        self.armed = false;
        let mut lifecycle = self.state.boundary.lock();
        let parked = self.own_unresolved_parked_request(&mut lifecycle)?;
        parked.resolution = Some(resolution);
        drop(lifecycle);
        self.state.boundary.notify.notify_waiters();
        Ok(())
    }

    /// This authority's own request in the exact parked generation it
    /// prepared, while it is still unresolved.
    fn own_unresolved_parked_request<'a>(
        &self,
        lifecycle: &'a mut TransientTurnContextBoundaryLifecycle,
    ) -> Result<&'a mut ParkedBoundaryRequest, CoreBoundaryStageError> {
        if !lifecycle.actor_live {
            return Err(CoreBoundaryStageError::stale(format!(
                "actor incarnation {} was revoked",
                self.state.boundary.incarnation_id
            )));
        }
        let parked = match &mut lifecycle.window {
            TransientTurnContextBoundaryWindow::Parked {
                run_id,
                generation,
                request_only,
                durable,
            } if run_id == &self.expected_run_id && *generation == self.generation => {
                match self.slot {
                    BoundarySlot::RequestOnly => request_only.as_mut(),
                    BoundarySlot::Durable => durable.as_mut(),
                }
            }
            _ => None,
        };
        parked
            .filter(|parked| parked.request_id == self.request_id && parked.resolution.is_none())
            .ok_or_else(|| {
                CoreBoundaryStageError::stale(
                    "prepared transient boundary no longer owns the exact parked generation",
                )
            })
    }

    /// Attach one more durable delivery to the parked durable claim this
    /// authority owns. The delivery is published by this authority's commit,
    /// after every delivery attached before it, and withdrawn with them by
    /// its abort. Returns the new delivery's witness.
    fn attach_durable(
        &mut self,
        appends: crate::lifecycle::DurableTurnBoundaryAppends,
    ) -> Result<CoreBoundaryDeliveryWitness, CoreBoundaryStageError> {
        if !self.armed {
            return Err(CoreBoundaryStageError::stale(
                "prepared transient boundary authority was already resolved",
            ));
        }
        let mut lifecycle = self.state.boundary.lock();
        let lifecycle = &mut *lifecycle;
        let witness = {
            let parked = self.own_unresolved_parked_request(lifecycle)?;
            let BoundaryPayload::Durable(deliveries) = &mut parked.payload else {
                return Err(CoreBoundaryStageError::fault(
                    "a request-only boundary preparation carries no durable delivery",
                ));
            };
            let witness = CoreBoundaryDeliveryWitness::pending();
            deliveries.push(
                crate::lifecycle::boundary_delivery::AcceptedDurableTurnAppends {
                    appends,
                    witness: witness.clone(),
                },
            );
            witness
        };
        if let Some((witness_run, witnesses)) = lifecycle.run_durable_witnesses.as_mut()
            && witness_run == &self.expected_run_id
        {
            witnesses.push(witness.clone());
        }
        Ok(witness)
    }

    /// Take one delivery back out of the parked durable claim this authority
    /// owns, before its commit: the delivery is withdrawn and the runner
    /// never applies it. The other deliveries of the claim are unaffected.
    fn withdraw_durable(
        &mut self,
        witness: &CoreBoundaryDeliveryWitness,
    ) -> Result<(), CoreBoundaryStageError> {
        if !self.armed {
            return Err(CoreBoundaryStageError::stale(
                "prepared transient boundary authority was already resolved",
            ));
        }
        let mut lifecycle = self.state.boundary.lock();
        let parked = self.own_unresolved_parked_request(&mut lifecycle)?;
        let BoundaryPayload::Durable(deliveries) = &mut parked.payload else {
            return Err(CoreBoundaryStageError::fault(
                "a request-only boundary preparation carries no durable delivery",
            ));
        };
        let Some(position) = deliveries
            .iter()
            .position(|delivery| delivery.witness.same_delivery(witness))
        else {
            return Err(CoreBoundaryStageError::stale(
                "the durable delivery is not part of this parked boundary claim",
            ));
        };
        deliveries.remove(position).witness.mark_withdrawn();
        Ok(())
    }
}

impl crate::lifecycle::core_executor::CoreBoundaryStageCommitAuthority
    for PreparedTransientTurnContextBoundary
{
    fn commit(&mut self) -> Result<(), CoreBoundaryStageError> {
        self.resolve(TransientTurnContextBoundaryResolution::Committed)
    }

    fn abort(&mut self) -> Result<(), CoreBoundaryStageError> {
        self.resolve(TransientTurnContextBoundaryResolution::Aborted)
    }

    fn attach_durable_delivery(
        &mut self,
        appends: crate::lifecycle::DurableTurnBoundaryAppends,
    ) -> Result<CoreBoundaryDeliveryWitness, CoreBoundaryStageError> {
        self.attach_durable(appends)
    }

    fn withdraw_durable_delivery(
        &mut self,
        witness: &CoreBoundaryDeliveryWitness,
    ) -> Result<(), CoreBoundaryStageError> {
        self.withdraw_durable(witness)
    }
}

impl Drop for PreparedTransientTurnContextBoundary {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.resolve(TransientTurnContextBoundaryResolution::Aborted);
        }
    }
}

impl Default for TransientTurnContextStateHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for TransientTurnContextStateHandle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TransientTurnContextStateHandle")
            .field("actor_incarnation", &self.boundary.incarnation_id)
            .finish_non_exhaustive()
    }
}

impl TransientTurnContextStateHandle {
    #[must_use]
    pub fn new() -> Self {
        Self {
            boundary: Arc::new(TransientTurnContextBoundaryCoordinator::default()),
        }
    }

    /// Bind the announcements of the runtime that admits this actor's
    /// inputs, so a boundary stays open for a durable delivery the runtime
    /// acknowledged before the boundary's request was fixed. The first
    /// binding stays; an unbound coordinator never waits for one.
    #[doc(hidden)]
    pub fn bind_pending_boundary_admissions(&self, admissions: PendingBoundaryAdmissions) {
        let _ = self.boundary.pending_admissions.set(admissions);
    }

    pub(crate) fn begin_boundary_run(
        &self,
        run_id: RunId,
    ) -> Result<TransientTurnContextBoundaryRunGuard, CoreBoundaryStageError> {
        {
            let mut lifecycle = self.boundary.lock();
            if !lifecycle.actor_live {
                return Err(CoreBoundaryStageError::stale(format!(
                    "actor incarnation {} was revoked",
                    self.boundary.incarnation_id
                )));
            }
            lifecycle.active_run = Some(run_id.clone());
            lifecycle.run_durable_witnesses = Some((run_id.clone(), Vec::new()));
        }
        self.open_next_boundary(&run_id)?;
        Ok(TransientTurnContextBoundaryRunGuard {
            boundary: Arc::clone(&self.boundary),
            run_id,
        })
    }

    pub(crate) fn open_next_boundary(&self, run_id: &RunId) -> Result<u64, CoreBoundaryStageError> {
        let mut lifecycle = self.boundary.lock();
        if !lifecycle.actor_live {
            return Err(CoreBoundaryStageError::stale(format!(
                "actor incarnation {} was revoked",
                self.boundary.incarnation_id
            )));
        }
        match &lifecycle.window {
            TransientTurnContextBoundaryWindow::Open {
                run_id: current,
                generation,
                ..
            } if current == run_id => return Ok(*generation),
            TransientTurnContextBoundaryWindow::Parked { .. } => {
                return Err(CoreBoundaryStageError::fault(
                    "runner attempted to open a boundary while its predecessor was unresolved",
                ));
            }
            TransientTurnContextBoundaryWindow::Open {
                run_id: current, ..
            } => {
                return Err(CoreBoundaryStageError::stale(format!(
                    "run {run_id} cannot replace boundary owned by {current}"
                )));
            }
            TransientTurnContextBoundaryWindow::Closed => {}
        }
        lifecycle.next_generation = lifecycle
            .next_generation
            .checked_add(1)
            .ok_or_else(|| CoreBoundaryStageError::fault("boundary generation overflow"))?;
        let generation = lifecycle.next_generation;
        // A durable delivery that waited for this run's next boundary attaches
        // to the newly opened window.
        let durable = if lifecycle
            .next_boundary_durable
            .as_ref()
            .is_some_and(|request| &request.run_id == run_id)
        {
            lifecycle.next_boundary_durable.take()
        } else {
            None
        };
        // Likewise a request-only delivery that waited for this boundary.
        let request_only = if lifecycle
            .next_boundary_request_only
            .as_ref()
            .is_some_and(|request| &request.run_id == run_id)
        {
            lifecycle.next_boundary_request_only.take()
        } else {
            None
        };
        lifecycle.window = TransientTurnContextBoundaryWindow::Open {
            run_id: run_id.clone(),
            generation,
            request_only,
            durable,
        };
        drop(lifecycle);
        self.boundary.notify.notify_waiters();
        Ok(generation)
    }

    /// Prepare one exact delivery for the active turn and return only after
    /// the actor is parked immediately before consumption.
    ///
    /// Request-only context needs an open window of the exact run. A durable
    /// delivery that finds the window closed or claimed waits for the next
    /// boundary of the active run; if the run ends first this returns
    /// `Unavailable` and the caller takes its queued fallback.
    pub async fn prepare_active_turn_boundary(
        &self,
        expected_run_id: &RunId,
        delivery: crate::lifecycle::TurnBoundaryDelivery,
    ) -> Result<PreparedTransientTurnContextBoundary, CoreBoundaryStageError> {
        if let crate::lifecycle::TurnBoundaryDelivery::RequestOnly(contexts)
        | crate::lifecycle::TurnBoundaryDelivery::RequestOnlyAtNextBoundary(contexts) = &delivery
            && contexts.is_empty()
        {
            return Err(CoreBoundaryStageError::fault(
                "transient boundary preparation requires at least one context value",
            ));
        }

        let (request_id, slot, delivery_witness) = {
            let mut lifecycle = self.boundary.lock();
            let lifecycle = &mut *lifecycle;
            if !lifecycle.actor_live {
                return Err(CoreBoundaryStageError::stale(format!(
                    "actor incarnation {} was revoked",
                    self.boundary.incarnation_id
                )));
            }
            let request_id = lifecycle
                .next_request_id
                .checked_add(1)
                .ok_or_else(|| CoreBoundaryStageError::fault("boundary request id overflow"))?;
            match delivery {
                crate::lifecycle::TurnBoundaryDelivery::RequestOnly(contexts) => {
                    let request_only = match &mut lifecycle.window {
                        TransientTurnContextBoundaryWindow::Open {
                            run_id,
                            request_only,
                            ..
                        } => {
                            if run_id != expected_run_id {
                                return Err(CoreBoundaryStageError::stale(format!(
                                    "open boundary belongs to run {run_id}, not {expected_run_id}"
                                )));
                            }
                            request_only
                        }
                        TransientTurnContextBoundaryWindow::Closed => {
                            return Err(CoreBoundaryStageError::unavailable(format!(
                                "run {expected_run_id} has no open cooperative model boundary"
                            )));
                        }
                        TransientTurnContextBoundaryWindow::Parked { .. } => {
                            return Err(CoreBoundaryStageError::unavailable(format!(
                                "the next boundary for run {expected_run_id} was already claimed"
                            )));
                        }
                    };
                    if request_only.is_some() {
                        return Err(CoreBoundaryStageError::unavailable(format!(
                            "the next boundary for run {expected_run_id} already has a preparation"
                        )));
                    }
                    *request_only = Some(RegisteredBoundaryRequest {
                        request_id,
                        run_id: expected_run_id.clone(),
                        payload: BoundaryPayload::RequestOnly(contexts),
                    });
                    lifecycle.next_request_id = request_id;
                    (request_id, BoundarySlot::RequestOnly, None)
                }
                crate::lifecycle::TurnBoundaryDelivery::RequestOnlyAtNextBoundary(contexts) => {
                    if let TransientTurnContextBoundaryWindow::Open { run_id, .. }
                    | TransientTurnContextBoundaryWindow::Parked { run_id, .. } =
                        &lifecycle.window
                        && run_id != expected_run_id
                    {
                        return Err(CoreBoundaryStageError::stale(format!(
                            "boundary belongs to run {run_id}, not {expected_run_id}"
                        )));
                    }
                    if lifecycle.active_run.as_ref() != Some(expected_run_id) {
                        return Err(CoreBoundaryStageError::unavailable(format!(
                            "run {expected_run_id} is not the actor's active run"
                        )));
                    }
                    let request = RegisteredBoundaryRequest {
                        request_id,
                        run_id: expected_run_id.clone(),
                        payload: BoundaryPayload::RequestOnly(contexts),
                    };
                    match &mut lifecycle.window {
                        TransientTurnContextBoundaryWindow::Open { request_only, .. }
                            if request_only.is_none() =>
                        {
                            *request_only = Some(request);
                        }
                        _ => {
                            if lifecycle.next_boundary_request_only.is_some() {
                                return Err(CoreBoundaryStageError::unavailable(format!(
                                    "a request-only delivery already waits for the next boundary of run {expected_run_id}"
                                )));
                            }
                            lifecycle.next_boundary_request_only = Some(request);
                        }
                    }
                    lifecycle.next_request_id = request_id;
                    (request_id, BoundarySlot::RequestOnly, None)
                }
                crate::lifecycle::TurnBoundaryDelivery::DurableAppends(appends) => {
                    if let TransientTurnContextBoundaryWindow::Open { run_id, .. } =
                        &lifecycle.window
                        && run_id != expected_run_id
                    {
                        return Err(CoreBoundaryStageError::stale(format!(
                            "open boundary belongs to run {run_id}, not {expected_run_id}"
                        )));
                    }
                    if lifecycle.active_run.as_ref() != Some(expected_run_id) {
                        return Err(CoreBoundaryStageError::unavailable(format!(
                            "run {expected_run_id} is not the actor's active run"
                        )));
                    }
                    let witness = CoreBoundaryDeliveryWitness::pending();
                    let request = RegisteredBoundaryRequest {
                        request_id,
                        run_id: expected_run_id.clone(),
                        payload: BoundaryPayload::Durable(vec![
                            crate::lifecycle::boundary_delivery::AcceptedDurableTurnAppends {
                                appends,
                                witness: witness.clone(),
                            },
                        ]),
                    };
                    let parked_accepts_durable = lifecycle.parked_accepts_durable;
                    match &mut lifecycle.window {
                        TransientTurnContextBoundaryWindow::Open { durable, .. }
                            if durable.is_none() =>
                        {
                            *durable = Some(request);
                        }
                        // The runner is parked at a boundary of this run
                        // that accepts durable deliveries and has none (it
                        // parked with request-only context alone). Its
                        // request's input is not fixed until the park ends,
                        // so the delivery joins this boundary: the park
                        // waits for every delivery it holds.
                        TransientTurnContextBoundaryWindow::Parked {
                            run_id, durable, ..
                        } if parked_accepts_durable
                            && run_id == expected_run_id
                            && durable.is_none() =>
                        {
                            *durable = Some(ParkedBoundaryRequest::from_registered(request));
                        }
                        _ => {
                            if lifecycle.next_boundary_durable.is_some() {
                                return Err(CoreBoundaryStageError::unavailable(format!(
                                    "a durable delivery already waits for the next boundary of run {expected_run_id}"
                                )));
                            }
                            lifecycle.next_boundary_durable = Some(request);
                        }
                    }
                    if let Some((witness_run, witnesses)) = lifecycle.run_durable_witnesses.as_mut()
                        && witness_run == expected_run_id
                    {
                        witnesses.push(witness.clone());
                    }
                    lifecycle.next_request_id = request_id;
                    (request_id, BoundarySlot::Durable, Some(witness))
                }
            }
        };

        let mut pending = PendingTransientTurnContextBoundaryPreparation {
            boundary: Arc::clone(&self.boundary),
            request_id,
            armed: true,
        };
        self.boundary.notify.notify_waiters();

        loop {
            let notified = self.boundary.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let poll = {
                let lifecycle = self.boundary.lock();
                if lifecycle.actor_live {
                    let registered = |request: &Option<RegisteredBoundaryRequest>| {
                        request
                            .as_ref()
                            .is_some_and(|request| request.request_id == request_id)
                    };
                    match &lifecycle.window {
                        TransientTurnContextBoundaryWindow::Parked {
                            run_id,
                            generation,
                            request_only,
                            durable,
                        } if [request_only, durable]
                            .into_iter()
                            .flatten()
                            .any(|parked| parked.request_id == request_id) =>
                        {
                            Ok(Some(PreparedTransientTurnContextBoundary {
                                state: self.clone(),
                                expected_run_id: run_id.clone(),
                                generation: *generation,
                                request_id,
                                slot,
                                delivery_witness: delivery_witness.clone(),
                                armed: true,
                                _not_sync: std::marker::PhantomData,
                            }))
                        }
                        TransientTurnContextBoundaryWindow::Open {
                            request_only,
                            durable,
                            ..
                        } if registered(request_only) || registered(durable) => Ok(None),
                        _ if registered(&lifecycle.next_boundary_durable)
                            || registered(&lifecycle.next_boundary_request_only) =>
                        {
                            Ok(None)
                        }
                        _ => Err(CoreBoundaryStageError::unavailable(format!(
                            "run {expected_run_id} ended or refused boundary request {request_id} before it parked"
                        ))),
                    }
                } else {
                    Err(CoreBoundaryStageError::stale(format!(
                        "actor incarnation {} was revoked while preparing boundary",
                        self.boundary.incarnation_id
                    )))
                }
            };
            match poll {
                Ok(Some(prepared)) => {
                    pending.armed = false;
                    return Ok(prepared);
                }
                Ok(None) => notified.as_mut().await,
                Err(error) => return Err(error),
            }
        }
    }

    /// Consume every delivery published for this exact boundary.
    ///
    /// Runner-first closes the window with nothing to deliver. Prepare-first
    /// parks until every registered preparation's unique external authority
    /// has committed or aborted. With [`BoundaryDeliveryAcceptance::RequestOnly`]
    /// a registered durable delivery is refused before parking: its witness is
    /// withdrawn and its preparer observes `Unavailable`.
    ///
    /// [`BoundaryDeliveryAcceptance::RequestOnly`]: crate::lifecycle::boundary_delivery::BoundaryDeliveryAcceptance::RequestOnly
    pub(crate) async fn take_pending_at_exact_boundary(
        &self,
        run_id: &RunId,
        acceptance: crate::lifecycle::boundary_delivery::BoundaryDeliveryAcceptance,
    ) -> Result<crate::lifecycle::boundary_delivery::TakenBoundaryDelivery, CoreBoundaryStageError>
    {
        let pending_admissions = self.boundary.pending_admissions.get();
        let mut pending_admission_wait =
            pending_admissions.map(|admissions| PendingAdmissionWait::new(run_id, admissions));
        let generation = loop {
            // Both waits are armed before the window is read, so neither a
            // registration nor the end of an announcement is missed.
            let registered = self.boundary.notify.notified();
            tokio::pin!(registered);
            registered.as_mut().enable();
            let ended = pending_admissions.map(|admissions| admissions.inner.ended.notified());
            tokio::pin!(ended);
            if let Some(ended) = ended.as_mut().as_pin_mut() {
                ended.enable();
            }
            if self.boundary.lock().boundary_waits_for_pending_admission(
                run_id,
                acceptance,
                pending_admissions,
            ) {
                #[cfg(any(test, feature = "test-support"))]
                self.boundary
                    .pending_admission_waits_entered
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                registration_or_end_of_an_announcement(
                    registered,
                    ended,
                    pending_admission_wait.as_mut(),
                )
                .await;
                continue;
            }
            let mut lifecycle = self.boundary.lock();
            if !lifecycle.actor_live {
                return Err(CoreBoundaryStageError::stale(format!(
                    "actor incarnation {} was revoked",
                    self.boundary.incarnation_id
                )));
            }
            // Read again in the critical section that would close the
            // window. A delivery announced before this read holds the
            // boundary open until its preparation registers or its work
            // ends; one announced after it was acknowledged after this
            // boundary's request was fixed, and waits for the next boundary.
            if lifecycle.boundary_waits_for_pending_admission(
                run_id,
                acceptance,
                pending_admissions,
            ) {
                continue;
            }
            let (generation, request_only, durable) = match &mut lifecycle.window {
                TransientTurnContextBoundaryWindow::Open {
                    run_id: current,
                    generation,
                    request_only,
                    durable,
                } if current == run_id => (*generation, request_only.take(), durable.take()),
                TransientTurnContextBoundaryWindow::Open {
                    run_id: current, ..
                } => {
                    return Err(CoreBoundaryStageError::stale(format!(
                        "runner {run_id} reached boundary owned by {current}"
                    )));
                }
                TransientTurnContextBoundaryWindow::Closed => {
                    return Err(CoreBoundaryStageError::unavailable(format!(
                        "run {run_id} reached a boundary with no open generation"
                    )));
                }
                TransientTurnContextBoundaryWindow::Parked { .. } => {
                    return Err(CoreBoundaryStageError::fault(
                        "runner re-entered an unresolved transient model boundary",
                    ));
                }
            };
            let durable = match (durable, acceptance) {
                (
                    Some(request),
                    crate::lifecycle::boundary_delivery::BoundaryDeliveryAcceptance::RequestOnly,
                ) => {
                    request.payload.withdraw();
                    None
                }
                (durable, _) => durable,
            };
            if request_only.is_none() && durable.is_none() {
                lifecycle.window = TransientTurnContextBoundaryWindow::Closed;
                drop(lifecycle);
                self.boundary.notify.notify_waiters();
                return Ok(crate::lifecycle::boundary_delivery::TakenBoundaryDelivery::default());
            }
            lifecycle.parked_accepts_durable = matches!(
                acceptance,
                crate::lifecycle::boundary_delivery::BoundaryDeliveryAcceptance::RequestOnlyAndDurable
            );
            lifecycle.window = TransientTurnContextBoundaryWindow::Parked {
                run_id: run_id.clone(),
                generation,
                request_only: request_only.map(ParkedBoundaryRequest::from_registered),
                durable: durable.map(ParkedBoundaryRequest::from_registered),
            };
            break generation;
        };
        self.boundary.notify.notify_waiters();

        struct RunnerParkGuard {
            boundary: Arc<TransientTurnContextBoundaryCoordinator>,
            generation: u64,
            armed: bool,
        }
        impl Drop for RunnerParkGuard {
            fn drop(&mut self) {
                if self.armed {
                    self.boundary.abandon_parked_generation(self.generation);
                }
            }
        }
        let mut park_guard = RunnerParkGuard {
            boundary: Arc::clone(&self.boundary),
            generation,
            armed: true,
        };

        loop {
            let notified = self.boundary.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let ended = pending_admissions.map(|admissions| admissions.inner.ended.notified());
            tokio::pin!(ended);
            if let Some(ended) = ended.as_mut().as_pin_mut() {
                ended.enable();
            }
            // Whether every delivery of the park is resolved and the park
            // stays only for an acknowledged delivery that has not registered.
            let mut stays_for_pending_admission = false;
            let poll = {
                let mut lifecycle = self.boundary.lock();
                if lifecycle.actor_live {
                    match &lifecycle.window {
                        TransientTurnContextBoundaryWindow::Parked {
                            run_id: parked_run_id,
                            generation: parked_generation,
                            request_only,
                            durable,
                        } if parked_run_id == run_id && *parked_generation == generation => {
                            let resolved = [request_only, durable]
                                .into_iter()
                                .flatten()
                                .all(|parked| parked.resolution.is_some());
                            // A park that holds no durable delivery (the
                            // runner parked with request-only context alone)
                            // does not end while an acknowledged durable
                            // delivery has still to register: its
                            // preparation enters this parked generation, or
                            // its announcement ends. Read in the critical
                            // section that would close the window, as the
                            // head of the take reads it. A park that holds a
                            // durable delivery never waits here: its cutoff
                            // is that delivery's publication.
                            let waits_for_pending_admission = durable.is_none()
                                && lifecycle.parked_accepts_durable
                                && lifecycle.next_boundary_durable.is_none()
                                && pending_admissions
                                    .is_some_and(PendingBoundaryAdmissions::any_outstanding);
                            if resolved && !waits_for_pending_admission {
                                let TransientTurnContextBoundaryWindow::Parked {
                                    request_only,
                                    durable,
                                    ..
                                } = std::mem::replace(
                                    &mut lifecycle.window,
                                    TransientTurnContextBoundaryWindow::Closed,
                                )
                                else {
                                    unreachable!("matched parked transient boundary");
                                };
                                let mut taken =
                                    crate::lifecycle::boundary_delivery::TakenBoundaryDelivery::default();
                                for parked in request_only.into_iter().chain(durable) {
                                    let committed = parked.resolution
                                        == Some(TransientTurnContextBoundaryResolution::Committed);
                                    match parked.payload {
                                        BoundaryPayload::RequestOnly(contexts) if committed => {
                                            taken.request_only = contexts;
                                        }
                                        BoundaryPayload::Durable(deliveries) if committed => {
                                            taken.durable = deliveries;
                                        }
                                        payload => payload.withdraw(),
                                    }
                                }
                                Ok(Some(taken))
                            } else {
                                stays_for_pending_admission = resolved;
                                Ok(None)
                            }
                        }
                        _ => Err(CoreBoundaryStageError::stale(format!(
                            "parked boundary generation {generation} lost exact authority"
                        ))),
                    }
                } else {
                    Err(CoreBoundaryStageError::stale(format!(
                        "actor incarnation {} was revoked while parked",
                        self.boundary.incarnation_id
                    )))
                }
            };
            match poll {
                Ok(Some(taken)) => {
                    park_guard.armed = false;
                    self.boundary.notify.notify_waiters();
                    return Ok(taken);
                }
                Ok(None) => {
                    #[cfg(any(test, feature = "test-support"))]
                    if stays_for_pending_admission {
                        self.boundary
                            .pending_admission_waits_entered
                            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                    registration_or_end_of_an_announcement(
                        notified,
                        ended,
                        pending_admission_wait
                            .as_mut()
                            .filter(|_| stays_for_pending_admission),
                    )
                    .await;
                }
                Err(error) => {
                    park_guard.armed = false;
                    return Err(error);
                }
            }
        }
    }

    /// Record that the runner is applying `witness`'s appends now. Returns
    /// `false` when the delivery was already withdrawn (the actor was revoked
    /// between the take and this call), in which case nothing may be written.
    pub(crate) fn record_durable_apply(&self, witness: &CoreBoundaryDeliveryWitness) -> bool {
        let mut lifecycle = self.boundary.lock();
        let ordinal = lifecycle.durable_apply_ordinal.saturating_add(1);
        if witness.mark_applied(ordinal) {
            lifecycle.durable_apply_ordinal = ordinal;
            true
        } else {
            false
        }
    }

    /// Number of durable deliveries applied on this actor so far.
    pub(crate) fn durable_apply_ordinal(&self) -> u64 {
        self.boundary.lock().durable_apply_ordinal
    }

    /// Report that the session image of `run_id` was discarded without being
    /// committed (the owning service resyncs it from durable authority before
    /// its next turn). Every durable delivery the runner applied during that
    /// run is marked discarded, so the runtime returns its input to the lane
    /// for exactly one follow-up delivery instead of consuming it.
    pub fn discard_uncommitted_durable_deliveries(&self, run_id: &RunId) {
        let lifecycle = self.boundary.lock();
        if let Some((witness_run, witnesses)) = lifecycle.run_durable_witnesses.as_ref()
            && witness_run == run_id
        {
            for witness in witnesses {
                witness.mark_discarded_if_applied_after(None);
            }
        }
    }

    /// A compaction rollback restored a session captured when
    /// `durable_apply_ordinal` applies had happened: every later apply of the
    /// most recent run is gone from the image.
    pub(crate) fn discard_durable_deliveries_applied_after(&self, durable_apply_ordinal: u64) {
        let lifecycle = self.boundary.lock();
        if let Some((_, witnesses)) = lifecycle.run_durable_witnesses.as_ref() {
            for witness in witnesses {
                witness.mark_discarded_if_applied_after(Some(durable_apply_ordinal));
            }
        }
    }

    #[doc(hidden)]
    pub fn revoke_boundary_actor(&self) {
        self.boundary.revoke_actor();
    }

    /// Test-support runner seam: open the first boundary of `run_id` exactly
    /// as the agent loop does at run start. The returned guard closes the run
    /// (withdrawing every unapplied delivery) when dropped.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn begin_boundary_run_for_test(
        &self,
        run_id: RunId,
    ) -> Result<TransientTurnContextBoundaryRunGuardForTest, CoreBoundaryStageError> {
        self.begin_boundary_run(run_id)
            .map(|guard| TransientTurnContextBoundaryRunGuardForTest { _guard: guard })
    }

    /// Test-support runner seam: open the next boundary of `run_id` (the model
    /// returned tool calls).
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn open_next_boundary_for_test(
        &self,
        run_id: &RunId,
    ) -> Result<u64, CoreBoundaryStageError> {
        self.open_next_boundary(run_id)
    }

    /// Test-support runner seam: consume the exact boundary like
    /// `execute_calling_llm_request` does, applying every accepted durable
    /// delivery in order (its witness becomes `Applied`). With `accept_durable ==
    /// false` the boundary behaves like an extraction or noncommitting
    /// live-bridge boundary and refuses durable deliveries.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub async fn take_boundary_for_test(
        &self,
        run_id: &RunId,
        accept_durable: bool,
    ) -> Result<BoundaryTakeForTest, CoreBoundaryStageError> {
        let acceptance = if accept_durable {
            crate::lifecycle::boundary_delivery::BoundaryDeliveryAcceptance::RequestOnlyAndDurable
        } else {
            crate::lifecycle::boundary_delivery::BoundaryDeliveryAcceptance::RequestOnly
        };
        let taken = self
            .take_pending_at_exact_boundary(run_id, acceptance)
            .await?;
        let applied_durable = taken
            .durable
            .into_iter()
            .filter_map(|accepted| {
                self.record_durable_apply(&accepted.witness)
                    .then_some(accepted.appends)
            })
            .collect();
        Ok(BoundaryTakeForTest {
            request_only: taken.request_only,
            applied_durable,
        })
    }

    /// Test-support seam: whether request-only context is registered at the
    /// open boundary.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn has_registered_request_only_delivery_for_test(&self) -> bool {
        matches!(
            &self.boundary.lock().window,
            TransientTurnContextBoundaryWindow::Open {
                request_only: Some(_),
                ..
            }
        )
    }

    /// Test-support seam: how often a runner of this actor decided to keep
    /// its boundary open, or its park, for an acknowledged durable delivery
    /// that had not registered. A row waits for this count to move, or for
    /// the take to return, to know which of the two the runner did.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pending_admission_waits_entered_for_test(&self) -> u64 {
        self.boundary
            .pending_admission_waits_entered
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Test-support seam: whether a delivery is registered and waiting.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn has_waiting_delivery_for_test(&self) -> bool {
        let lifecycle = self.boundary.lock();
        lifecycle.next_boundary_durable.is_some()
            || lifecycle.next_boundary_request_only.is_some()
            || matches!(
                &lifecycle.window,
                TransientTurnContextBoundaryWindow::Open { request_only, durable, .. }
                    if request_only.is_some() || durable.is_some()
            )
    }

    #[cfg(test)]
    pub(crate) fn active_run_for_test(&self) -> Option<RunId> {
        self.boundary.lock().active_run.clone()
    }

    #[cfg(test)]
    pub(crate) fn has_registered_durable_for_test(&self) -> bool {
        let lifecycle = self.boundary.lock();
        lifecycle.next_boundary_durable.is_some()
            || matches!(
                &lifecycle.window,
                TransientTurnContextBoundaryWindow::Open {
                    durable: Some(_),
                    ..
                }
            )
    }

    #[cfg(test)]
    pub(crate) fn has_registered_request_only_for_test(&self) -> bool {
        matches!(
            &self.boundary.lock().window,
            TransientTurnContextBoundaryWindow::Open {
                request_only: Some(_),
                ..
            }
        )
    }
}
/// Typed terminal-lifecycle projection of the canonical
/// [`session_document::SessionDocumentMachineAuthority`] `session_lifecycle_terminal`
/// fact.
///
/// The machine owns archive lifecycle truth for ALL profiles (LUC-524 R004
/// fold): both the runtime-backed and the store-only archive paths drive the
/// machine's `ArchiveSessionDocument` input, and this reserved-key field is
/// the machine-realized durable projection of the emitted verdict — the shell
/// realizes it, it never decides it. `RuntimeState::Retired` is the runtime
/// realization of the SAME verdict; the fail-closed realization order (durable
/// document commit first, runtime retire second) keeps the two projections
/// convergent. A two-variant enum (rather than a bare bool) keeps future
/// terminal classes — e.g. `Destroyed` — extending the type rather than the
/// call sites.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionLifecycleTerminal {
    /// The session is live / resumable.
    Active,
    /// The session has been archived and is terminal.
    Archived,
}

impl SessionLifecycleTerminal {
    /// Whether this terminal fact marks the session as archived.
    #[must_use]
    pub fn is_archived(self) -> bool {
        matches!(self, Self::Archived)
    }
}

impl From<SessionLifecycleTerminal> for session_document::SessionDocumentLifecycle {
    fn from(value: SessionLifecycleTerminal) -> Self {
        match value {
            SessionLifecycleTerminal::Active => Self::Active,
            SessionLifecycleTerminal::Archived => Self::Archived,
        }
    }
}

impl From<session_document::SessionDocumentLifecycle> for SessionLifecycleTerminal {
    fn from(value: session_document::SessionDocumentLifecycle) -> Self {
        match value {
            session_document::SessionDocumentLifecycle::Active => Self::Active,
            session_document::SessionDocumentLifecycle::Archived => Self::Archived,
        }
    }
}

/// Where a resumed run re-enters its loop.
///
/// A durable session commits every inner-loop round twice: once after the
/// model call and once after the tools. The first commit stages the round's
/// assistant message here instead of in the transcript, so a run that ends
/// between the two commits never leaves a tool call without its result; the
/// second commit puts the message and its results into the transcript
/// together. The resume point names which of the two the last committed
/// round reached.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunResumePoint {
    /// The round's assistant message, with its tool calls, is committed here
    /// and its results are not. A resumed run dispatches exactly these calls
    /// again, under the same call ids, without calling the model.
    ToolsPending {
        /// The round's assistant message as the model returned it.
        assistant_message: BlockAssistantMessage,
    },
    /// The round's tool results are committed, or the run has not called the
    /// model yet. A resumed run makes the next model call.
    AwaitingModel,
}

/// Run-scoped loop state a resumed run restores.
///
/// The agent loop owns these fields and may add more; other components treat
/// the value as opaque and carry it unchanged.
///
/// Nothing else of the loop needs carrying across a restart: no assistant
/// message id is reserved at a round commit (the provider turn that reserved
/// one has already committed its message, and a staged message keeps its own
/// id), a sticky model fallback is published before the request that uses it,
/// and a parked compaction check is consumed before the model response a
/// round commit follows. Extraction never takes a round commit.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RunLoopCarryOver {
    /// Model calls the run has completed.
    #[serde(default)]
    pub turn_count: u32,
    /// Tool calls the run has completed.
    #[serde(default)]
    pub tool_call_count: u32,
    /// Whether the run has already produced visible or actionable output,
    /// which the empty-output verdict of a later model call reads.
    #[serde(default)]
    pub has_visible_or_actionable_output: bool,
    /// Wall clock the run's turn horizon had used when the round committed.
    /// A resumed run continues the remaining horizon, not a fresh one.
    #[serde(default)]
    pub turn_elapsed_ms: u64,
    /// The run's usage account when the round committed. It only restores
    /// the run's own usage on its result; the session's usage total stays the
    /// one source of truth for what was spent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<RunUsageCarryOver>,
    /// Asynchronous operations the committed round registered and the run had
    /// not seen settle, with the call that started each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_ops: Vec<RoundPendingOperation>,
    /// A permanent model routing request a tool of this run staged; it is
    /// promoted only when the run reaches its clean end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged_model_routing: Option<StagedModelRoutingCarryOver>,
    /// The sequence number of the run's latest model request, as hooks see it
    /// (`HookModelOperation`): a resumed run continues the numbering.
    #[serde(default)]
    pub model_operation_sequence: u64,
    /// The declaration of no action the committed round's tools recorded on
    /// the turn, written by the round's commit after its tools. A resumed
    /// run that reads a word it knows ends as declared, at its boundary,
    /// without asking the model again. The reason is the carried vocabulary:
    /// a word this build does not know is kept, and the resumed run then
    /// continues as a run without the member does, with its next model
    /// request. A build that does not know the member ignores it and does
    /// the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_action: Option<crate::no_action::NoActionDeclaration>,
}

/// The usage account of an open run: the session total it started from and
/// one row per provider call it made.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RunUsageCarryOver {
    /// The session's reported usage total when the run started.
    #[serde(default)]
    pub baseline: crate::types::Usage,
    /// The run's provider calls, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<crate::types::TurnUsage>,
}

/// One asynchronous operation a committed round registered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundPendingOperation {
    /// Provider tool call id of the call that started the operation.
    pub call_id: String,
    /// The operation and how the run waits for it.
    pub operation: crate::ops::AsyncOpRef,
}

/// A permanent routing request a tool staged in the open run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedModelRoutingCarryOver {
    /// The request identity the staging tool returned to the model.
    pub request_id: crate::image_generation::SwitchTurnRequestId,
    /// The model the run asked to keep.
    pub target_model: crate::lifecycle::run_primitive::ModelId,
}

/// Durable cursor of an open run in a durable session.
///
/// Every round commit writes it into the session document under
/// [`SESSION_RUN_CURSOR_KEY`]; the run's final save removes it. It names the
/// run, the inputs bound to it, the last committed round and where the run
/// resumes, so recovery can continue the same run instead of running its
/// input again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SessionRunCursor {
    /// The open run.
    pub run_id: RunId,
    /// Every input bound to the run so far: the input that started it and
    /// each steer or peer input applied at one of its round boundaries.
    pub bound_input_ids: Vec<InputId>,
    /// Zero-based index of the last committed round.
    pub round: u64,
    /// Where the run resumes.
    pub resume_point: RunResumePoint,
    /// Loop state the resumed run restores.
    #[serde(default)]
    pub loop_state: RunLoopCarryOver,
    /// The run re-based its session's committed base (a WholeBlob run whose
    /// transcript a compaction rewrote; see
    /// [`crate::SessionCheckpointer::rebase_run`]), with this commit or an
    /// earlier one: its inputs are already in the committed history, so a
    /// failure of the run never replays them. They end with the run:
    /// consumed where the run ends in a terminal of its own, abandoned
    /// otherwise. Set on the re-base's own commit and on every later commit
    /// of the run, a resumed run's included. A cursor without the field
    /// reads `false`, and a cursor that is `false` is written without it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub rebased: bool,
}

// serde's `skip_serializing_if` passes the field by reference.
fn is_false(value: &bool) -> bool {
    !*value
}

impl SessionRunCursor {
    /// A cursor with default loop state, of a run that has not re-based.
    #[must_use]
    pub fn new(
        run_id: RunId,
        bound_input_ids: Vec<InputId>,
        round: u64,
        resume_point: RunResumePoint,
    ) -> Self {
        Self {
            run_id,
            bound_input_ids,
            round,
            resume_point,
            loop_state: RunLoopCarryOver::default(),
            rebased: false,
        }
    }
}

/// Deduplication key a tool sees for one call of one round of one run.
///
/// A resumed run dispatches the calls of a round whose results were not
/// committed again, under the same key, so a tool with external effects can
/// recognize a repeat. A round that had no committed model response is asked
/// of the model again, and a provider may reuse a call id for a different
/// call; the digest of the call's tool name and arguments keeps such calls
/// apart, so a repeat is only a call with the same name and arguments.
///
/// Build it with [`ToolCallDedupeKey::new`], which computes the digest, so
/// every producer derives the same key for the same call.
///
/// Every kind of tool receives it unchanged: an in-process tool from
/// [`crate::ToolDispatchContext::tool_call_dedupe_key`], an MCP tool as the
/// `tools/call` `_meta` entry [`crate::TOOL_CALL_DEDUPE_KEY_META_KEY`], and a
/// callback tool as the `dedupe_key` of its request or pending call. A call
/// outside an agent-loop round has no key.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ToolCallDedupeKey {
    /// The run the call belongs to.
    pub run_id: RunId,
    /// Zero-based round index within the run.
    pub round: u64,
    /// Provider tool call id.
    pub call_id: String,
    /// [`tool_call_digest`] of the call's tool name and arguments: 64
    /// lowercase hex characters.
    pub call_digest: String,
}

impl ToolCallDedupeKey {
    /// The key of the call `call_id` to `tool_name` with `arguments`, in
    /// round `round` of run `run_id`. Arguments that are not valid JSON are
    /// an error.
    pub fn new(
        run_id: RunId,
        round: u64,
        call_id: impl Into<String>,
        tool_name: &str,
        arguments: &serde_json::value::RawValue,
    ) -> Result<Self, serde_json::Error> {
        Ok(Self {
            run_id,
            round,
            call_id: call_id.into(),
            call_digest: tool_call_digest(tool_name, arguments)?,
        })
    }
}

/// Domain prefix of [`tool_call_digest`]: it names the digest and its
/// version, so no other digest Core computes can collide with it.
const TOOL_CALL_DIGEST_DOMAIN: &[u8] = b"meerkat.tool_call_digest.v1\0";

/// The digest [`ToolCallDedupeKey::call_digest`] carries for one call.
///
/// Byte for byte, it is the lowercase hex SHA-256 of, in order:
/// 1. the ASCII bytes `meerkat.tool_call_digest.v1` and one zero byte;
/// 2. the tool name's UTF-8 bytes;
/// 3. one zero byte;
/// 4. the arguments' canonical JSON: the same JSON value written without
///    insignificant whitespace, with every object's keys sorted by their
///    bytes, strings escaped as `serde_json` writes them and numbers as
///    `serde_json` prints them. This is the form the transcript persists tool
///    arguments in.
///
/// Canonical JSON never contains a raw zero byte, so the name and the
/// arguments cannot shift into each other. Arguments that are not valid JSON
/// are an error.
pub fn tool_call_digest(
    tool_name: &str,
    arguments: &serde_json::value::RawValue,
) -> Result<String, serde_json::Error> {
    use std::fmt::Write as _;

    let canonical = crate::types::canonicalize_raw_json(arguments)?;
    let mut hasher = Sha256::new();
    hasher.update(TOOL_CALL_DIGEST_DOMAIN);
    hasher.update(tool_name.as_bytes());
    hasher.update([0_u8]);
    hasher.update(canonical.get().as_bytes());
    let digest: [u8; 32] = hasher.finalize().into();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tool_call_dedupe_key_tests {
    use super::*;

    fn raw(json: &str) -> Box<serde_json::value::RawValue> {
        serde_json::value::RawValue::from_string(json.to_string()).unwrap()
    }

    // Unrun until the candidate's validation: the policy forbids Cargo while
    // the batch is implemented.
    #[test]
    fn digest_matches_the_documented_bytes() {
        // sha256(b"meerkat.tool_call_digest.v1\0" + b"search" + b"\0" +
        //        b"{\"a\":\"x\",\"b\":1}"), computed outside Rust.
        assert_eq!(
            tool_call_digest("search", &raw(r#"{ "b": 1, "a": "x" }"#)).unwrap(),
            "38b1125ea162352a034af675380c760044701e87c5f410996c40011108edaea9"
        );
    }

    #[test]
    fn key_order_and_whitespace_do_not_change_the_digest() {
        assert_eq!(
            tool_call_digest("search", &raw(r#"{"a":"x","b":1}"#)).unwrap(),
            tool_call_digest("search", &raw(r#"{ "b" : 1 , "a" : "x" }"#)).unwrap()
        );
    }

    #[test]
    fn name_and_arguments_each_change_the_digest() {
        let base = tool_call_digest("search", &raw(r#"{"a":"x","b":1}"#)).unwrap();
        assert_eq!(
            tool_call_digest("search", &raw(r#"{"a":"x","b":2}"#)).unwrap(),
            "4c4b76e5b56910cab7d1a55f45dafc4a2a975b6886964503339567f67336dea3"
        );
        assert_ne!(
            base,
            tool_call_digest("fetch", &raw(r#"{"a":"x","b":1}"#)).unwrap()
        );
    }

    #[test]
    fn new_binds_the_digest() {
        let run_id = RunId::new();
        let key = ToolCallDedupeKey::new(
            run_id.clone(),
            3,
            "call-1",
            "search",
            &raw(r#"{"b":1,"a":"x"}"#),
        )
        .unwrap();
        assert_eq!(key.run_id, run_id);
        assert_eq!(key.round, 3);
        assert_eq!(key.call_id, "call-1");
        assert_eq!(
            key.call_digest,
            "38b1125ea162352a034af675380c760044701e87c5f410996c40011108edaea9"
        );
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod run_cursor_rebased_tests {
    use super::*;

    /// The re-based flag survives the cursor's round trip, a cursor written
    /// without it reads as not re-based, and a cursor that is not re-based is
    /// written exactly as before the field existed.
    #[test]
    fn the_rebased_flag_round_trips_and_reads_false_when_absent() {
        let mut cursor =
            SessionRunCursor::new(RunId::new(), Vec::new(), 2, RunResumePoint::AwaitingModel);
        let plain = serde_json::to_value(&cursor).expect("the cursor serializes");
        assert!(plain.get("rebased").is_none(), "{plain}");
        let read: SessionRunCursor =
            serde_json::from_value(plain).expect("a cursor without the flag reads");
        assert!(!read.rebased);

        cursor.rebased = true;
        let marked = serde_json::to_value(&cursor).expect("the cursor serializes");
        assert_eq!(marked.get("rebased"), Some(&serde_json::Value::Bool(true)));
        let read: SessionRunCursor =
            serde_json::from_value(marked).expect("a re-based cursor reads");
        assert_eq!(read, cursor);
    }
}

/// Durable control state for deferred first-turn prompt and staged callback tool results.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct SessionDeferredTurnState {
    #[serde(default, skip_serializing_if = "DeferredFirstTurnPhase::is_inactive")]
    pub(crate) first_turn_phase: DeferredFirstTurnPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pending_initial_prompt: Option<PendingDeferredPrompt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) pending_tool_results: Vec<PendingToolResultsMessage>,
}

/// Canonical lifecycle phase for the session's deferred first turn.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DeferredFirstTurnPhase {
    /// The session was not created in deferred-first-turn mode.
    #[default]
    Inactive,
    /// The session exists durably but the first turn has not started yet.
    Pending,
    /// The first turn has started; build-only overrides are no longer legal.
    Consumed,
}

impl DeferredFirstTurnPhase {
    pub fn is_inactive(&self) -> bool {
        matches!(self, Self::Inactive)
    }
}

impl From<DeferredFirstTurnPhase> for session_document::SessionFirstTurnPhase {
    fn from(value: DeferredFirstTurnPhase) -> Self {
        match value {
            DeferredFirstTurnPhase::Inactive => Self::Inactive,
            DeferredFirstTurnPhase::Pending => Self::Pending,
            DeferredFirstTurnPhase::Consumed => Self::Consumed,
        }
    }
}

impl From<session_document::SessionFirstTurnPhase> for DeferredFirstTurnPhase {
    fn from(value: session_document::SessionFirstTurnPhase) -> Self {
        match value {
            session_document::SessionFirstTurnPhase::Inactive => Self::Inactive,
            session_document::SessionFirstTurnPhase::Pending => Self::Pending,
            session_document::SessionFirstTurnPhase::Consumed => Self::Consumed,
        }
    }
}

fn is_default_hook_run_overrides(value: &crate::HookRunOverrides) -> bool {
    value == &crate::HookRunOverrides::default()
}

fn is_default_call_timeout_override(value: &crate::CallTimeoutOverride) -> bool {
    value == &crate::CallTimeoutOverride::default()
}

fn is_tool_filter_all(value: &ToolFilter) -> bool {
    matches!(value, ToolFilter::All)
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// Derive the machine-owned capability base filter from the current image-tool-results support.
pub fn capability_base_filter_for_image_tool_results(image_tool_results: bool) -> ToolFilter {
    if image_tool_results {
        ToolFilter::All
    } else {
        ToolFilter::Deny([VIEW_IMAGE_TOOL_NAME.to_string()].into_iter().collect())
    }
}

/// Persisted witness for a durable tool-visibility name.
///
/// `last_seen_provenance` is the single typed identity owner. The formatted
/// `stable_owner_key` string is a read-only projection derived on demand via
/// [`crate::tool_catalog::stable_owner_key_from_provenance`], never stored
/// beside the owner.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub struct ToolVisibilityWitness {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_provenance: Option<ToolProvenance>,
}

impl ToolVisibilityWitness {
    pub fn has_identity_witness(&self) -> bool {
        self.last_seen_provenance.is_some()
    }
}

/// Typed authority value for a deferred-tool load request.
///
/// The public/effect seam carries the requested route name and provenance
/// witness as one value. Canonical owners may project this into name-indexed
/// maps internally, but callers do not get to make a map key the authority.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub struct DeferredToolLoadAuthority {
    pub name: ToolName,
    pub witness: ToolVisibilityWitness,
}

impl DeferredToolLoadAuthority {
    pub fn new(name: impl Into<ToolName>, witness: ToolVisibilityWitness) -> Self {
        Self {
            name: name.into(),
            witness,
        }
    }

    pub fn into_parts(self) -> (ToolName, ToolVisibilityWitness) {
        (self.name, self.witness)
    }
}

/// Durable tool-filter intent paired with the witnesses that made the names
/// authoritative at capture time.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub struct WitnessedToolFilter {
    pub filter: ToolFilter,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub witnesses: BTreeMap<ToolName, ToolVisibilityWitness>,
}

impl WitnessedToolFilter {
    pub fn new(filter: ToolFilter, witnesses: BTreeMap<ToolName, ToolVisibilityWitness>) -> Self {
        Self { filter, witnesses }
    }

    pub fn into_parts(self) -> (ToolFilter, BTreeMap<ToolName, ToolVisibilityWitness>) {
        (self.filter, self.witnesses)
    }
}

/// Opaque parent/composition-authorized inherited tool visibility handoff.
///
/// The filter and witnesses are intentionally not public fields. Callers that
/// need to hand inherited visibility to a child build must obtain this from an
/// AgentFactory-minted parent composition authority; they cannot write
/// canonical session visibility state directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InheritedToolVisibilityAuthority {
    filter: ToolFilter,
    witnesses: BTreeMap<ToolName, ToolVisibilityWitness>,
}

impl InheritedToolVisibilityAuthority {
    pub(crate) fn from_generated_composition_authority(
        filter: ToolFilter,
        witnesses: BTreeMap<ToolName, ToolVisibilityWitness>,
    ) -> Self {
        Self { filter, witnesses }
    }

    pub fn filter(&self) -> &ToolFilter {
        &self.filter
    }

    pub fn witnesses(&self) -> &BTreeMap<ToolName, ToolVisibilityWitness> {
        &self.witnesses
    }

    /// Narrow this recorded ceiling with a new handoff. A conflicting source
    /// is dropped from an incoming allow-list; a conflicting deny-list is
    /// refused, not repaired by removing a denial.
    pub fn narrowed_with(&self, other: &Self) -> Result<Self, InheritedVisibilityConflict> {
        let mut result = self.clone();
        other
            .clone()
            .apply_to_retained(&mut result.filter, &mut result.witnesses)?;
        Ok(result.into_filter_handoff())
    }

    /// Unlike the session's durable map, a handoff witnesses only the names
    /// of this filter. It conveys no identity for a tool it does not name.
    fn into_filter_handoff(mut self) -> Self {
        match &self.filter {
            ToolFilter::All => self.witnesses.clear(),
            ToolFilter::Allow(names) | ToolFilter::Deny(names) => {
                self.witnesses
                    .retain(|name, _| names.contains(name.as_str()));
            }
        }
        self
    }

    /// Apply a handoff to the recorded filter and its witness map. The agent
    /// builder passes the full map, including witnesses used by other layers:
    /// their identities must not be overwritten. A refusal changes neither.
    pub(crate) fn apply_to_retained(
        self,
        retained_filter: &mut ToolFilter,
        retained_witnesses: &mut BTreeMap<ToolName, ToolVisibilityWitness>,
    ) -> Result<(), InheritedVisibilityConflict> {
        let Self {
            mut filter,
            mut witnesses,
        } = self;
        let conflicts: Vec<_> = witnesses
            .iter()
            .filter_map(|(name, witness)| {
                let retained = retained_witnesses.get(name)?;
                (!crate::tool_scope::filter_witness_matches_catalog(witness, retained))
                    .then(|| name.clone())
            })
            .collect();
        if !conflicts.is_empty() {
            let ToolFilter::Allow(names) = &mut filter else {
                return Err(InheritedVisibilityConflict { names: conflicts });
            };
            for name in conflicts {
                names.remove(name.as_str());
                witnesses.remove(&name);
            }
        }
        *retained_filter = retained_filter.narrowed_by(&filter);
        for (name, witness) in witnesses {
            retained_witnesses.entry(name).or_insert(witness);
        }
        Ok(())
    }
}

/// Two inherited visibility ceilings witness the same tool names under
/// different identities, and the combined ceiling cannot drop them.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("inherited tool visibility ceilings conflict on the identity of {names:?}")]
pub struct InheritedVisibilityConflict {
    pub names: Vec<ToolName>,
}

/// A session's inherited tool-visibility ceiling, as its owner knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InheritedVisibilityEvidence {
    /// The session is known to have inherited no visibility ceiling.
    Unrestricted,
    /// The session's inherited ceiling.
    Ceiling(InheritedToolVisibilityAuthority),
}

impl InheritedVisibilityEvidence {
    /// Read the inherited filter of a committed session without depending on
    /// its launch policy or credentials. A missing record is not unrestricted.
    pub fn from_committed_session(session: &Session) -> Result<Self, PredecessorRestrictionsError> {
        Self::from_metadata_map(session.metadata())
    }

    /// The metadata-only version of [`Self::from_committed_session`]. The
    /// caller is responsible for obtaining the exact session's committed map.
    pub fn from_metadata_map(
        metadata: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<Self, PredecessorRestrictionsError> {
        let retained = Self::read_retained_filter(metadata)?;
        if matches!(retained.filter, ToolFilter::All) {
            Ok(Self::Unrestricted)
        } else {
            Ok(Self::Ceiling(retained.into_filter_handoff()))
        }
    }

    /// Compose a new handoff on the exact document being resumed. If a caller
    /// already chose build categories from `prepared`, that evidence must still
    /// agree. Check the original request against *all* retained witnesses before
    /// exporting only those named by the resulting filter. The document is not
    /// mutated. An explicit `All` remains distinguishable from no handoff.
    pub fn same_session_handoff(
        session: &Session,
        prepared: Option<&Self>,
        requested: Option<&InheritedToolVisibilityAuthority>,
    ) -> Result<Option<InheritedToolVisibilityAuthority>, SameSessionVisibilityError> {
        let mut retained = Self::read_retained_filter(session.metadata())?;
        if let Some(prepared) = prepared {
            let agrees = match prepared {
                Self::Unrestricted => matches!(retained.filter, ToolFilter::All),
                Self::Ceiling(prior) => {
                    prior.filter == retained.filter
                        && prior
                            .witnesses
                            .iter()
                            .all(|(name, witness)| retained.witnesses.get(name) == Some(witness))
                }
            };
            if !agrees {
                return Err(SameSessionVisibilityError::Changed);
            }
        }
        if let Some(requested) = requested {
            requested
                .clone()
                .apply_to_retained(&mut retained.filter, &mut retained.witnesses)?;
        } else if matches!(retained.filter, ToolFilter::All) {
            return Ok(None);
        }
        Ok(Some(retained.into_filter_handoff()))
    }

    // Keep the complete witness map private until the requested handoff has
    // been checked. The recorded inherited filter must prove its own names.
    fn read_retained_filter(
        metadata: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<InheritedToolVisibilityAuthority, PredecessorRestrictionsError> {
        let state = try_tool_visibility_state_from_map(metadata)
            .map_err(|error| PredecessorRestrictionsError::Malformed(error.to_string()))?
            .ok_or(PredecessorRestrictionsError::MissingVisibilityRecord)?;
        let filter = state.inherited_base_filter;
        if let ToolFilter::Allow(names) | ToolFilter::Deny(names) = &filter {
            let mut missing: Vec<_> = names
                .iter()
                .filter(|name| {
                    !state
                        .filter_witnesses
                        .get(name.as_str())
                        .is_some_and(ToolVisibilityWitness::has_identity_witness)
                })
                .cloned()
                .collect();
            if !missing.is_empty() {
                missing.sort_unstable();
                return Err(PredecessorRestrictionsError::MissingInheritedWitnesses {
                    names: missing,
                });
            }
        }
        Ok(InheritedToolVisibilityAuthority {
            filter,
            witnesses: state.filter_witnesses,
        })
    }
}

/// A same-session rebuild cannot hand the selected tool visibility to its provisioner.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SameSessionVisibilityError {
    #[error(transparent)]
    Record(#[from] PredecessorRestrictionsError),
    #[error("the inherited tool visibility changed after build categories were selected")]
    Changed,
    #[error(transparent)]
    Conflict(#[from] InheritedVisibilityConflict),
}

/// The restrictions a session inherited from its spawner, as its owner
/// knows them: the launch tool access policy, the visibility ceiling and the
/// auth binding its credentials resolve through.
///
/// A successor that replaces the session (a respawn) must keep them. Only a
/// session owner issues this: from the session's committed record, or from
/// the exact build handoff it installed when it created the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PredecessorToolRestrictions {
    launch: crate::ops::SpawnToolAccessPolicy,
    visibility: InheritedVisibilityEvidence,
    auth_binding: Option<crate::AuthBindingRef>,
    /// The provider the session's build resolved its credentials for through
    /// `auth_binding`; `None` when the owner does not know it.
    auth_provider: Option<crate::Provider>,
}

/// Why a session owner cannot state a session's inherited restrictions.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PredecessorRestrictionsError {
    /// The session predates recording its launch tool access policy.
    #[error("the session has no recorded launch tool access policy")]
    MissingLaunchPolicy,
    /// The session has no canonical tool-visibility record.
    #[error("the session has no canonical tool visibility record")]
    MissingVisibilityRecord,
    /// The recorded inherited ceiling names tools whose identity witnesses
    /// are gone: the ceiling cannot be handed on, and it is not "unrestricted".
    #[error("the recorded inherited tool ceiling has no identity witness for {names:?}")]
    MissingInheritedWitnesses { names: Vec<ToolName> },
    /// The session's committed metadata does not decode.
    #[error("the session's committed restriction metadata is malformed: {0}")]
    Malformed(String),
}

impl PredecessorToolRestrictions {
    /// The restrictions an owner handed to the build that created a session:
    /// its resolved launch policy (`None` is unrestricted) and its inherited
    /// ceiling (`None` is none inherited).
    pub fn from_build_handoff(
        launch: Option<crate::ops::ToolAccessPolicy>,
        visibility: Option<InheritedToolVisibilityAuthority>,
    ) -> Self {
        Self {
            launch: crate::ops::SpawnToolAccessPolicy::from_launch(launch),
            visibility: visibility.map_or(
                InheritedVisibilityEvidence::Unrestricted,
                InheritedVisibilityEvidence::Ceiling,
            ),
            auth_binding: None,
            auth_provider: None,
        }
    }

    /// The same restrictions, with the auth binding the session's build
    /// resolved its credentials through and the provider it resolved them
    /// for (`None` when unknown).
    pub fn with_auth_binding(
        mut self,
        auth_binding: Option<crate::AuthBindingRef>,
        auth_provider: Option<crate::Provider>,
    ) -> Self {
        self.auth_binding = auth_binding;
        self.auth_provider = auth_provider;
        self
    }

    /// The restrictions a build request resolves to, for a session owner
    /// that records them without building an agent. A resumed session (build
    /// intent `Resume`) keeps
    /// its own recorded restrictions: an explicit launch policy replaces the
    /// recorded one (as the factory resolves it) and an explicit ceiling
    /// narrows the recorded one. A fresh session has exactly the request's
    /// restrictions.
    pub fn from_build_request(
        build: Option<&crate::service::SessionBuildOptions>,
    ) -> Result<Self, PredecessorRestrictionsError> {
        let explicit_launch = build
            .and_then(|build| build.tool_access_policy.clone())
            .filter(|policy| !matches!(policy, crate::ops::ToolAccessPolicy::Inherit));
        let explicit_ceiling = build.and_then(|build| build.initial_tool_visibility_state.clone());
        let explicit_auth_binding = build.and_then(|build| build.auth_binding.clone());
        let explicit_provider = build.and_then(|build| build.provider);
        // Only a build that continues a session has recorded restrictions; a
        // minted session's carrier holds a pre-assigned id and nothing else.
        let resumed = build.and_then(|build| match build.session_build_intent() {
            crate::service::SessionBuildIntent::Resume => build.resume_session.as_ref(),
            crate::service::SessionBuildIntent::Mint => None,
        });
        let Some(resumed) = resumed else {
            return Ok(Self::from_build_handoff(explicit_launch, explicit_ceiling)
                .with_auth_binding(explicit_auth_binding, explicit_provider));
        };
        let recorded = Self::from_committed_session(resumed)?;
        let launch = match explicit_launch {
            Some(policy) => crate::ops::SpawnToolAccessPolicy::from_launch(Some(policy)),
            None => recorded.launch,
        };
        let visibility = match (recorded.visibility, explicit_ceiling) {
            (visibility, None) => visibility,
            (InheritedVisibilityEvidence::Unrestricted, Some(explicit)) => {
                InheritedVisibilityEvidence::Ceiling(explicit)
            }
            (InheritedVisibilityEvidence::Ceiling(recorded), Some(explicit)) => {
                InheritedVisibilityEvidence::Ceiling(
                    recorded.narrowed_with(&explicit).map_err(|error| {
                        PredecessorRestrictionsError::Malformed(error.to_string())
                    })?,
                )
            }
        };
        // A resume re-resolves the session's recorded binding unless the
        // build names one, as the factory does.
        let auth_binding = explicit_auth_binding.or(recorded.auth_binding);
        let auth_provider = explicit_provider.or(recorded.auth_provider);
        Ok(Self {
            launch,
            visibility,
            auth_binding,
            auth_provider,
        })
    }

    /// The restrictions recorded in a session's committed body. Missing
    /// evidence is an error, never "unrestricted".
    pub fn from_committed_session(session: &Session) -> Result<Self, PredecessorRestrictionsError> {
        Self::from_metadata_map(session.metadata())
    }

    /// The restrictions recorded in a session's committed metadata map, read
    /// without its transcript: the same keys and checks as
    /// [`Self::from_committed_session`]. Missing evidence is an error, never
    /// "unrestricted".
    pub fn from_metadata_map(
        session_metadata: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<Self, PredecessorRestrictionsError> {
        let metadata = try_session_metadata_from_map(session_metadata)
            .map_err(|error| PredecessorRestrictionsError::Malformed(error.to_string()))?;
        let auth_binding = metadata
            .as_ref()
            .and_then(|metadata| metadata.auth_binding.clone());
        let auth_provider = metadata.as_ref().map(|metadata| metadata.provider);
        let launch = metadata
            .and_then(|metadata| metadata.tooling.spawn_tool_access_policy)
            .ok_or(PredecessorRestrictionsError::MissingLaunchPolicy)?;
        let visibility = InheritedVisibilityEvidence::from_metadata_map(session_metadata)?;
        Ok(Self {
            launch,
            visibility,
            auth_binding,
            auth_provider,
        })
    }

    /// The inherited launch policy (`None` is unrestricted).
    pub fn launch_policy(&self) -> Option<crate::ops::ToolAccessPolicy> {
        self.launch.clone().into_launch()
    }

    /// The inherited visibility ceiling, if any.
    pub fn inherited_visibility(&self) -> Option<&InheritedToolVisibilityAuthority> {
        match &self.visibility {
            InheritedVisibilityEvidence::Unrestricted => None,
            InheritedVisibilityEvidence::Ceiling(authority) => Some(authority),
        }
    }

    /// The auth binding the session's credentials resolve through (`None`
    /// when its build named none).
    pub fn auth_binding(&self) -> Option<&crate::AuthBindingRef> {
        self.auth_binding.as_ref()
    }

    /// The recorded auth binding, only for a build on the provider it was
    /// recorded for. A binding serves one provider, so a successor on another
    /// provider (or an unknown one) gets none and selects its own.
    pub fn auth_binding_for_provider(
        &self,
        provider: crate::Provider,
    ) -> Option<&crate::AuthBindingRef> {
        self.auth_binding
            .as_ref()
            .filter(|_| self.auth_provider == Some(provider))
    }
}

/// Canonical durable session-local tool visibility intent.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub struct SessionToolVisibilityState {
    #[serde(default, skip_serializing_if = "is_tool_filter_all")]
    pub capability_base_filter: ToolFilter,
    #[serde(default, skip_serializing_if = "is_tool_filter_all")]
    pub inherited_base_filter: ToolFilter,
    /// The tools the session's execution policy makes unreachable by name
    /// (a deny list, or the complement of an allow list), hidden from the
    /// visible scope. Recomputed from the policy on every build, like
    /// `capability_base_filter`; conditional policy (read-only intent,
    /// consequence policy) never lands here and is refused at call time.
    #[serde(default, skip_serializing_if = "is_tool_filter_all")]
    pub policy_base_filter: ToolFilter,
    #[serde(default, skip_serializing_if = "is_tool_filter_all")]
    pub active_filter: ToolFilter,
    #[serde(default, skip_serializing_if = "is_tool_filter_all")]
    pub staged_filter: ToolFilter,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub active_requested_deferred_names: BTreeSet<ToolName>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub staged_requested_deferred_names: BTreeSet<ToolName>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub active_revision: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub staged_revision: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub requested_witnesses: BTreeMap<ToolName, ToolVisibilityWitness>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub filter_witnesses: BTreeMap<ToolName, ToolVisibilityWitness>,
    /// The names this build marked grant-gated: hidden until a live scoped
    /// tool grant opens them. Recomputed on every build, like
    /// `policy_base_filter`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub tool_grant_gated_names: BTreeSet<ToolName>,
    /// The gated names a live grant opened at the last model-request
    /// boundary. Persisted with the rest of the projection, so the durable
    /// projection stays the generated owner's exact one, but never restored:
    /// every build clears it, so a restored session starts closed until its
    /// first boundary adjudicates its grants.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub tool_grant_open_names: BTreeSet<ToolName>,
    /// The MCP servers this build marked grant-gated: every tool a gated
    /// server provides is gated, by its provenance, from the moment it
    /// appears. Recomputed on every build, like `tool_grant_gated_names`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub tool_grant_gated_servers: BTreeSet<String>,
    /// Whether this build gates every MCP server it does not configure
    /// ungated (`tool_grant_ungated_servers`). Recomputed on every build.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tool_grant_gates_unconfigured_servers: bool,
    /// The servers this build configures ungated: while the mode above is
    /// on, the only MCP servers it does not gate. Recomputed on every build.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub tool_grant_ungated_servers: BTreeSet<String>,
    /// The role gate entries this build ignored as not mounted: never gated
    /// and never open. Recomputed on every build.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub tool_grant_not_mounted_names: BTreeSet<ToolName>,
}

impl SessionToolVisibilityState {
    /// The gated names no live grant opened: hidden from the model.
    #[must_use]
    pub fn closed_tool_grant_gated_names(&self) -> BTreeSet<ToolName> {
        self.tool_grant_gated_names
            .difference(&self.tool_grant_open_names)
            .cloned()
            .collect()
    }

    /// Whether this build's scoped tool grant gate gates the MCP server
    /// `server`: a server the gate names, or, while the build gates every
    /// server it does not configure ungated, any server outside its ungated
    /// servers. It answers through [`crate::tool_grant::server_is_grant_gated`],
    /// the shell's one server predicate, which states the machine's server
    /// guards in Rust.
    #[must_use]
    pub fn tool_grant_gates_server(&self, server: &str) -> bool {
        crate::tool_grant::server_is_grant_gated(
            &self.tool_grant_gated_servers,
            self.tool_grant_gates_unconfigured_servers,
            &self.tool_grant_ungated_servers,
            server,
        )
    }

    /// Whether the tool `name`, provided by `provenance`, is grant-gated: its
    /// name is gated, or it comes from an MCP server the gate gates. A host's
    /// callback tool or bundle is never MCP provenance, so the
    /// unconfigured-servers mode never gates it.
    #[must_use]
    pub fn tool_is_grant_gated(
        &self,
        name: &str,
        provenance: Option<&crate::types::ToolProvenance>,
    ) -> bool {
        self.tool_grant_gated_names.contains(name)
            || provenance.is_some_and(|provenance| {
                provenance.kind == crate::types::ToolSourceKind::Mcp
                    && self.tool_grant_gates_server(provenance.source_id.as_str())
            })
    }

    /// Whether the gate closes the tool `name`, provided by `provenance`: it
    /// is grant-gated and no live grant opened its name.
    #[must_use]
    pub fn tool_is_closed_by_grant_gate(
        &self,
        name: &str,
        provenance: Option<&crate::types::ToolProvenance>,
    ) -> bool {
        self.tool_is_grant_gated(name, provenance) && !self.tool_grant_open_names.contains(name)
    }

    /// Deterministic projection of the generated CallingLlm visibility
    /// boundary. This is a comparison witness only: semantic promotion still
    /// belongs to the generated visibility owner.
    #[cfg(test)]
    pub(crate) fn projected_boundary_applied(&self) -> Self {
        let mut projected = self.clone();
        projected.active_filter = self.staged_filter.clone();
        projected.active_requested_deferred_names = self.staged_requested_deferred_names.clone();
        projected.active_revision = self.staged_revision;
        projected
    }
}

/// Generated-authority-approved durable tool visibility projection.
///
/// Session metadata stores this as a projection of the generated visibility
/// owner. Code that only has raw `SessionToolVisibilityState` must first route
/// it through a `ToolVisibilityOwner`/`ToolScope` restore path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorizedSessionToolVisibilityState {
    state: SessionToolVisibilityState,
}

impl AuthorizedSessionToolVisibilityState {
    pub(crate) fn from_generated_authority(state: SessionToolVisibilityState) -> Self {
        Self { state }
    }

    pub fn as_state(&self) -> &SessionToolVisibilityState {
        &self.state
    }

    pub fn into_state(self) -> SessionToolVisibilityState {
        self.state
    }
}

/// Durable build-only session state required to faithfully recover and rebuild
/// a persisted session without surface-local shadow config.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub struct SessionBuildState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<crate::OutputSchema>,
    #[serde(default, skip_serializing_if = "is_default_hook_run_overrides")]
    pub hooks_override: crate::HookRunOverrides,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_limits: Option<crate::BudgetLimits>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recoverable_tool_defs: Vec<ToolDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub silent_comms_intents: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_inline_peer_notifications: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_context: Option<serde_json::Value>,
    /// The instruction sections the session's builds were given, in order:
    /// the sections named by the newest build that named any, or an empty
    /// list when a newer build wrote a prompt and named none.
    ///
    /// Durable configuration of the build, kept in this record; it is not a
    /// lifecycle fact and no machine owns it. Session-owned: a build that
    /// names sections records those (an empty list clears them), whether
    /// or not it writes a prompt: a resume that names sections and is given
    /// no system prompt records them and writes no prompt row, so the
    /// record can name sections that no prompt row holds. A build that
    /// names none and writes a prompt (a first build, or a resume given an
    /// explicit system prompt) records `Some(vec![])`. A build that names
    /// none and writes no prompt keeps what is recorded, so such a resume
    /// never erases them. `None` means the sections are not known: a
    /// session built by 0.9.14 or an earlier release, or one whose record
    /// such a release's resume erased.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_instructions: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_env: Option<HashMap<String, String>>,
    /// The session's own shell command timeout, in seconds (see
    /// `SessionBuildOptions::shell_timeout_secs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_timeout_secs: Option<std::num::NonZeroU64>,
    /// Compatibility projection of mob operator authority.
    ///
    /// `MobToolAuthorityContext` deliberately loses its generated authority
    /// seal when serialized; restored behavior must be approved by the
    /// generated runtime bridge before this projection can affect tools.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mob_tool_authority_context: Option<MobToolAuthorityContext>,
    #[serde(default, skip_serializing_if = "is_default_call_timeout_override")]
    pub call_timeout_override: crate::CallTimeoutOverride,
    /// Accepted per-session MCP attachment requests a restarted host
    /// re-stages through the native attachment owners. Requests, never
    /// permits: no credential, token or prepared control is recorded.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::mcp_session_intent::deserialize_recorded_intents"
    )]
    pub mcp_attachment_intents: Vec<crate::mcp_session_intent::McpSessionAttachmentIntent>,
    /// The last revision any of this session's MCP attachment intents took.
    /// Kept across removal so a revision is never reused.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub mcp_attachment_intent_revision: u64,
}

impl SessionBuildState {
    /// The build state a durable transcript fork commits for its child.
    ///
    /// A fork child continues its source's conversation under the source's
    /// session configuration, so every field the source's own recovery feeds
    /// into its next build is carried. Three kinds of field are not:
    ///
    /// - `mob_tool_authority_context`: mob operator authority belongs to the
    ///   source's member identity, not to a branch of its transcript.
    /// - `shell_env`: a secret-bearing launch environment. A resumed mob
    ///   member never replays it either.
    /// - `mcp_attachment_intents` and `mcp_attachment_intent_revision`: the
    ///   source's own accepted attachment requests, which a restarted host
    ///   re-stages for that session only. The child starts with none, and its
    ///   revision counter starts at zero.
    ///
    /// Every field is named below, so a new field does not compile until it
    /// is classified here.
    #[must_use]
    pub fn fork_child_projection(self) -> Self {
        let Self {
            output_schema,
            hooks_override,
            budget_limits,
            recoverable_tool_defs,
            silent_comms_intents,
            max_inline_peer_notifications,
            app_context,
            additional_instructions,
            shell_env: _,
            shell_timeout_secs,
            mob_tool_authority_context: _,
            call_timeout_override,
            mcp_attachment_intents: _,
            mcp_attachment_intent_revision: _,
        } = self;
        Self {
            output_schema,
            hooks_override,
            budget_limits,
            recoverable_tool_defs,
            silent_comms_intents,
            max_inline_peer_notifications,
            app_context,
            additional_instructions,
            shell_env: None,
            shell_timeout_secs,
            mob_tool_authority_context: None,
            call_timeout_override,
            mcp_attachment_intents: Vec::new(),
            mcp_attachment_intent_revision: 0,
        }
    }
}

/// Deferred create-time prompt staged for the next turn.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct PendingDeferredPrompt {
    pub prompt: ContentInput,
    pub accepted_at: SystemTime,
}

/// Staged callback tool results waiting to be admitted on the next turn seam.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PendingToolResultsMessage {
    pub results: Vec<ToolResult>,
    pub accepted_at: SystemTime,
}

/// Typed refusal at the deferred callback-result ingress seam.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DeferredToolResultsIngressError {
    #[error("callback result ingress contains duplicate tool id '{0}'")]
    DuplicateToolUseId(String),
    #[error("callback result for tool id '{0}' conflicts with its staged payload")]
    ConflictingRedelivery(String),
    #[error("callback result tool id '{0}' is outside the staged pending set")]
    WrongToolUseId(String),
}

/// Fixed engine failure retained while already-dispatched siblings settle.
/// This is historical execution data, never permission or retry authority.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DeferredToolBatchFailureKind {
    OperationObservationUnavailable,
    /// A mandatory PostTool hook failed for infrastructure reasons after its
    /// tool entered. The run ends with this exact hook error once the
    /// already-entered siblings have settled.
    PostToolHookInfrastructure(DeferredHookInfrastructureFailure),
}

/// The typed hook-infrastructure error a mandatory PostTool hook raised:
/// the hook could not launch, timed out, failed while running, or its
/// configuration was rejected. It is not a denial and grants nothing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "failure", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum DeferredHookInfrastructureFailure {
    LaunchRefused {
        hook_id: crate::hooks::HookId,
        reason: crate::hooks::HookFailureReason,
    },
    Timeout {
        hook_id: crate::hooks::HookId,
        timeout_ms: u64,
    },
    ExecutionFailed {
        hook_id: crate::hooks::HookId,
        reason: String,
    },
    ConfigInvalid {
        reason: String,
    },
}

impl DeferredHookInfrastructureFailure {
    /// The hook-infrastructure classes of `error`; any other error is not a
    /// hook infrastructure failure.
    pub(crate) fn from_agent_error(error: &crate::error::AgentError) -> Option<Self> {
        use crate::error::AgentError;
        match error.primary_error() {
            AgentError::HookLaunchRefused { hook_id, reason } => Some(Self::LaunchRefused {
                hook_id: hook_id.clone(),
                reason: reason.clone(),
            }),
            AgentError::HookTimeout {
                hook_id,
                timeout_ms,
            } => Some(Self::Timeout {
                hook_id: hook_id.clone(),
                timeout_ms: *timeout_ms,
            }),
            AgentError::HookExecutionFailed { hook_id, reason } => Some(Self::ExecutionFailed {
                hook_id: hook_id.clone(),
                reason: reason.clone(),
            }),
            AgentError::HookConfigInvalid { reason } => Some(Self::ConfigInvalid {
                reason: reason.clone(),
            }),
            _ => None,
        }
    }

    /// The original typed agent error.
    pub(crate) fn to_agent_error(&self) -> crate::error::AgentError {
        use crate::error::AgentError;
        match self {
            Self::LaunchRefused { hook_id, reason } => AgentError::HookLaunchRefused {
                hook_id: hook_id.clone(),
                reason: reason.clone(),
            },
            Self::Timeout {
                hook_id,
                timeout_ms,
            } => AgentError::HookTimeout {
                hook_id: hook_id.clone(),
                timeout_ms: *timeout_ms,
            },
            Self::ExecutionFailed { hook_id, reason } => AgentError::HookExecutionFailed {
                hook_id: hook_id.clone(),
                reason: reason.clone(),
            },
            Self::ConfigInvalid { reason } => AgentError::HookConfigInvalid {
                reason: reason.clone(),
            },
        }
    }
}

/// Binds the deferred failure to the exact assistant batch that produced it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeferredToolBatchFailure {
    pub kind: DeferredToolBatchFailureKind,
    pub source_run_id: RunId,
    pub assistant_message_id: Option<crate::types::AssistantMessageId>,
    pub tool_use_order: Vec<String>,
}

impl DeferredToolBatchFailure {
    fn matches_assistant(&self, assistant: &crate::types::BlockAssistantMessage) -> bool {
        assistant.identity.run_id.as_ref() == Some(&self.source_run_id)
            && assistant.assistant_message_id == self.assistant_message_id
            && assistant
                .tool_calls()
                .map(|call| call.id)
                .eq(self.tool_use_order.iter().map(String::as_str))
    }
}

/// Process-local transfer from the existing applied callback receipt to its
/// exact pending continuation. Fresh content runs never receive this value.
pub(crate) struct DeferredCallbackContinuation {
    pub failure: DeferredToolBatchFailure,
    pub async_ops: Vec<crate::ops::AsyncOpRef>,
}

/// Durable staging record for one assistant tool-use batch that contains one
/// or more external callbacks and optional locally completed siblings.
///
/// Nothing in this record is provider-visible until the callback result is
/// admitted. The completed results and transcript-producing effects are
/// published together as one complete adjacent batch.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) struct PendingCallbackToolBatch {
    pub run_id: RunId,
    pub tool_use_order: Vec<String>,
    pub pending_tool_use_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub callback_settlement_failures:
        BTreeMap<String, Vec<crate::ops::ToolDispatchSettlementFailure>>,
    pub completed_results: Vec<ToolResult>,
    pub session_effects: Vec<crate::ops::SessionEffect>,
    pub async_ops: Vec<crate::ops::AsyncOpRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deferred_failure: Option<DeferredToolBatchFailure>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
enum CallbackToolBatchState {
    Pending {
        batch: PendingCallbackToolBatch,
    },
    Applied {
        tool_use_order: Vec<String>,
        results: Vec<ToolResult>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        callback_settlement_failures:
            BTreeMap<String, Vec<crate::ops::ToolDispatchSettlementFailure>>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        async_ops: Vec<crate::ops::AsyncOpRef>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        post_tool_messages: Vec<Message>,
        #[serde(default)]
        post_tool_messages_applied: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deferred_failure: Option<DeferredToolBatchFailure>,
    },
}

pub(crate) enum ResolvedPendingCallbackToolResults {
    NoState,
    Pending {
        batch: PendingCallbackToolBatch,
        ordered_results: Vec<ToolResult>,
    },
    AlreadyApplied {
        async_ops: Vec<crate::ops::AsyncOpRef>,
    },
}

/// Admission verdict for callback results presented at a session-service
/// boundary before they enter deferred-turn state.
#[derive(Debug, Clone, PartialEq, Eq)]
#[doc(hidden)]
pub enum CallbackResultIngress {
    /// The session has no durable callback batch; legacy callers may use their
    /// ordinary deferred-input policy.
    NoPendingBatch,
    /// The exact result set belongs to the pending batch.
    Pending { pending_tool_use_ids: Vec<String> },
    /// The identical callback payload was already committed.
    AlreadyApplied,
}

/// Typed failures at the durable callback-batch staging/apply seam.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum PendingCallbackBatchError {
    #[error("a pending callback batch is already staged")]
    AlreadyStaged,
    #[error("no pending callback batch is staged")]
    Missing,
    #[error("pending callback batch is malformed: {0}")]
    Malformed(String),
    #[error("callback results contain duplicate tool id '{0}'")]
    DuplicateResult(String),
    #[error("mob authority replacement cannot cross a durable callback staging boundary")]
    NonDurableAuthorityEffect,
    #[error("callback result ids {actual:?} do not match pending ids {expected:?}")]
    ResultSetMismatch {
        expected: BTreeSet<String>,
        actual: BTreeSet<String>,
    },
    #[error("callback result redelivery conflicts with the already applied payload")]
    ConflictingRedelivery,
}

fn unique_tool_results(
    results: Vec<ToolResult>,
) -> Result<BTreeMap<String, ToolResult>, PendingCallbackBatchError> {
    let mut by_id = BTreeMap::new();
    for result in results {
        let id = result.tool_use_id.clone();
        if by_id.insert(id.clone(), result).is_some() {
            return Err(PendingCallbackBatchError::DuplicateResult(id));
        }
    }
    Ok(by_id)
}

fn attach_callback_settlement_failures(
    mut results: Vec<ToolResult>,
    failures: &BTreeMap<String, Vec<crate::ops::ToolDispatchSettlementFailure>>,
) -> Vec<ToolResult> {
    for result in &mut results {
        if let Some(retained) = failures.get(&result.tool_use_id) {
            result.settlement_failures.extend(retained.iter().cloned());
        }
    }
    results
}

fn validate_pending_callback_batch(
    messages: &[Message],
    batch: &PendingCallbackToolBatch,
) -> Result<(), PendingCallbackBatchError> {
    let Some(assistant) = messages.last() else {
        return Err(PendingCallbackBatchError::Malformed(
            "staged callback batch has no assistant transcript tail".to_string(),
        ));
    };
    let assistant_order = assistant_tool_use_ids(assistant)
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    if assistant_order != batch.tool_use_order {
        return Err(PendingCallbackBatchError::Malformed(format!(
            "assistant tool ids {assistant_order:?} do not match staged order {:?}",
            batch.tool_use_order
        )));
    }
    if let Some(failure) = batch.deferred_failure.as_ref()
        && (failure.source_run_id != batch.run_id
            || failure.tool_use_order != batch.tool_use_order
            || !matches!(assistant, Message::BlockAssistant(message) if failure.matches_assistant(message)))
    {
        return Err(PendingCallbackBatchError::Malformed(
            "deferred failure does not belong to the staged assistant batch".to_string(),
        ));
    }
    let assistant_set = assistant_order.iter().cloned().collect::<BTreeSet<_>>();
    if assistant_set.len() != assistant_order.len() {
        return Err(PendingCallbackBatchError::Malformed(
            "assistant tool-use batch contains duplicate ids".to_string(),
        ));
    }
    let pending_set = batch
        .pending_tool_use_ids
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    if pending_set.len() != batch.pending_tool_use_ids.len() || pending_set.is_empty() {
        return Err(PendingCallbackBatchError::Malformed(
            "staged callback batch must contain at least one unique pending tool id".to_string(),
        ));
    }
    if batch
        .callback_settlement_failures
        .keys()
        .any(|id| !pending_set.contains(id))
    {
        return Err(PendingCallbackBatchError::Malformed(
            "settlement diagnostic refers to a tool outside the pending callback set".to_string(),
        ));
    }
    let completed = unique_tool_results(batch.completed_results.clone())?;
    let completed_set = completed.keys().cloned().collect::<BTreeSet<_>>();
    if !pending_set.is_disjoint(&completed_set)
        || pending_set
            .union(&completed_set)
            .cloned()
            .collect::<BTreeSet<_>>()
            != assistant_set
    {
        return Err(PendingCallbackBatchError::Malformed(format!(
            "pending ids {pending_set:?} plus completed ids {completed_set:?} do not partition assistant ids {assistant_set:?}"
        )));
    }
    if batch.session_effects.iter().any(|effect| {
        matches!(
            effect,
            crate::ops::SessionEffect::ReplaceMobToolAuthorityContext { .. }
        )
    }) {
        return Err(PendingCallbackBatchError::NonDurableAuthorityEffect);
    }
    Ok(())
}

impl PartialEq for PendingToolResultsMessage {
    fn eq(&self, other: &Self) -> bool {
        self.accepted_at == other.accepted_at
            && serde_json::to_value(&self.results).ok() == serde_json::to_value(&other.results).ok()
    }
}

/// Deferred first-turn inputs consumed at the generated start-turn authority seam.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConsumedDeferredTurnInputs {
    pub(crate) restore_first_turn_pending: bool,
    pub(crate) pending_initial_prompt: Option<PendingDeferredPrompt>,
    pub(crate) pending_tool_results: Vec<PendingToolResultsMessage>,
}

impl ConsumedDeferredTurnInputs {
    pub fn is_empty(&self) -> bool {
        !self.restore_first_turn_pending
            && self.pending_initial_prompt.is_none()
            && self.pending_tool_results.is_empty()
    }

    pub fn pending_initial_prompt(&self) -> Option<&PendingDeferredPrompt> {
        self.pending_initial_prompt.as_ref()
    }

    pub fn pending_tool_results(&self) -> &[PendingToolResultsMessage] {
        &self.pending_tool_results
    }

    /// Move the staged initial prompt out into a restore set of its own.
    ///
    /// A turn that consumed the prompt but commits no row carrying it (a
    /// pending continuation, or a run that committed nothing) restores the
    /// returned set, so the prompt stays pending for the next content turn.
    /// The first-turn phase and staged tool results stay with `self`.
    #[must_use]
    pub fn take_initial_prompt(&mut self) -> Self {
        Self {
            restore_first_turn_pending: false,
            pending_initial_prompt: self.pending_initial_prompt.take(),
            pending_tool_results: Vec::new(),
        }
    }
}

/// Per-session registry key for the first-turn region of the
/// [`session_document::SessionDocumentMachineAuthority`]. Each
/// [`SessionDeferredTurnState`] is a single session's projection, so its
/// machine instance carries exactly one registry entry under this key.
const SESSION_DOCUMENT_FIRST_TURN_KEY: &str = "first_turn";

fn usize_to_u64(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

/// Authorize a durable deferred-turn snapshot through the canonical
/// [`session_document::SessionDocumentMachineAuthority`] recovery transition.
///
/// The machine validates that the persisted first-turn phase is a legal
/// recovery target and adopts it into its per-session registry, emitting
/// `SessionFirstTurnPhaseRecovered`. The snapshot is returned unchanged on
/// success; the machine — not this shell — owns the recovery legality.
fn validate_deferred_turn_snapshot(
    state: SessionDeferredTurnState,
) -> Result<SessionDeferredTurnState, session_document::SessionDocumentError> {
    let mut authority = session_document::SessionDocumentMachineAuthority::new();
    let key = session_document::SessionDocumentKey::new(SESSION_DOCUMENT_FIRST_TURN_KEY);
    // The recovery transition fails closed for any illegal first-turn phase
    // (its guard admits only the three known phases); a rejection surfaces as
    // `Err` here. On success the machine has adopted the snapshot.
    authority.recover_session_first_turn_phase(
        key,
        state.first_turn_phase.into(),
        state.pending_initial_prompt.is_some(),
        usize_to_u64(state.pending_tool_results.len()),
    )?;
    Ok(state)
}

impl SessionDeferredTurnState {
    pub fn first_turn_phase(&self) -> DeferredFirstTurnPhase {
        self.first_turn_phase
    }

    pub fn pending_initial_prompt(&self) -> Option<&PendingDeferredPrompt> {
        self.pending_initial_prompt.as_ref()
    }

    pub fn pending_tool_results(&self) -> &[PendingToolResultsMessage] {
        &self.pending_tool_results
    }

    pub fn pending_tool_results_len(&self) -> usize {
        self.pending_tool_results.len()
    }

    pub(crate) fn pending_initial_prompt_mut_for_blob_rewrite(
        &mut self,
    ) -> Option<&mut PendingDeferredPrompt> {
        self.pending_initial_prompt.as_mut()
    }

    pub(crate) fn pending_tool_results_mut_for_blob_rewrite(
        &mut self,
    ) -> &mut [PendingToolResultsMessage] {
        &mut self.pending_tool_results
    }

    /// Build a [`session_document::SessionDocumentMachineAuthority`] seeded with this session's
    /// current durable first-turn projection.
    ///
    /// The machine owns the canonical first-turn phase + presence/count in its
    /// own per-session `Map`; the durable [`SessionDeferredTurnState`] is its
    /// projection. We recover the machine-owned registry from that projection
    /// before driving an operation so every subsequent decision reads the
    /// machine's own state — the shell never passes a phase conclusion as an
    /// operation input.
    fn document_authority(
        &self,
    ) -> (
        session_document::SessionDocumentMachineAuthority,
        session_document::SessionDocumentKey,
    ) {
        let mut authority = session_document::SessionDocumentMachineAuthority::new();
        let key = session_document::SessionDocumentKey::new(SESSION_DOCUMENT_FIRST_TURN_KEY);
        if let Err(err) = authority.recover_session_first_turn_phase(
            key.clone(),
            self.first_turn_phase.into(),
            self.pending_initial_prompt.is_some(),
            usize_to_u64(self.pending_tool_results.len()),
        ) {
            tracing::warn!(
                error = %err,
                "generated session document authority rejected first-turn recovery"
            );
        }
        (authority, key)
    }

    /// Mirror the machine-resolved first-turn phase from one effect batch onto
    /// the durable projection, returning `was_pending` when present.
    fn mirror_first_turn_phase(
        &mut self,
        effects: &[session_document::SessionDocumentEffect],
    ) -> Option<bool> {
        for effect in effects {
            if let session_document::SessionDocumentEffect::SessionFirstTurnPhaseResolved {
                phase,
                was_pending,
            } = effect
            {
                self.first_turn_phase = (*phase).into();
                return Some(*was_pending);
            }
        }
        None
    }

    /// Mark that this session has a deferred first turn waiting to start.
    pub fn mark_initial_turn_pending(&mut self) {
        let (mut authority, key) = self.document_authority();
        match authority.mark_session_initial_turn_pending(key) {
            Ok(effects) => {
                self.mirror_first_turn_phase(&effects);
            }
            Err(err) => tracing::warn!(
                error = %err,
                "generated session document authority rejected pending mark"
            ),
        }
    }

    /// Mark the deferred first turn as started.
    ///
    /// Returns true when the phase transitioned from `Pending`.
    pub fn mark_initial_turn_started(&mut self) -> bool {
        let (mut authority, key) = self.document_authority();
        match authority.start_session_initial_turn(key) {
            Ok(effects) => self.mirror_first_turn_phase(&effects).unwrap_or(false),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "generated session document authority rejected first-turn start"
                );
                false
            }
        }
    }

    /// Restore the deferred first-turn pending phase after a failed pre-run setup.
    pub fn restore_initial_turn_pending(&mut self) {
        // The restore-to-pending decision is the machine's
        // `RestoreSessionConsumedInputs` transition with phase rollback
        // requested; presence/count mirrors are left untouched here because the
        // bulky payloads are restored separately by the caller.
        let (mut authority, key) = self.document_authority();
        match authority.restore_session_consumed_inputs(
            key.clone(),
            true,
            self.pending_initial_prompt.is_some(),
            usize_to_u64(self.pending_tool_results.len()),
        ) {
            Ok(_) => {
                // Mirror the machine-owned phase the restore transition wrote
                // into its per-session registry rather than re-deriving it.
                if let Some(phase) = authority.session_first_turn_phase_for(&key) {
                    self.first_turn_phase = phase.into();
                }
            }
            Err(err) => tracing::warn!(
                error = %err,
                "generated session document authority rejected pending restore"
            ),
        }
    }

    /// Whether build-only first-turn overrides are still legal for this session.
    pub fn allows_initial_turn_overrides(&self) -> bool {
        let (mut authority, key) = self.document_authority();
        match authority.resolve_session_first_turn_overrides_allowed(key) {
            Ok(effects) => effects
                .iter()
                .find_map(|effect| {
                    match effect {
                session_document::SessionDocumentEffect::SessionFirstTurnOverridesResolved {
                    allowed,
                } => Some(*allowed),
                _ => None,
            }
                })
                .unwrap_or(false),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "generated session document authority rejected override resolution"
                );
                false
            }
        }
    }

    /// Stage the create-time prompt for a later first turn.
    pub fn stage_initial_prompt(&mut self, prompt: ContentInput, accepted_at: SystemTime) {
        let prompt_has_content = prompt.has_images() || !prompt.text_content().trim().is_empty();
        let (mut authority, key) = self.document_authority();
        match authority.stage_session_initial_prompt(key, prompt_has_content) {
            Ok(effects) => {
                let decision = effects.iter().find_map(|effect| {
                    match effect {
                    session_document::SessionDocumentEffect::SessionInitialPromptStageResolved {
                        decision,
                    } => Some(*decision),
                    _ => None,
                }
                });
                match decision {
                    Some(session_document::SessionInitialPromptStageDecision::Store) => {
                        self.pending_initial_prompt = Some(PendingDeferredPrompt {
                            prompt,
                            accepted_at,
                        });
                    }
                    Some(session_document::SessionInitialPromptStageDecision::Clear) => {
                        self.pending_initial_prompt = None;
                    }
                    None => tracing::warn!(
                        "generated session document authority returned no prompt-stage decision"
                    ),
                }
            }
            Err(err) => tracing::warn!(
                error = %err,
                "generated session document authority rejected initial prompt stage"
            ),
        }
    }

    /// Stage one callback tool-results message for the next turn.
    ///
    /// A callback's result is a tool result entering the session. One the
    /// session cannot keep (structured data or host data that uses a
    /// reserved JSON key, nests deeper than a value is kept, or cannot be
    /// written) is replaced, before anything of it is staged, by the tool
    /// error that answers its call, as in a round: the staged document
    /// never holds it.
    pub fn try_stage_tool_results(
        &mut self,
        results: Vec<ToolResult>,
        accepted_at: SystemTime,
    ) -> Result<usize, DeferredToolResultsIngressError> {
        let results: Vec<ToolResult> = results
            .into_iter()
            .map(crate::reserved_json_key::UnkeptToolResult::kept_or_tool_error)
            .collect();
        let mut incoming_by_id = BTreeMap::new();
        for result in &results {
            if incoming_by_id
                .insert(result.tool_use_id.clone(), result)
                .is_some()
            {
                return Err(DeferredToolResultsIngressError::DuplicateToolUseId(
                    result.tool_use_id.clone(),
                ));
            }
        }

        let mut staged_by_id = BTreeMap::new();
        for pending in &self.pending_tool_results {
            for result in &pending.results {
                match staged_by_id.insert(result.tool_use_id.clone(), result) {
                    Some(previous) if previous != result => {
                        return Err(DeferredToolResultsIngressError::ConflictingRedelivery(
                            result.tool_use_id.clone(),
                        ));
                    }
                    _ => {}
                }
            }
        }
        if !staged_by_id.is_empty() {
            for (id, incoming) in &incoming_by_id {
                match staged_by_id.get(id) {
                    Some(staged) if *staged == *incoming => {}
                    Some(_) => {
                        return Err(DeferredToolResultsIngressError::ConflictingRedelivery(
                            id.clone(),
                        ));
                    }
                    None => {
                        return Err(DeferredToolResultsIngressError::WrongToolUseId(id.clone()));
                    }
                }
            }
            return Ok(0);
        }

        let (mut authority, key) = self.document_authority();
        let accepted = match authority.stage_session_tool_results(key, usize_to_u64(results.len()))
        {
            Ok(effects) => effects.iter().find_map(|effect| match effect {
                session_document::SessionDocumentEffect::SessionToolResultsStageResolved {
                    accepted_count,
                } => Some(*accepted_count),
                _ => None,
            }),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "generated session document authority rejected tool-results stage"
                );
                return Ok(0);
            }
        };
        let Some(accepted) = accepted else {
            tracing::warn!(
                "generated session document authority returned no tool-results decision"
            );
            return Ok(0);
        };
        if accepted == 0 {
            return Ok(0);
        }
        let accepted = usize::try_from(accepted).unwrap_or(usize::MAX);
        self.pending_tool_results.push(PendingToolResultsMessage {
            results,
            accepted_at,
        });
        Ok(accepted)
    }

    /// Compatibility projection for callers that cannot surface a typed
    /// ingress refusal. Public session-service ingress uses
    /// [`Self::try_stage_tool_results`] and preserves the error.
    pub fn stage_tool_results(
        &mut self,
        results: Vec<ToolResult>,
        accepted_at: SystemTime,
    ) -> usize {
        match self.try_stage_tool_results(results, accepted_at) {
            Ok(accepted) => accepted,
            Err(error) => {
                tracing::warn!(%error, "deferred callback-result ingress was rejected");
                0
            }
        }
    }

    /// Whether any callback tool results are currently staged.
    pub fn has_pending_tool_results(&self) -> bool {
        !self.pending_tool_results.is_empty()
    }

    /// Start a turn and consume all inputs generated-authorized for that seam.
    pub fn consume_for_started_turn(&mut self) -> ConsumedDeferredTurnInputs {
        let (mut authority, key) = self.document_authority();
        let was_pending = match authority.consume_session_deferred_inputs(key) {
            Ok(effects) => self.mirror_first_turn_phase(&effects).unwrap_or(false),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "generated session document authority rejected started-turn consumption"
                );
                return ConsumedDeferredTurnInputs::default();
            }
        };
        ConsumedDeferredTurnInputs {
            restore_first_turn_pending: was_pending,
            pending_initial_prompt: self.pending_initial_prompt.take(),
            pending_tool_results: std::mem::take(&mut self.pending_tool_results),
        }
    }

    /// Restore inputs previously consumed by `consume_for_started_turn`.
    pub fn restore_consumed_turn_inputs(&mut self, consumed: ConsumedDeferredTurnInputs) {
        if consumed.is_empty() {
            return;
        }
        let (mut authority, key) = self.document_authority();
        let effects = match authority.restore_session_consumed_inputs(
            key,
            consumed.restore_first_turn_pending,
            consumed.pending_initial_prompt.is_some(),
            usize_to_u64(consumed.pending_tool_results.len()),
        ) {
            Ok(effects) => effects,
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "generated session document authority rejected consumed input restore"
                );
                return;
            }
        };
        let Some((restore_first_turn_pending, restore_initial_prompt, restore_tool_results)) =
            effects.iter().find_map(|effect| match effect {
                session_document::SessionDocumentEffect::SessionConsumedInputsRestoreResolved {
                    restore_first_turn_pending,
                    restore_initial_prompt,
                    restore_tool_results,
                } => Some((
                    *restore_first_turn_pending,
                    *restore_initial_prompt,
                    *restore_tool_results,
                )),
                _ => None,
            })
        else {
            tracing::warn!(
                "generated session document authority returned no consumed-input restore decision"
            );
            return;
        };
        if restore_first_turn_pending {
            self.restore_initial_turn_pending();
        }
        if restore_initial_prompt && self.pending_initial_prompt.is_none() {
            self.pending_initial_prompt = consumed.pending_initial_prompt;
        }
        if restore_tool_results {
            let mut restored = consumed.pending_tool_results;
            restored.extend(std::mem::take(&mut self.pending_tool_results));
            self.pending_tool_results = restored;
        }
    }
}

/// A session's transcript cannot be projected for a model request: one of
/// its rows does not hold the bytes its typed identity names. No model
/// request is built from the session until its transcript is repaired.
///
/// Every session in memory passed the checks this projection repeats (on
/// decode, construction and rewrite), so this names a broken invariant;
/// the projection fails closed instead of passing the bytes on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "session {session_id} cannot be projected for a model request: {reason}; \
     the transcript needs a repair"
)]
#[non_exhaustive]
pub struct ModelBoundaryProjectionError {
    /// The session whose transcript failed.
    pub session_id: SessionId,
    /// What the projection found.
    pub reason: String,
}

/// A turn refused because its transcript cannot be projected is refused
/// by its malformed instruction activation history.
impl From<ModelBoundaryProjectionError> for crate::error::AgentError {
    fn from(error: ModelBoundaryProjectionError) -> Self {
        Self::InstructionActivation(crate::InstructionActivationError::MalformedHistory(
            error.to_string(),
        ))
    }
}

/// Everything [`Session::messages_for_model_boundary`] reads of its
/// session: which rows the transcript holds, whose session it is (a row
/// reads differently to the session that wrote it and to one that copied
/// it) and the session's undelivered fork seed. The projection is a function
/// of these and nothing else, so two sessions with equal inputs project the
/// same model boundary, and whoever kept something computed from a
/// projection compares the inputs to learn whether the session still
/// projects it.
///
/// A step added to the projection that reads another fact of the session
/// adds that fact here.
///
/// Process-local, like the [`TranscriptRowsStamp`] it holds: never stored,
/// never sent.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ModelBoundaryInputs {
    rows: TranscriptRowsStamp,
    session_id: SessionId,
    fork_seed: Option<serde_json::Value>,
}

/// Failure when appending an identity-bearing System message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemMessageAppendError {
    Conflict {
        key: String,
        existing_text: String,
        existing_source: Option<String>,
    },
    /// The transcript ends in an assistant tool-use batch awaiting callback
    /// results; any message appended now would detach that batch from its
    /// results. Retry once the batch is resolved.
    CallbackBatchPending,
    /// The durable callback batch record could not be read.
    CallbackBatchUnreadable(String),
}

impl std::fmt::Display for SystemMessageAppendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict { key, .. } => {
                write!(
                    f,
                    "System-message append conflict for idempotency key `{key}`"
                )
            }
            Self::CallbackBatchPending => write!(
                f,
                "System-message append refused while a callback tool batch awaits its results"
            ),
            Self::CallbackBatchUnreadable(error) => {
                write!(f, "callback tool batch record is unreadable: {error}")
            }
        }
    }
}

impl std::error::Error for SystemMessageAppendError {}

#[track_caller]
fn assert_host_append_does_not_mint_system_semantics(message: &Message) {
    assert!(
        !matches!(
            message,
            Message::System(system) if system.prompt_version.is_some()
        ),
        "ordinary Session append cannot mint a system prompt version; use update_system_prompt",
    );
    assert!(
        !matches!(
            message,
            Message::System(system) if system.instruction_activation.is_some()
        ),
        "ordinary Session append cannot mint an instruction activation; use activate_instruction",
    );
    assert!(
        !matches!(
            message,
            Message::System(system) if system.instruction_entry.is_some()
        ),
        "ordinary Session append cannot mint an operator instruction entry; only a run start or a compaction fold mints one",
    );
}

impl Session {
    /// Validate callback-result ingress against the exact durable callback
    /// batch without mutating transcript or deferred-turn state.
    #[doc(hidden)]
    pub fn classify_callback_result_ingress(
        &self,
        incoming: &[ToolResult],
    ) -> Result<CallbackResultIngress, crate::error::AgentError> {
        match self
            .resolve_pending_callback_tool_results(incoming.to_vec())
            .map_err(|error| {
                crate::error::AgentError::ConfigError(format!(
                    "callback result ingress was rejected: {error}"
                ))
            })? {
            ResolvedPendingCallbackToolResults::NoState => {
                Ok(CallbackResultIngress::NoPendingBatch)
            }
            ResolvedPendingCallbackToolResults::AlreadyApplied { .. } => {
                Ok(CallbackResultIngress::AlreadyApplied)
            }
            ResolvedPendingCallbackToolResults::Pending { batch, .. } => {
                Ok(CallbackResultIngress::Pending {
                    pending_tool_use_ids: batch.pending_tool_use_ids,
                })
            }
        }
    }

    /// Create an empty session under a newly allocated ID.
    pub fn new() -> Self {
        let mut session = Self::with_id(SessionId::new());
        session.local_state.fresh_allocation = Some(Arc::new(FreshSessionAllocation {
            id: session.id.clone(),
            available: std::sync::atomic::AtomicBool::new(true),
        }));
        session
    }

    /// Create an empty session for a supplied ID. This is a locator, not
    /// evidence that this process allocated the ID.
    pub fn with_id(id: SessionId) -> Self {
        let now = SystemTime::now();
        Self {
            version: session_version(),
            realtime_transcript: Box::new(SessionRealtimeTranscriptProjection::empty(&id)),
            id,
            messages: TranscriptMessages::default(),
            created_at: now,
            updated_at: now,
            metadata: serde_json::Map::new(),
            local_state: Box::default(),
            transcript_history_metadata_validation: TranscriptHistoryMetadataValidation::Validated,
            usage: Usage::default(),
            model_routing_control: Box::new(
                model_routing_control::SessionModelRoutingControlHistory::new(),
            ),
        }
    }

    /// Retain the single-use allocation for actor registration without
    /// spending it. A supplied ID, fork or restored document has no receipt.
    #[doc(hidden)]
    pub fn fresh_allocation(&self) -> Option<Arc<FreshSessionAllocation>> {
        self.local_state
            .fresh_allocation
            .as_ref()
            .filter(|allocation| allocation.id == self.id)
            .cloned()
    }

    /// Get the session ID
    pub fn id(&self) -> &SessionId {
        &self.id
    }

    /// Get the session version
    pub fn version(&self) -> u32 {
        self.version
    }

    /// Whether this document carries a fact only envelope 5 can read: the
    /// recorded operator-instruction state. Every path that puts an
    /// operator-instruction entry row in a session records it (a run start's
    /// application, a compaction fold, any entry append, a fork that copies
    /// entry rows). So does a compaction that retires an instruction
    /// activation body, and a fork that copies a retired one, since releases
    /// before retirement read a retired row as a malformed envelope, and a
    /// rewrite that moves an instruction activation row to another offset,
    /// whose record releases before activation places refuse. Decode carries
    /// it with the rows, so the key alone answers, in O(1) and without
    /// reading the transcript. Entry rows leave the live transcript only
    /// through a compaction fold, which records the state in the same
    /// rewrite, so a document whose rewrite graph retains an entry row always
    /// carries it too; an activation row is never erased and a retired body
    /// never turns live again: once 5, always 5.
    pub fn carries_operator_instruction_facts(&self) -> bool {
        self.metadata.contains_key(SESSION_INSTRUCTION_STATE_KEY)
    }

    /// The envelope version this document is written with: the current
    /// version when it carries an operator-instruction fact, the baseline
    /// otherwise, so a document without one stays byte-identical to what the
    /// released binaries write and read. In memory every restored document
    /// carries [`SESSION_VERSION`] ([`Self::version`]).
    pub fn persisted_envelope_version(&self) -> u32 {
        session_persistence_version_authority::session_envelope_version_for_document(
            self.carries_operator_instruction_facts(),
        )
    }

    /// Get all messages.
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// Format-2 content digest of the live transcript.
    ///
    /// Byte-identical to `transcript_messages_digest(session.messages())` —
    /// same canonicalization, same bytes, same string — but served from the
    /// session's retained SHA-256 midstate when one covers the current buffer,
    /// so an ordinary append costs O(delta) instead of O(document). Prefer
    /// this over the free function anywhere a `Session` is in hand; the free
    /// function stays for slices that no session owns (revision bodies,
    /// candidate vectors).
    pub fn transcript_content_digest(&self) -> Result<String, serde_json::Error> {
        self.messages.digest()
    }

    /// Format-2 content digest of the first `count` live messages.
    ///
    /// Served from the boundary ring when a previous full digest was taken at
    /// exactly that count — which is the save-guard prefix question — and by
    /// full recompute otherwise.
    pub fn transcript_prefix_digest(&self, count: usize) -> Result<String, serde_json::Error> {
        if count > self.messages.len() {
            // Fail closed rather than silently digesting a shorter prefix: a
            // caller asking past the end has lost track of which row it is
            // comparing against, and answering with a different prefix's
            // digest would launder that into a continuity verdict.
            return Err(<serde_json::Error as serde::ser::Error>::custom(format!(
                "transcript prefix digest requested for {count} messages but the transcript has {}",
                self.messages.len()
            )));
        }
        if let Some(witness) = self.messages.prefix_digest_witness(count) {
            return Ok(witness);
        }
        transcript_messages_digest(&self.messages[..count])
    }

    /// Number of non-append transcript mutations this in-memory session has
    /// applied. Diagnostics and regression tests only.
    #[doc(hidden)]
    #[must_use]
    pub fn transcript_mutation_epoch(&self) -> u64 {
        self.messages.mutation_epoch()
    }

    /// Replace the message buffer for core-owned internal transcript rewrites.
    ///
    /// Intentionally `pub(crate)`: cross-crate consumers must route same-session
    /// rewrites through transcript-edit APIs so the revision graph remains the
    /// semantic owner of message history.
    #[allow(dead_code)] // Kept for core-owned optional rewrite paths and focused invariants.
    pub(crate) fn replace_messages_internal(
        &mut self,
        messages: Vec<Message>,
        reason: TranscriptRewriteReason,
    ) -> Result<Option<TranscriptRewriteCommit>, TranscriptEditError> {
        if transcript_messages_digest(self.messages()).ok()
            == transcript_messages_digest(&messages).ok()
        {
            return Ok(None);
        }
        let commit = self.commit_transcript_rewrite(
            TranscriptRewriteSelection::MessageRange {
                start: 0,
                end: self.messages.len(),
            },
            messages,
            reason,
            Some("meerkat-core".to_string()),
            None,
        )?;
        Ok(Some(commit))
    }

    /// Replace the full transcript under the opaque authority minted by the
    /// validated compaction rebuild path.
    pub(crate) fn replace_messages_for_compaction_internal(
        &mut self,
        messages: Vec<Message>,
        authority: &crate::agent::compact::ValidatedCompactionRewrite,
    ) -> Result<Option<TranscriptRewriteCommit>, TranscriptEditError> {
        let observations =
            crate::agent::compact::CompactionObservationSource::from_session(self)
                .map_err(|error| TranscriptEditError::HistoryStateMalformed(error.to_string()))?;
        if !authority.authorizes_observations(&observations) {
            return Err(TranscriptEditError::InvalidTranscriptShape(
                "validated compaction witness does not cover the current voice observations".into(),
            ));
        }
        // Authority first. The parent side binds against the session
        // accumulator (O(delta), byte-identical to
        // `transcript_messages_digest(self.messages())`); the rebuilt side
        // binds inside the commit below, where its one required digest is
        // computed and compared against the token's revision. The no-op
        // answer then falls out of the token's own two digests instead of
        // two more whole-document hashes.
        let parent_revision = self
            .transcript_content_digest()
            .map_err(|error| TranscriptEditError::HistoryStateMalformed(error.to_string()))?;
        if !authority.authorizes_parent_digest(
            &parent_revision,
            self.messages.len(),
            messages.len(),
        ) {
            return Err(TranscriptEditError::InvalidTranscriptShape(
                "validated compaction witness does not authorize this exact transcript rebuild"
                    .to_string(),
            ));
        }
        if authority.is_no_op() {
            return Ok(None);
        }
        let summary_count = messages
            .iter()
            .filter(|message| {
                matches!(message, Message::User(user) if user.transcript_role.is_compaction_summary())
            })
            .count();
        // The shrink rule counts the rows other than operator-instruction
        // entries: the fold's snapshot and the entry rows it takes out are
        // neutral, so the compactor's own rebuild must have taken rows out.
        if operator_instructions::rows_besides_operator_instruction_entries(&messages)
            >= operator_instructions::rows_besides_operator_instruction_entries(self.messages())
            || summary_count != 1
        {
            return Err(TranscriptEditError::InvalidTranscriptShape(
                "validated compaction rewrite must shrink the transcript (operator instruction entries aside) and carry exactly one CompactionSummary"
                    .to_string(),
            ));
        }
        let selection =
            TranscriptRewriteSelection::validated_compaction(0, self.messages.len(), authority);
        let commit = self.commit_transcript_rewrite_bound(
            selection,
            messages,
            TranscriptRewriteReason::new("compaction"),
            Some("meerkat-core".to_string()),
            Some(authority.parent_revision().to_string()),
            RewriteCommitGuard::Compaction {
                expected_revision: authority.revision(),
            },
        )?;
        Ok(Some(commit))
    }

    /// Construct one legitimate typed compaction and its paired projection
    /// intent for downstream persistence-contract tests.
    ///
    /// This seam deliberately remains behind `test-support`: tests may ask the
    /// core compaction owner to mint the opaque witness, but may not reproduce
    /// its selection tag or projection fingerprint outside this crate.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn stage_validated_compaction_for_test(
        &mut self,
        replacement: Vec<Message>,
        summary_tokens: u64,
    ) -> Result<
        (
            TranscriptRewriteCommit,
            crate::memory::CompactionProjectionIntent,
        ),
        String,
    > {
        let messages_before = self.messages.len();
        let authority = crate::agent::compact::ValidatedCompactionRewrite::for_test(
            self.messages(),
            &replacement,
        )
        .map_err(|error| error.to_string())?;
        let commit = self
            .replace_messages_for_compaction_internal(replacement, &authority)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "test compaction rewrite was a no-op".to_string())?;
        let projection = crate::memory::CompactionProjectionId::from_validated_transcript_rewrite(
            self.id().clone(),
            &commit,
            &authority,
        )
        .ok_or_else(|| {
            "core-owned test compaction did not mint a projection identity".to_string()
        })?;
        let intent = crate::memory::CompactionProjectionIntent {
            projection,
            summary_tokens,
            messages_before,
            messages_after: self.messages.len(),
            summary_source: None,
            estimated_history_tokens_after: None,
            instruction_snapshot: None,
        };
        self.add_compaction_projection_intent(intent.clone())
            .map_err(|error| error.to_string())?;
        Ok((commit, intent))
    }

    /// [`Self::stage_validated_compaction_for_test`] for a compaction that
    /// retires the superseded instruction activation bodies the
    /// session-document authority authorizes, as the agent loop's
    /// compaction does: each activation row of `replacement` whose source
    /// row the authority retires takes its exact retired form, and the
    /// envelope-5 marker is recorded with the rewrite.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn stage_retiring_compaction_for_test(
        &mut self,
        replacement: Vec<Message>,
        summary_tokens: u64,
    ) -> Result<
        (
            TranscriptRewriteCommit,
            crate::memory::CompactionProjectionIntent,
        ),
        String,
    > {
        let retirement = self
            .authorize_activation_body_retirement()
            .map_err(|error| error.to_string())?;
        let replacement = match retirement.as_ref() {
            None => replacement,
            Some(retirement) => {
                let retired_rows = retirement
                    .source_offsets()
                    .filter_map(|offset| {
                        Some((
                            self.messages().get(offset)?.clone(),
                            retirement.retired_row(offset)?.clone(),
                        ))
                    })
                    .collect::<Vec<_>>();
                replacement
                    .into_iter()
                    .map(|message| {
                        match retired_rows.iter().find(|(source, _)| *source == message) {
                            Some((_, retired)) => Message::System(retired.clone()),
                            None => message,
                        }
                    })
                    .collect()
            }
        };
        let staged = self.stage_validated_compaction_for_test(replacement, summary_tokens)?;
        if let Some(retirement) = retirement.as_ref() {
            self.record_activation_body_retirement(retirement)
                .map_err(|error| error.to_string())?;
        }
        Ok(staged)
    }

    /// The background jobs whose synthetic end notice sits inside this
    /// transcript's store-witnessed committed row boundary. Such a notice is
    /// durable: [`Self::replace_synthetic_notices`] retains it in place, so
    /// every later request holds it. A refresh that pushed a notice for the
    /// same job again would put that end in one request twice.
    #[must_use]
    pub(crate) fn retained_background_job_notice_ids(&self) -> std::collections::HashSet<String> {
        let committed_boundary_len = self
            .messages
            .committed_row_prefix_count()
            .map(|count| usize::try_from(count).unwrap_or(usize::MAX))
            .unwrap_or(0)
            .min(self.messages.len());
        self.messages[..committed_boundary_len]
            .iter()
            .filter_map(|message| match message {
                Message::SystemNotice(notice)
                    if notice.kind == crate::types::SystemNoticeKind::BackgroundJob
                        && notice.is_synthetic_refresh_projection() =>
                {
                    Some(notice)
                }
                _ => None,
            })
            .flat_map(|notice| notice.blocks.iter())
            .filter_map(|block| match block {
                crate::types::SystemNoticeBlock::BackgroundJob {
                    job_id,
                    persisted: false,
                    ..
                } => Some(job_id.clone()),
                _ => None,
            })
            .collect()
    }

    /// The jobs that this transcript's recovery notices name as killed by
    /// the host's process-custody recovery: a `ToolProcessInterrupted` block
    /// whose spawner is a background job or a monitor and whose cessation is
    /// `KilledByRecovery`. Such a notice tells the model that the job or the
    /// monitor was still running when the host stopped and that recovery
    /// terminated it. The id is the job's durable id, the one its record is
    /// stored under; a monitor is a job of the same store.
    #[must_use]
    pub(crate) fn recovery_killed_job_ids(&self) -> std::collections::HashSet<String> {
        self.messages()
            .iter()
            .filter_map(|message| match message {
                Message::SystemNotice(notice) => Some(notice),
                _ => None,
            })
            .flat_map(|notice| notice.blocks.iter())
            .filter_map(|block| match block {
                crate::types::SystemNoticeBlock::ToolProcessInterrupted {
                    spawner:
                        crate::tool_process::ToolProcessSpawner::BackgroundJob { job_id }
                        | crate::tool_process::ToolProcessSpawner::Monitor { job_id },
                    cessation: crate::tool_process::ToolProcessCessation::KilledByRecovery { .. },
                    ..
                } => Some(job_id.clone()),
                _ => None,
            })
            .collect()
    }

    /// Atomically refresh the synthetic runtime notices of one kind.
    ///
    /// This is the ONE transcript authority operation for synthetic-notice
    /// refresh: it strips every synthetic `SystemNotice` projection of `kind`
    /// while preserving durable notices that share the kind, then appends
    /// `replacements` (possibly empty, meaning "no current synthetic notice")
    /// as one mechanical projection update. It deliberately does not mint an
    /// audited transcript rewrite commit. On a strip fault nothing is pushed
    /// and the typed [`TranscriptEditError`] propagates — callers must not
    /// re-implement the strip-then-push pair (the swallowed-strip variant
    /// leaves a stale notice beside a fresh one: a divergence window).
    ///
    /// A synthetic notice bound into a store-witnessed exact durable-row
    /// boundary is durable: incremental HeadCanonical persistence can only
    /// append after that boundary, so stripping inside it would make the live
    /// transcript unrepresentable and wedge the next intra-turn checkpoint
    /// with a continuity error. Such notices are retained in place; the
    /// refresh strips and appends only at or beyond the boundary. Sessions
    /// without a boundary witness keep the full strip, which whole-document
    /// save guards accept through the synthetic-refresh relaxation.
    ///
    /// That same retention answers an audited transcript-history endpoint: a
    /// notice retained below the lowest changed row leaves the audited prefix
    /// byte-identical, so the live rows remain an exact append over the
    /// endpoint and compaction lineage is untouched. Only a strip that reaches
    /// inside the audited prefix is refused, atomically.
    pub fn replace_synthetic_notices(
        &mut self,
        kind: crate::types::SystemNoticeKind,
        replacements: Vec<Message>,
    ) -> Result<(), TranscriptEditError> {
        if !kind.is_synthetic_refresh_projection() {
            return Err(TranscriptEditError::InvalidTranscriptShape(format!(
                "system notice kind {kind:?} is durable transcript content, not a synthetic refresh projection"
            )));
        }
        for (index, message) in replacements.iter().enumerate() {
            let matches_kind = matches!(
                message,
                Message::SystemNotice(notice)
                    if notice.kind == kind && notice.is_synthetic_refresh_projection()
            );
            if !matches_kind {
                return Err(TranscriptEditError::InvalidTranscriptShape(format!(
                    "replacement {index} for synthetic notice kind {kind:?} is not a system notice of that kind"
                )));
            }
        }

        // No-op detection without hashing the document. The refresh removes
        // every synthetic notice of `kind` and appends `replacements` at the
        // tail, and every retained message is a clone of the live one, so
        // the refreshed vector is canonically identical to the current one
        // IFF the existing notices already sit contiguously at the tail and
        // each is canonical-equal to its replacement (canonical equality
        // erases construction bookkeeping such as `created_at`, exactly like
        // the digest comparison this replaces — which re-canonicalized and
        // re-hashed the WHOLE document once per pre-LLM boundary). A
        // non-notice message can never be canonical-equal to a notice, so
        // the positional argument is exact, not heuristic.
        let is_refresh_notice = |message: &Message| {
            matches!(
                message,
                Message::SystemNotice(notice)
                    if notice.kind == kind && notice.is_synthetic_refresh_projection()
            )
        };
        let existing_count = self
            .messages
            .iter()
            .filter(|message| is_refresh_notice(message))
            .count();
        let tail_start = self.messages.len().saturating_sub(existing_count);
        let existing_are_contiguous_tail =
            self.messages[tail_start..].iter().all(&is_refresh_notice);
        if existing_count == replacements.len()
            && existing_are_contiguous_tail
            && self.messages[tail_start..]
                .iter()
                .zip(replacements.iter())
                .all(|(existing, replacement)| {
                    canonicalize_message_for_digest(existing)
                        == canonicalize_message_for_digest(replacement)
                })
        {
            return Ok(());
        }

        // Committed-boundary durability: rows below the live store-witnessed
        // exact durable-row boundary are retained even when they are synthetic
        // refresh projections (see the method doc). Only rows at or beyond the
        // boundary participate in the strip.
        let committed_boundary_len = self
            .messages
            .committed_row_prefix_count()
            .map(|count| usize::try_from(count).unwrap_or(usize::MAX))
            .unwrap_or(0)
            .min(self.messages.len());
        let lowest_mutated_index = self.messages[committed_boundary_len..]
            .iter()
            .position(&is_refresh_notice)
            .map_or(self.messages.len(), |offset| {
                committed_boundary_len + offset
            });
        if lowest_mutated_index == self.messages.len() && replacements.is_empty() {
            // Every notice of the kind (if any) sits inside the committed
            // boundary and nothing is appended: retention is a no-op.
            return Ok(());
        }
        if lowest_mutated_index == self.messages.len() {
            // Nothing is strippable, so an append is the only candidate
            // mutation. When the most recent retained notices of the kind
            // already state exactly the replacement facts, appending
            // canonical duplicates once per refresh would grow the transcript
            // without new signal; treat that as a no-op too.
            let mut retained_matching = self
                .messages
                .iter()
                .filter(|message| is_refresh_notice(message))
                .rev()
                .take(replacements.len())
                .collect::<Vec<_>>();
            retained_matching.reverse();
            if retained_matching.len() == replacements.len()
                && retained_matching.iter().zip(replacements.iter()).all(
                    |(existing, replacement)| {
                        canonicalize_message_for_digest(existing)
                            == canonicalize_message_for_digest(replacement)
                    },
                )
            {
                return Ok(());
            }
        }
        let mut refreshed = self
            .messages
            .iter()
            .enumerate()
            .filter(|(index, message)| {
                *index < committed_boundary_len || !is_refresh_notice(message)
            })
            .map(|(_, message)| message.clone())
            .collect::<Vec<_>>();
        refreshed.extend(replacements);
        let realtime_rebase = self.prepare_realtime_transcript_rebase_after_rewrite(
            &refreshed,
            RealtimeTranscriptSnapshotReasonV1::TranscriptRewrite,
        )?;
        if let Some(history) = self.validated_transcript_history_state()? {
            let head_len = history
                .final_endpoint_witness()
                .ok_or_else(|| {
                    TranscriptEditError::HistoryStateMalformed(
                        "compact graph has no final endpoint witness".to_string(),
                    )
                })?
                .message_count();
            // This transformation strips matching notices only at or beyond
            // the committed durable-row boundary and appends every replacement
            // at the tail, so `lowest_mutated_index` IS the lowest row it
            // changes: the same value the accumulator's retention already
            // trusts below. A notice retained beneath that index leaves the
            // audited prefix byte-identical, so exactly one shape breaks the
            // audited relation: a stripped row inside the prefix. Testing the
            // prefix for ANY matching notice instead would also refuse
            // retained ones, which is the committed-boundary resume shape that
            // must stay refreshable; no whole-prefix hash or message copy is
            // needed either way.
            if self.messages.len() < head_len || lowest_mutated_index < head_len {
                return Err(TranscriptEditError::InvalidTranscriptShape(
                    "synthetic notice refresh would rewrite the audited transcript prefix; route it through a typed transcript rewrite"
                        .to_string(),
                ));
            }
        }
        let updated_at = SystemTime::now();
        if lowest_mutated_index == self.messages.len() {
            // No strippable notice existed (none at all, or only retained
            // committed-boundary ones): this is an exact append, so preserve
            // the live digest and row-lineage accumulators as an append.
            let appended = refreshed.split_off(lowest_mutated_index);
            self.messages.extend_batch(appended);
        } else {
            // SEAM 1 (known-index replacement): synthetic notices are stripped
            // from `lowest_mutated_index` onward and replacements are appended.
            // Park the accumulator so it can retain an exact durable-row anchor
            // only when the first changed row is at or beyond that anchor. A
            // refresh that reaches into committed history therefore still drops
            // the witness and must cross the typed rewrite boundary before the
            // next HeadCanonical persist.
            *self.messages.begin_in_place_scan() = refreshed;
            self.messages
                .finish_in_place_scan(Some(lowest_mutated_index));
        }
        self.mark_content_mutated(updated_at);
        self.realtime_transcript
            .apply_prepared_rebase(realtime_rebase);
        Ok(())
    }

    /// Get creation time
    pub fn created_at(&self) -> SystemTime {
        self.created_at
    }

    /// Get last update time
    pub fn updated_at(&self) -> SystemTime {
        self.updated_at
    }

    /// Add a message to the session
    ///
    /// Updates the timestamp. For adding multiple messages, prefer `push_batch`.
    ///
    /// # Panics
    ///
    /// Panics when passed a versioned System row. Prompt-version identities
    /// are minted only through [`Session::update_system_prompt`]; ordinary
    /// append APIs cannot import or manufacture them.
    pub fn push(&mut self, message: Message) {
        assert_host_append_does_not_mint_system_semantics(&message);
        // SEAM 2 (append): the accumulator folds only the appended bytes.
        // Retained rewrite history is intentionally untouched: its head is the
        // latest AUDITED endpoint, while this live append is owned by
        // `messages` plus the digest accumulator.
        self.messages.push(message);
        self.mark_content_mutated(SystemTime::now());
    }

    /// Add multiple messages in one operation (single timestamp update)
    ///
    /// More efficient than multiple `push` calls when adding many messages.
    ///
    /// # Panics
    ///
    /// Panics when any message is a versioned System row. Prompt-version
    /// identities are minted only through [`Session::update_system_prompt`].
    pub fn push_batch(&mut self, messages: Vec<Message>) {
        if messages.is_empty() {
            return;
        }
        for message in &messages {
            assert_host_append_does_not_mint_system_semantics(message);
        }
        // SEAM 3 (append): the accumulator folds only the appended batch.
        // See `push`: ordinary appends never materialize or rewrite the
        // transcript-history compatibility projection.
        self.messages.extend_batch(messages);
        self.mark_content_mutated(SystemTime::now());
    }

    /// Rewrite inline media payloads in-place as `BlobRef` pointers.
    ///
    /// Message count is invariant across this operation — `externalize`
    /// only swaps inline image/media bytes for opaque blob references.
    /// This is the cross-crate-legitimate rewrite operation that used
    /// to require public `messages_mut()`; post-C-H1 callers in
    /// `meerkat-session` go through this typed method.
    ///
    /// Does not touch `updated_at` — externalization is bookkeeping, not
    /// a semantic session mutation.
    pub async fn externalize_media(
        &mut self,
        blob_store: &dyn crate::BlobStore,
        start: usize,
    ) -> Result<(), crate::blob::BlobStoreError> {
        // SEAM 4 (in-place media scan): the scan reports the lowest mutated
        // index. `None` means the buffer is byte-identical, so the retained
        // midstate stays valid. Either way audited graph metadata is
        // independent and remains untouched.
        //
        // The scan changes no row below `start`, and says so as it begins:
        // a caller that drops this future between two rows leaves a scan
        // that never reports, and the next scan resolves it from that row
        // on, as the error return below does.
        let buffer = self.messages.begin_in_place_scan_from(start);
        let lowest_mutated = match crate::image_content::externalize_messages_from_reporting_lowest(
            blob_store, buffer, start,
        )
        .await
        {
            Ok(lowest_mutated) => lowest_mutated,
            Err(error) => {
                // The scan may have externalized part of the buffer before
                // failing; fail safe by discarding the parked midstate.
                self.messages.finish_in_place_scan(Some(start));
                return Err(error);
            }
        };
        self.messages.finish_in_place_scan(lowest_mutated);
        Ok(())
    }

    /// Preflight every image carried by a not-yet-persisted durable fork.
    ///
    /// This is a typed cross-crate mutation seam: it normalizes inline images
    /// and verifies all referenced blobs without exposing `messages_mut` to
    /// persistence shells. Callers must invoke it before committing the child
    /// session boundary.
    pub async fn preflight_durable_fork_blobs(
        &mut self,
        blob_store: &dyn crate::BlobStore,
    ) -> Result<(), crate::ImageBlobIntegrityError> {
        let buffer = self.messages.begin_in_place_scan();
        let result =
            crate::image_content::preflight_messages_for_durable_fork(blob_store, buffer).await;
        // Inline media may have been normalized before a later blob failed.
        // Discard the digest midstate on both success and failure; the child is
        // not yet durable and must recompute its exact normalized prefix.
        self.messages.finish_in_place_scan(Some(0));
        result
    }

    /// Give the store `to` every image this not-yet-persisted durable fork
    /// refers to that it does not hold, read from the store `from`.
    ///
    /// For a fork child whose session reads another blob store than its
    /// source's: call it after [`Self::preflight_durable_fork_blobs`] on the
    /// source's store and before committing the child session boundary. It
    /// rewrites no message and takes nothing out of `from`.
    pub async fn copy_durable_fork_blobs(
        &self,
        from: &dyn crate::BlobStore,
        to: &dyn crate::BlobStore,
    ) -> Result<(), crate::ImageBlobIntegrityError> {
        crate::image_content::copy_messages_blobs_for_durable_fork(from, to, self.messages()).await
    }

    /// Hydrate user-message images in-place for a realtime provider replay,
    /// under an explicit cumulative decoded-byte budget.
    ///
    /// Realtime reconnect/open is an execution seam, not a historical display
    /// read: missing or malformed blobs fail closed, repeated references count
    /// independently, and image-bearing tool/system content that the realtime
    /// history projector does not consume remains blob-backed.
    pub async fn hydrate_realtime_user_images(
        &mut self,
        blob_store: &dyn crate::BlobStore,
        max_decoded_bytes: usize,
    ) -> Result<(), crate::image_content::RealtimeUserImageHydrationError> {
        self.hydrate_realtime_user_images_with_usage(blob_store, max_decoded_bytes)
            .await
            .map(|_| ())
    }

    /// Hydrate realtime user-message images and return the full canonical
    /// decoded-byte usage for seed-independent future-image admission.
    pub async fn hydrate_realtime_user_images_with_usage(
        &mut self,
        blob_store: &dyn crate::BlobStore,
        max_decoded_bytes: usize,
    ) -> Result<usize, crate::image_content::RealtimeUserImageHydrationError> {
        // SEAM 5 (in-place media scan): same contract as `externalize_media`.
        let buffer = self.messages.begin_in_place_scan();
        let (decoded_total, lowest_mutated) =
            match crate::image_content::hydrate_user_images_for_realtime_projection_reporting_lowest(
                blob_store,
                buffer,
                max_decoded_bytes,
            )
            .await
            {
                Ok(outcome) => outcome,
                Err(error) => {
                    self.messages.finish_in_place_scan(Some(0));
                    return Err(error);
                }
            };
        self.messages.finish_in_place_scan(lowest_mutated);
        // This typed hydrator mutates User messages only. It cannot change a
        // SystemNotice semantic identity, so the terminal index remains exact.
        Ok(decoded_total)
    }

    /// Advance the durable content timestamp.
    fn mark_content_mutated(&mut self, at: SystemTime) {
        self.updated_at = at;
    }

    /// Explicitly update the timestamp
    ///
    /// Call this after bulk operations that don't update timestamps automatically.
    pub fn touch(&mut self) {
        self.mark_content_mutated(SystemTime::now());
    }

    /// Get the last N messages
    pub fn last_n(&self, n: usize) -> &[Message] {
        let start = self.messages.len().saturating_sub(n);
        &self.messages[start..]
    }

    /// Count total tokens used.
    pub fn total_tokens(&self) -> u64 {
        self.usage.total_tokens()
    }

    /// Get total usage statistics for the session.
    pub fn total_usage(&self) -> Usage {
        self.usage.clone()
    }

    /// Update cumulative usage after a provider LLM call.
    pub fn record_turn_usage(&mut self, turn_usage: &TurnUsage) {
        let mut cumulative = crate::types::CumulativeUsage::from_usage(self.usage.clone());
        cumulative.add_turn(turn_usage);
        self.usage = cumulative.into_inner();
        self.mark_content_mutated(SystemTime::now());
    }

    /// Merge usage that is already cumulative and normalized.
    ///
    /// This is reserved for durable import/rollback paths. Provider turns use
    /// [`Self::record_turn_usage`] so raw cache counters never enter policy.
    /// Like that path, it normalizes the stored total before adding, so a
    /// pre-0.8.22 total with raw summed cache counters is never mixed with
    /// normalized deltas. A session nothing is recorded on keeps its stored
    /// total byte for byte.
    pub fn record_cumulative_usage(&mut self, usage: Usage) {
        let mut total = crate::types::CumulativeUsage::from_usage(self.usage.clone()).into_inner();
        total.add(&usage);
        self.usage = total;
        self.mark_content_mutated(SystemTime::now());
    }

    /// The session total as every reporting surface shows it: normalized so
    /// cache reads and writes are disjoint subsets of `input_tokens` and
    /// reasoning a subset of `output_tokens`. The stored total is untouched,
    /// so store heads that compare it keep matching.
    pub fn reported_total_usage(&self) -> Usage {
        crate::types::CumulativeUsage::from_usage(self.usage.clone()).into_inner()
    }

    /// Read and revalidate provider-authored cache-breakpoint proofs against
    /// this session's current canonical transcript.
    ///
    /// Evidence is durable session authority, not an opaque metadata hint. A
    /// malformed row or a prefix mismatch fails closed so a later fork cannot
    /// infer cache inheritance from stale provider state.
    pub fn authored_cache_breakpoints(
        &self,
    ) -> Result<Vec<crate::AuthoredCacheBreakpoint>, crate::CacheBreakpointEvidenceError> {
        if !crate::types::superseded_system_prompt_offsets(self.messages()).is_empty() {
            // Provider requests see only the latest keyed prompt version. The
            // current evidence shape has no raw-to-projected boundary map, so
            // an authored index cannot be rebound to this durable history.
            return Ok(Vec::new());
        }
        let evidence = self.persisted_authored_cache_breakpoints()?;
        for breakpoint in &evidence {
            self.bind_authored_cache_breakpoint(breakpoint)?;
        }
        Ok(evidence)
    }

    /// Count durable proofs that still bind, without touching durable
    /// evidence.
    ///
    /// Observation only, for the one boundary that reports a discard without
    /// having authored anything: every claim this turn produced was rejected
    /// as unusable before it reached [`Session::retain_authored_cache_breakpoints`],
    /// so that seam's early return reports `0` retained by construction. A row
    /// that cannot be decoded, or a proof that no longer binds, contributes
    /// nothing here - the same reading the retention seam would take.
    pub(crate) fn bound_authored_cache_breakpoint_count(&self) -> usize {
        self.persisted_authored_cache_breakpoints()
            .map(|evidence| {
                evidence
                    .iter()
                    .filter(|breakpoint| self.bind_authored_cache_breakpoint(breakpoint).is_ok())
                    .count()
            })
            .unwrap_or(0)
    }

    /// Decode the persisted evidence row without binding it to a transcript.
    fn persisted_authored_cache_breakpoints(
        &self,
    ) -> Result<Vec<crate::AuthoredCacheBreakpoint>, crate::CacheBreakpointEvidenceError> {
        let Some(value) = self.metadata.get(SESSION_AUTHORED_CACHE_BREAKPOINTS_KEY) else {
            return Ok(Vec::new());
        };
        serde_json::from_value(value.clone()).map_err(|error| {
            crate::CacheBreakpointEvidenceError::PersistedEvidenceMalformed {
                detail: error.to_string(),
            }
        })
    }

    /// Bind one proof to this session's current canonical transcript.
    fn bind_authored_cache_breakpoint(
        &self,
        breakpoint: &crate::AuthoredCacheBreakpoint,
    ) -> Result<(), crate::CacheBreakpointEvidenceError> {
        breakpoint.validate_rendered_identity()?;
        let (digest, bytes) = crate::canonical_cache_prefix_identity(
            self.messages(),
            breakpoint.boundary().message_count(),
        )?;
        if breakpoint.canonical_prefix_sha256() != digest
            || breakpoint.canonical_prefix_bytes() != bytes
        {
            return Err(crate::CacheBreakpointEvidenceError::CanonicalPrefixMismatch);
        }
        Ok(())
    }

    /// Revalidate persisted source evidence and convert it into one-shot fork
    /// proof capabilities. Raw deserialized evidence never crosses this seam
    /// without canonical, rendered-identity, and provider/encoding checks.
    pub fn validated_source_cache_breakpoints(
        &self,
    ) -> Result<Vec<crate::ValidatedSourceCacheBreakpoint>, crate::CacheBreakpointEvidenceError>
    {
        self.authored_cache_breakpoints().map(|breakpoints| {
            breakpoints
                .into_iter()
                .map(crate::ValidatedSourceCacheBreakpoint::new)
                .collect()
        })
    }

    /// Persist provider-authored breakpoints for the request represented by
    /// this exact transcript head.
    ///
    /// Providers may report several explicit breakpoints. The session keeps a
    /// bounded latest proof per provider/model/boundary and validates every
    /// proof before changing durable state.
    pub(crate) fn record_authored_cache_breakpoints(
        &mut self,
        authored: &[crate::AuthoredCacheBreakpoint],
    ) -> Result<(), crate::CacheBreakpointEvidenceError> {
        if !crate::types::superseded_system_prompt_offsets(self.messages()).is_empty() {
            // Do not fail the completed provider turn merely because durable
            // history retains superseded prompt versions. Drop any older proof
            // and decline to persist the un-mappable projected boundary.
            self.invalidate_authored_cache_breakpoints();
            return Ok(());
        }
        if authored.is_empty() {
            return Ok(());
        }
        for breakpoint in authored {
            self.bind_authored_cache_breakpoint(breakpoint)?;
        }

        let retained = self.authored_cache_breakpoints()?;
        self.store_merged_authored_cache_breakpoints(retained, authored)?;
        Ok(())
    }

    /// Merge this turn's provider-authored proofs into durable evidence,
    /// discarding whatever no longer binds instead of refusing the turn.
    ///
    /// A cache breakpoint is an optimization artifact anchored to one exact
    /// transcript head. Ordinary transcript motion - a synthetic-notice
    /// refresh, a compaction, a re-materialized prefix - legitimately moves
    /// that anchor, and a moved anchor must cost caching, never a completed
    /// provider turn. Only a fault in the committed transcript itself (it
    /// cannot be canonically encoded) or a failure of our own durable write
    /// still surfaces as a typed error.
    ///
    /// Proofs that still bind are retained, so the normal cached path is
    /// unaffected.
    pub(crate) fn retain_authored_cache_breakpoints(
        &mut self,
        authored: &[crate::AuthoredCacheBreakpoint],
    ) -> Result<crate::AuthoredCacheBreakpointRetention, crate::CacheBreakpointEvidenceError> {
        use crate::provider_evidence::{
            CacheBreakpointDiscardOrigin, CacheBreakpointDiscardReason, DiscardedCacheBreakpoint,
            classify_cache_breakpoint_binding_failure,
        };

        let mut retention = crate::AuthoredCacheBreakpointRetention::default();
        if !crate::types::superseded_system_prompt_offsets(self.messages()).is_empty() {
            if self
                .metadata
                .contains_key(SESSION_AUTHORED_CACHE_BREAKPOINTS_KEY)
            {
                retention.push_discard(DiscardedCacheBreakpoint::persisted_row(
                    CacheBreakpointDiscardReason::ProjectedBoundaryUnmappable,
                ));
            }
            for breakpoint in authored {
                retention.push_discard(DiscardedCacheBreakpoint::proof(
                    CacheBreakpointDiscardOrigin::AuthoredThisTurn,
                    breakpoint,
                    CacheBreakpointDiscardReason::ProjectedBoundaryUnmappable,
                ));
            }
            self.invalidate_authored_cache_breakpoints();
            return Ok(retention);
        }
        if authored.is_empty() {
            // Deliberate: a turn that authored nothing does not touch durable
            // evidence at all. Do NOT "fix" this into an unconditional prune.
            //
            // Pruning here would re-hash canonical prefixes on every turn of
            // every session that ever cached, including turns with caching
            // switched off - the exact O(prefix)-per-turn cost this seam was
            // built to avoid. It buys nothing for the failure this guards:
            // stale evidence can no longer fail a turn from here, and the next
            // turn that authors anything re-checks the persisted set and drops
            // whatever stopped binding.
            //
            // Known consequence, accepted: `authored_cache_breakpoints` stays
            // strict, so a fork attempted while a stale row is still parked in
            // metadata cannot inherit until that next authoring turn. The
            // strictness is a refusal to inherit, not a refusal to fork: the
            // production caller maps the error to
            // `ForkCacheInheritance::Unavailable { AuthoredEvidenceInvalid }`
            // (crates/meerkat-session/src/persistent.rs), so the fork proceeds with
            // no inherited cache rather than failing. A turn is never affected
            // either way.
            return Ok(retention);
        }

        // Persisted proofs are re-checked FIRST and independently. A proof
        // anchored to an earlier head must never be able to refuse this
        // turn's own authoring.
        let mut retained = match self.persisted_authored_cache_breakpoints() {
            Ok(evidence) => {
                let mut bound = Vec::with_capacity(evidence.len());
                for breakpoint in evidence {
                    match self.bind_authored_cache_breakpoint(&breakpoint) {
                        Ok(()) => bound.push(breakpoint),
                        Err(error) => {
                            let reason = classify_cache_breakpoint_binding_failure(error)?;
                            retention.push_discard(DiscardedCacheBreakpoint::proof(
                                CacheBreakpointDiscardOrigin::PersistedEvidence,
                                &breakpoint,
                                reason,
                            ));
                        }
                    }
                }
                bound
            }
            Err(error) => {
                // An undecodable row is a corrupt artifact, not a corrupt
                // transcript: drop the whole row rather than the turn.
                retention.push_discard(DiscardedCacheBreakpoint::persisted_row(
                    CacheBreakpointDiscardReason::EvidenceUnusable {
                        detail: error.to_string(),
                    },
                ));
                Vec::new()
            }
        };

        let mut accepted = Vec::with_capacity(authored.len());
        for breakpoint in authored {
            match self.bind_authored_cache_breakpoint(breakpoint) {
                Ok(()) => accepted.push(breakpoint.clone()),
                Err(error) => {
                    let reason = classify_cache_breakpoint_binding_failure(error)?;
                    retention.push_discard(DiscardedCacheBreakpoint::proof(
                        CacheBreakpointDiscardOrigin::AuthoredThisTurn,
                        breakpoint,
                        reason,
                    ));
                }
            }
        }

        // No `accepted.is_empty() && !retention.is_degraded()` arm: past the
        // early return `authored` is non-empty, and every element either lands
        // in `accepted` or pushes a discard, so an empty `accepted` always
        // implies a degraded retention. Such an arm would read as policy while
        // being unreachable.
        if accepted.is_empty() && retained.is_empty() {
            self.invalidate_authored_cache_breakpoints();
            return Ok(retention);
        }

        retained = self.store_merged_authored_cache_breakpoints(retained, &accepted)?;
        retention.set_retained(retained.len());
        Ok(retention)
    }

    /// Replace same-identity proofs, cap the durable set, and persist it.
    fn store_merged_authored_cache_breakpoints(
        &mut self,
        mut retained: Vec<crate::AuthoredCacheBreakpoint>,
        authored: &[crate::AuthoredCacheBreakpoint],
    ) -> Result<Vec<crate::AuthoredCacheBreakpoint>, crate::CacheBreakpointEvidenceError> {
        for replacement in authored {
            retained.retain(|existing| {
                existing.provider() != replacement.provider()
                    || existing.model() != replacement.model()
                    || existing.boundary() != replacement.boundary()
            });
            retained.push(replacement.clone());
        }
        const MAX_DURABLE_CACHE_BREAKPOINTS: usize = 64;
        if retained.len() > MAX_DURABLE_CACHE_BREAKPOINTS {
            let remove = retained.len() - MAX_DURABLE_CACHE_BREAKPOINTS;
            retained.drain(..remove);
        }
        let value = serde_json::to_value(&retained).map_err(|error| {
            crate::CacheBreakpointEvidenceError::PersistedEvidenceMalformed {
                detail: error.to_string(),
            }
        })?;
        self.set_metadata_unchecked(SESSION_AUTHORED_CACHE_BREAKPOINTS_KEY, value);
        Ok(retained)
    }

    /// Consume verifier-issued authority to install cache evidence on a fork
    /// child and return the observational fork-point receipt.
    ///
    /// Generic fork metadata projection excludes the reserved key. The
    /// one-shot capability can only be minted by `ForkPoint::prove` after a
    /// fresh target adapter lowering matches the persisted source evidence.
    pub fn install_verified_fork_cache_inheritance(
        &mut self,
        install: crate::ForkCacheInheritanceInstall,
    ) -> Result<crate::ForkPoint, crate::CacheBreakpointEvidenceError> {
        let fork_point = install.into_fork_point();
        self.record_authored_cache_breakpoints(std::slice::from_ref(
            fork_point.authored_cache_breakpoint(),
        ))?;
        Ok(fork_point)
    }

    /// Invalidate provider-authored cache proof after a change to model-visible
    /// prompt material or its durable-to-projected boundary mapping.
    pub(crate) fn invalidate_authored_cache_breakpoints(&mut self) {
        self.remove_metadata_unchecked(SESSION_AUTHORED_CACHE_BREAKPOINTS_KEY);
    }

    /// Append externally-produced user content to the canonical transcript.
    pub fn append_external_user_content(&mut self, content: ContentInput) {
        self.push(Message::User(UserMessage::with_blocks(
            content.into_blocks(),
        )));
    }

    /// Append externally-produced assistant output to the canonical transcript.
    ///
    /// A non-empty `blocks` commits one assistant row with a fresh
    /// `assistant_message_id` minted here, and the id is returned so the
    /// caller stamps the live events it publishes for this commit
    /// (`text_complete`, `turn_completed`) with the same value. Empty `blocks`
    /// commit no row, so there is no id; usage is recorded either way.
    pub fn append_external_assistant_blocks(
        &mut self,
        blocks: Vec<AssistantBlock>,
        stop_reason: StopReason,
        usage: TurnUsage,
    ) -> Option<crate::types::AssistantMessageId> {
        let committed = (!blocks.is_empty()).then(|| {
            let assistant_message_id = crate::types::AssistantMessageId::mint();
            let mut message = BlockAssistantMessage::new(blocks, stop_reason);
            message.assistant_message_id = Some(assistant_message_id);
            self.push(Message::BlockAssistant(message));
            assistant_message_id
        });
        self.record_turn_usage(&usage);
        committed
    }

    /// Append a previously validated event. For live provider input, use
    /// [`Self::try_append_realtime_transcript_event`] to handle rejection.
    pub fn append_realtime_transcript_event(
        &mut self,
        event: RealtimeTranscriptEvent,
    ) -> RealtimeTranscriptApplyOutcome {
        self.append_realtime_transcript_event_with_origin(event, None)
    }

    /// Append a previously validated event from a channel. Live callers
    /// use [`Self::try_append_realtime_transcript_event_for_channel`].
    pub fn append_realtime_transcript_event_for_channel(
        &mut self,
        event: RealtimeTranscriptEvent,
        channel_id: crate::LiveChannelId,
    ) -> RealtimeTranscriptApplyOutcome {
        self.append_realtime_transcript_event_with_origin(event, Some(channel_id))
    }

    fn append_realtime_transcript_event_with_origin(
        &mut self,
        event: RealtimeTranscriptEvent,
        channel_id: Option<crate::LiveChannelId>,
    ) -> RealtimeTranscriptApplyOutcome {
        self.try_append_realtime_transcript_event_with_origin(event, channel_id)
            .unwrap_or_else(|err| {
                fail_closed_generated_restore(
                    "realtime-transcript",
                    <serde_json::Error as serde::de::Error>::custom(err),
                )
            })
    }

    /// Apply an identity-bearing live event through the canonical reducer.
    /// A refusal is recoverable. The sidecar, rows and usage advance only
    /// after the reducer accepts the event. HeadCanonical retains the exact
    /// typed event in its authenticated sidecar. WholeBlob serialization
    /// materializes the accumulated projection.
    pub fn try_append_realtime_transcript_event(
        &mut self,
        event: RealtimeTranscriptEvent,
    ) -> Result<RealtimeTranscriptApplyOutcome, crate::error::AgentError> {
        self.try_append_realtime_transcript_event_with_origin(event, None)
    }

    /// Apply a live event with its originating channel under the same
    /// authority as [`Self::try_append_realtime_transcript_event`].
    pub fn try_append_realtime_transcript_event_for_channel(
        &mut self,
        event: RealtimeTranscriptEvent,
        channel_id: crate::LiveChannelId,
    ) -> Result<RealtimeTranscriptApplyOutcome, crate::error::AgentError> {
        self.try_append_realtime_transcript_event_with_origin(event, Some(channel_id))
    }

    fn try_append_realtime_transcript_event_with_origin(
        &mut self,
        event: RealtimeTranscriptEvent,
        channel_id: Option<crate::LiveChannelId>,
    ) -> Result<RealtimeTranscriptApplyOutcome, crate::error::AgentError> {
        let applied = match channel_id {
            Some(channel) => self
                .realtime_transcript
                .apply_event_from_channel(event, Some(channel)),
            None => self.realtime_transcript.apply_event(event),
        };
        let (commit, recorded) = applied.map_err(|err| match err {
            RealtimeTranscriptSidecarError::Reducer(rejection) => {
                crate::error::AgentError::ConfigError(rejection.to_string())
            }
            other => crate::error::AgentError::InternalError(other.to_string()),
        })?;
        let start = self.messages.len() as u64;
        let messages = commit
            .messages
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                let mut message = row.message;
                if let Some(channel_id) = row.source_channel {
                    let mut origin = crate::types::RealtimeMessageOrigin::new(
                        self.id.clone(),
                        channel_id,
                        start + index as u64 + 1,
                    );
                    if let Some(observation_id) = row.context_observation_id {
                        origin = origin.with_context_observation(observation_id);
                    }
                    if !row.provider_item_ids.is_empty() {
                        origin = origin.with_provider_item_ids(row.provider_item_ids);
                    }
                    match &mut message {
                        Message::User(user) => user.identity.realtime_origin = Some(origin),
                        Message::BlockAssistant(assistant) => {
                            assistant.identity.realtime_origin = Some(origin);
                        }
                        _ => {}
                    }
                }
                message
            })
            .collect();
        if recorded {
            self.mark_content_mutated(SystemTime::now());
        }
        self.push_batch(messages);
        if commit.usage != Usage::default() {
            self.record_cumulative_usage(commit.usage);
        }
        Ok(commit.outcome)
    }

    /// Preview replay/rejection for non-text realtime user content without
    /// mutating session state. Used by persistence before blob writes.
    #[must_use]
    pub fn preflight_realtime_user_content_event(
        &self,
        event: &RealtimeTranscriptEvent,
    ) -> Option<crate::RealtimeUserContentApplyOutcome> {
        realtime_transcript_revision::preflight_realtime_user_content_event(
            self.realtime_transcript.state(),
            event,
        )
        .unwrap_or_else(|err| {
            fail_closed_generated_restore(
                "realtime-user-content-preflight",
                <serde_json::Error as serde::de::Error>::custom(err),
            )
        })
    }

    /// Return every distinct provider `response_id` currently staged in the
    /// realtime-transcript metadata that has at least one **unmaterialized**
    /// assistant item and is **not already discarded**.
    ///
    /// CC4 (Round-4 architectural reconciliation): when the live boundary
    /// signals a barge-in (`TurnInterrupted`), the projection sink does not
    /// know which provider response_ids have streaming deltas staged in
    /// session metadata. This accessor lets the sink fan
    /// [`RealtimeTranscriptEvent::AssistantTurnInterrupted`] events out to
    /// each in-flight response so staged-but-not-yet-materialized transcript
    /// fragments are discarded — preventing them from silently committing
    /// when the *next* turn's `AssistantTurnCompleted` (synthesized by the
    /// CC2 fix in `signal_turn_completed`) sweeps the materializer.
    ///
    /// Order is the `SessionRealtimeTranscriptState::first_seen_order`
    /// projection so callers see deterministic iteration. Items already
    /// materialized or skipped are excluded — only response_ids with at
    /// least one live unmaterialized assistant item are returned.
    #[must_use]
    pub fn in_flight_realtime_assistant_response_ids(&self) -> Vec<String> {
        realtime_transcript_revision::in_flight_realtime_assistant_response_ids(
            self.realtime_transcript.state(),
        )
    }

    /// Observe one exact staged spoken segment for generated playback-prefix
    /// authorization. The returned text is not canonical transcript and must
    /// not be surfaced as such.
    #[must_use]
    pub fn staged_realtime_assistant_segment_text(
        &self,
        response_id: &str,
        item_id: &str,
        content_index: u32,
    ) -> Option<String> {
        realtime_transcript_revision::realtime_assistant_segment_text(
            self.realtime_transcript.state(),
            response_id,
            item_id,
            content_index,
        )
    }

    #[must_use]
    pub fn staged_realtime_assistant_segment_is_final(
        &self,
        response_id: &str,
        item_id: &str,
        content_index: u32,
    ) -> bool {
        realtime_transcript_revision::realtime_assistant_segment_is_final(
            self.realtime_transcript.state(),
            response_id,
            item_id,
            content_index,
        )
    }

    /// Admit or replay the exact foreground assistant playback target. The
    /// interaction must already have been sealed by foreground turn
    /// causality; neither this session nor terminal callers mint one.
    pub fn admit_live_assistant_playback_target(
        &mut self,
        channel_id: &crate::LiveChannelId,
        interaction_id: crate::InteractionId,
        response_id: &str,
        item_id: &str,
        content_index: u32,
    ) -> Result<crate::LiveAssistantPlaybackTarget, crate::error::AgentError> {
        self.admit_live_assistant_playback_target_with_context_observation(
            channel_id,
            interaction_id,
            response_id,
            item_id,
            content_index,
            None,
        )
    }

    pub fn admit_live_assistant_playback_target_with_context_observation(
        &mut self,
        channel_id: &crate::LiveChannelId,
        interaction_id: crate::InteractionId,
        response_id: &str,
        item_id: &str,
        content_index: u32,
        observation_id: Option<crate::LiveContextObservationId>,
    ) -> Result<crate::LiveAssistantPlaybackTarget, crate::error::AgentError> {
        if observation_id
            .as_ref()
            .is_some_and(|id| id.channel_id() != channel_id)
        {
            return Err(crate::error::AgentError::ConfigError(
                "live assistant playback observation channel mismatch".into(),
            ));
        }
        let state = self.realtime_transcript.state();
        // The receipt registry has one entry per provider item. Returning a
        // target here would let callers bind a fresh output handle to a
        // terminal item, even if the replay did not mutate the transcript.
        if state.has_playback_settlement(item_id) {
            return Err(crate::error::AgentError::ConfigError(
                "live assistant playback target already settled".into(),
            ));
        }
        if let Some(existing) = realtime_transcript_revision::live_assistant_playback_target(
            state,
            channel_id.as_str(),
            item_id,
            content_index,
        ) {
            if existing.response_id() == response_id && existing.interaction_id() == interaction_id
            {
                if observation_id
                    .as_ref()
                    .is_some_and(|id| existing.context_observation_id() != Some(id))
                {
                    return Err(crate::error::AgentError::ConfigError(
                        "live assistant playback source observation conflicts with admitted target"
                            .into(),
                    ));
                }
                return Ok(existing);
            }

            return Err(crate::error::AgentError::ConfigError(
                "live assistant playback target admission mismatch".to_string(),
            ));
        }
        self.try_append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantPlaybackTargetAdmitted {
                channel_id: channel_id.to_string(),
                interaction_id,
                response_id: response_id.to_string(),
                item_id: item_id.to_string(),
                content_index,
            }
            .with_context_observation(observation_id),
        )?;
        realtime_transcript_revision::live_assistant_playback_target(
            self.realtime_transcript.state(),
            channel_id.as_str(),
            item_id,
            content_index,
        )
        .ok_or_else(|| {
            crate::error::AgentError::InternalError(
                "live assistant playback target admission did not persist exact identity"
                    .to_string(),
            )
        })
    }

    /// A provider item with a terminal receipt cannot start new playback,
    /// even under a different interaction or segment identity.
    pub fn has_live_assistant_playback_settlement(&self, item_id: &str) -> bool {
        self.realtime_transcript
            .state()
            .has_playback_settlement(item_id)
    }

    pub fn live_assistant_playback_settlement(
        &self,
        channel_id: &crate::LiveChannelId,
        interaction_id: crate::InteractionId,
        response_id: &str,
        item_id: &str,
        content_index: u32,
    ) -> Option<crate::LiveAssistantPlaybackSettlement> {
        realtime_transcript_revision::playback_settlement(
            self.realtime_transcript.state(),
            channel_id.as_str(),
            interaction_id,
            response_id,
            item_id,
            content_index,
        )
    }

    /// Consume the exact one-use assistant playback target after generated
    /// SessionDocument terminal authority has resolved it.
    pub fn resolve_live_assistant_playback_target(
        &mut self,
        channel_id: &crate::LiveChannelId,
        interaction_id: crate::InteractionId,
        response_id: &str,
        item_id: &str,
        content_index: u32,
    ) -> Result<(), crate::error::AgentError> {
        self.try_append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantPlaybackTargetResolved {
                channel_id: channel_id.to_string(),
                interaction_id,
                response_id: response_id.to_string(),
                item_id: item_id.to_string(),
                content_index,
            },
        )?;
        Ok(())
    }

    /// Persist one generated-authorized playback terminal fact while the
    /// independent provider final is still pending.
    #[allow(clippy::too_many_arguments)]
    pub fn observe_live_assistant_playback_terminal(
        &mut self,
        channel_id: &crate::LiveChannelId,
        interaction_id: crate::InteractionId,
        response_id: &str,
        item_id: &str,
        content_index: u32,
        evidence: crate::LiveAssistantPlaybackEvidence,
        stop_reason: crate::StopReason,
        usage: crate::TurnUsage,
    ) -> Result<(), crate::error::AgentError> {
        self.try_append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantPlaybackTerminalObserved {
                channel_id: channel_id.to_string(),
                interaction_id,
                response_id: response_id.to_string(),
                item_id: item_id.to_string(),
                content_index,
                evidence,
                stop_reason,
                usage,
            },
        )?;
        Ok(())
    }

    /// Resolve the exact durable assistant playback target for a surface
    /// terminal report. No identity is minted by this read.
    #[must_use]
    pub fn live_assistant_playback_target(
        &self,
        channel_id: &crate::LiveChannelId,
        item_id: &str,
        content_index: u32,
    ) -> Option<crate::LiveAssistantPlaybackTarget> {
        realtime_transcript_revision::live_assistant_playback_target(
            self.realtime_transcript.state(),
            channel_id.as_str(),
            item_id,
            content_index,
        )
    }

    /// The session has one active playback slot across all channels.
    /// Callers must still match its exact identity before resolving it.
    #[must_use]
    pub fn active_live_assistant_playback_target(
        &self,
    ) -> Option<crate::LiveAssistantPlaybackTarget> {
        self.realtime_transcript
            .state()
            .active_live_assistant_playback_target()
    }

    /// Return the one active assistant playback target for an exact channel.
    #[must_use]
    pub fn live_assistant_playback_target_for_channel(
        &self,
        channel_id: &crate::LiveChannelId,
    ) -> Option<crate::LiveAssistantPlaybackTarget> {
        realtime_transcript_revision::live_assistant_playback_target_for_channel(
            self.realtime_transcript.state(),
            channel_id.as_str(),
        )
    }

    /// Durable session-scoped bindings used to make live non-text input retry
    /// safe across provider reconnects and lost public receipts.
    #[must_use]
    pub fn realtime_user_content_identities(&self) -> Vec<RealtimeUserContentIdentity> {
        realtime_transcript_revision::realtime_user_content_identities(
            self.realtime_transcript.state(),
        )
    }

    /// Return the bounded metadata-only image-blob recovery anchor, if one is
    /// durably staged ahead of reducer finalization.
    #[must_use]
    pub fn pending_realtime_user_content_blob(
        &self,
    ) -> Option<crate::PendingRealtimeUserContentBlob> {
        realtime_transcript_revision::pending_realtime_user_content_blob(
            self.realtime_transcript.state(),
        )
    }

    /// Stage or exactly reuse the one-slot durable image-blob recovery anchor
    /// through generated SessionDocument authority.
    pub fn stage_pending_realtime_user_content_blob(
        &mut self,
        pending: crate::PendingRealtimeUserContentBlob,
    ) -> Result<
        crate::generated::session_document::RealtimeUserContentBlobStageDisposition,
        realtime_transcript_revision::RealtimeTranscriptShellError,
    > {
        match self
            .realtime_transcript
            .stage_pending_user_content_blob(pending)
        {
            Ok(disposition) => {
                if disposition
                    == crate::generated::session_document::RealtimeUserContentBlobStageDisposition::StageNew
                {
                    self.mark_content_mutated(SystemTime::now());
                }
                Ok(disposition)
            }
            Err(RealtimeTranscriptSidecarError::Reducer(error)) => Err(error),
            Err(error) => fail_closed_generated_restore(
                "realtime-user-content-stage",
                <serde_json::Error as serde::de::Error>::custom(error),
            ),
        }
    }

    pub fn resolve_pending_realtime_user_content_blob_recovery(
        &self,
        request: Option<&crate::PendingRealtimeUserContentBlob>,
        pending_blob_valid: bool,
    ) -> Result<
        crate::generated::session_document::RealtimeUserContentBlobRecoveryDisposition,
        realtime_transcript_revision::RealtimeTranscriptShellError,
    > {
        realtime_transcript_revision::resolve_pending_realtime_user_content_blob_recovery(
            self.realtime_transcript.state(),
            request,
            pending_blob_valid,
        )
    }

    /// Clear a missing/corrupt occupied anchor only after generated recovery
    /// authority classifies a different request as `ClearInvalidBeforeCurrent`.
    pub fn clear_invalid_pending_realtime_user_content_blob(
        &mut self,
        request: Option<&crate::PendingRealtimeUserContentBlob>,
    ) -> Result<(), realtime_transcript_revision::RealtimeTranscriptShellError> {
        match self
            .realtime_transcript
            .clear_invalid_pending_user_content_blob(request)
        {
            Ok(()) => {
                self.mark_content_mutated(SystemTime::now());
                Ok(())
            }
            Err(RealtimeTranscriptSidecarError::Reducer(error)) => Err(error),
            Err(error) => fail_closed_generated_restore(
                "realtime-user-content-clear",
                <serde_json::Error as serde::de::Error>::custom(error),
            ),
        }
    }

    /// Durable caller keys whose canonical realtime image was removed by a
    /// same-session transcript rewrite. Provider adapters consume these as a
    /// pre-send conflict registry on open and refresh.
    #[must_use]
    pub fn realtime_user_content_tombstones(
        &self,
    ) -> Vec<crate::realtime_transcript::RealtimeUserContentTombstone> {
        realtime_transcript_revision::realtime_user_content_tombstones(
            self.realtime_transcript.state(),
        )
    }

    fn prepare_realtime_transcript_rebase_after_rewrite(
        &self,
        messages: &[Message],
        reason: RealtimeTranscriptSnapshotReasonV1,
    ) -> Result<PreparedRealtimeTranscriptRebase, TranscriptEditError> {
        let state =
            realtime_transcript_revision::reconcile_realtime_transcript_state_after_rewrite(
                self.realtime_transcript.state().clone(),
                messages,
            )
            .map_err(|err| TranscriptEditError::HistoryStateMalformed(err.to_string()))?;
        self.realtime_transcript
            .prepare_rebase_snapshot(state, reason)
            .map_err(|err| TranscriptEditError::HistoryStateMalformed(err.to_string()))
    }

    /// Append an ordinary System message at the current transcript boundary.
    pub fn append_system_message(&mut self, content: impl Into<String>) {
        use crate::types::SystemMessage;

        self.push(Message::System(SystemMessage::new(content)));
    }

    /// Whether the newest System row the model reads as a prompt holds
    /// exactly `prompt`: a System row without an append identity, an
    /// instruction activation or an operator-instruction entry, that is not
    /// a superseded prompt version. A build that resumes this session with
    /// an explicit `prompt` appends it only when this is false; a host that
    /// materializes a resumed session itself applies the same rule.
    #[must_use]
    pub fn newest_prompt_row_is(&self, prompt: &str) -> bool {
        crate::types::newest_prompt_row_is(self.messages(), prompt)
    }

    /// Append an ordinary System message with optional control-ingress
    /// identity.
    ///
    /// The ordered transcript is the singular durable owner. Idempotency is
    /// checked only for this explicit control operation; ordinary turn and
    /// resume paths never scan the transcript.
    /// [`Self::append_system_message_idempotent`] for an external control
    /// append (a host or a delivery owner, not the running turn): refused with
    /// [`SystemMessageAppendError::CallbackBatchPending`] while a callback tool
    /// batch awaits its results, because the append would detach the batch
    /// from the assistant tool-use tail it resolves.
    pub fn append_system_message_control_idempotent(
        &mut self,
        content: impl Into<String>,
        source: Option<String>,
        idempotency_key: Option<String>,
        created_at: crate::types::MessageTimestamp,
    ) -> Result<crate::service::AppendSystemContextStatus, SystemMessageAppendError> {
        match self.callback_tool_batch_state() {
            Ok(Some(CallbackToolBatchState::Pending { .. })) => {
                return Err(SystemMessageAppendError::CallbackBatchPending);
            }
            Ok(Some(CallbackToolBatchState::Applied { .. }) | None) => {}
            Err(error) => {
                return Err(SystemMessageAppendError::CallbackBatchUnreadable(
                    error.to_string(),
                ));
            }
        }
        self.append_system_message_idempotent(content, source, idempotency_key, created_at)
    }

    pub fn append_system_message_idempotent(
        &mut self,
        content: impl Into<String>,
        source: Option<String>,
        idempotency_key: Option<String>,
        created_at: crate::types::MessageTimestamp,
    ) -> Result<crate::service::AppendSystemContextStatus, SystemMessageAppendError> {
        use crate::types::{SystemMessage, SystemMessageIdentity};

        let content = content.into();
        if let Some(key) = idempotency_key.as_deref() {
            for message in self.messages() {
                let Message::System(existing) = message else {
                    continue;
                };
                let Some(identity) = existing.identity.as_ref() else {
                    continue;
                };
                if identity.idempotency_key.as_deref() != Some(key) {
                    continue;
                }
                if existing.content == content && identity.source == source {
                    return Ok(crate::service::AppendSystemContextStatus::Duplicate);
                }
                return Err(SystemMessageAppendError::Conflict {
                    key: key.to_string(),
                    existing_text: existing.content.clone(),
                    existing_source: identity.source.clone(),
                });
            }
        }

        let identity =
            (source.is_some() || idempotency_key.is_some()).then_some(SystemMessageIdentity {
                source,
                idempotency_key,
            });
        self.push(Message::System(SystemMessage {
            content,
            created_at,
            identity,
            prompt_version: None,
            instruction_activation: None,
            instruction_entry: None,
            retired_instruction_body: None,
        }));
        Ok(crate::service::AppendSystemContextStatus::Applied)
    }

    /// Append a typed system notice once, preceded by the user requests it
    /// accounts for.
    ///
    /// A notice whose kind and typed blocks equal a notice already in the
    /// transcript is a duplicate (the blocks carry the notice's typed
    /// identity): nothing is appended, requests included, so retried delivery
    /// converges. No turn is started.
    ///
    /// An interrupted-call block of a run that had already completed, whose
    /// foreground shell call the transcript answers, owes the model nothing:
    /// the call's own result told it (a resumed run's round answers such a
    /// call as interrupted, with an outcome-uncertain result). The block is
    /// left out, and a notice left with no block appends nothing and reads
    /// as a duplicate, so its delivery converges the same way.
    pub fn append_system_notice_once(
        &mut self,
        record: crate::types::SystemNoticeRecord,
    ) -> crate::service::AppendSystemContextStatus {
        let crate::types::SystemNoticeRecord {
            requests,
            mut notice,
        } = record;
        let owed_blocks = notice.blocks.len();
        notice
            .blocks
            .retain(|block| !self.answers_interrupted_shell_call(block));
        if owed_blocks > 0 && notice.blocks.is_empty() {
            return crate::service::AppendSystemContextStatus::Duplicate;
        }
        let duplicate = self.messages().iter().any(|message| {
            matches!(
                message,
                Message::SystemNotice(existing)
                    if existing.kind == notice.kind && existing.blocks == notice.blocks
            )
        });
        if duplicate {
            return crate::service::AppendSystemContextStatus::Duplicate;
        }
        for request in requests {
            self.push(Message::User(request));
        }
        self.push(Message::SystemNotice(notice));
        crate::service::AppendSystemContextStatus::Applied
    }

    /// Whether `block` reports an interrupted foreground shell call of a run
    /// that had already completed, and the transcript answers that call: an
    /// assistant message of the block's run asked for the call, and the tool
    /// results that follow that message hold the call's result. Tool call ids
    /// can repeat across runs, so the call is matched within its run. A
    /// background job, a monitor or a command hook outlives the call that
    /// started it (that call's result says nothing about how its process
    /// ended), and a block that settled its run's inputs restores the run's
    /// user requests with its notice, so neither is answered here.
    fn answers_interrupted_shell_call(&self, block: &crate::types::SystemNoticeBlock) -> bool {
        let crate::types::SystemNoticeBlock::ToolProcessInterrupted {
            run_id,
            tool_call_id: Some(tool_call_id),
            spawner: crate::tool_process::ToolProcessSpawner::ShellCall,
            disposition: crate::tool_process::InterruptedToolRunDisposition::RunCompleted,
            ..
        } = block
        else {
            return false;
        };
        let mut asked = false;
        for message in self.messages() {
            match message {
                Message::BlockAssistant(answer) => {
                    asked = answer.identity.run_id.as_ref() == Some(run_id)
                        && answer
                            .tool_calls()
                            .any(|call| call.id == tool_call_id.as_str());
                }
                Message::ToolResults { results, .. }
                    if asked
                        && results
                            .iter()
                            .any(|result| result.tool_use_id == *tool_call_id) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    /// Clone the active ordered transcript for a model request.
    ///
    /// Ordinary System messages remain ordered durable rows. For an explicitly
    /// versioned prompt key, historical rows remain in transcript history but
    /// only the latest version is selected. No request-local System message is
    /// synthesized or repositioned at this boundary. Protocol-owned tool-result
    /// host metadata remains durable but is omitted from the model projection.
    ///
    /// A fork child's copied rows are projected for the child: an activation
    /// row it copied names its key without the body, a skill body it copied
    /// is named unless its fork notice carries the skill, and a fork notice
    /// it copied from an earlier fork reads as history.
    ///
    /// # Errors
    ///
    /// [`ModelBoundaryProjectionError`] when a row does not hold the bytes
    /// its typed identity names, or when a key's newest instruction
    /// activation row is the session's own and holds a retired body (a torn
    /// document: a compaction never retires a key's newest row): the
    /// projection fails closed.
    pub fn messages_for_model_boundary(
        &self,
    ) -> Result<Vec<Message>, ModelBoundaryProjectionError> {
        self.project_model_boundary(self.messages())
    }

    /// [`Self::messages_for_model_boundary`] over the first `count` live
    /// messages only.
    ///
    /// Owners that summarize an admitted transcript prefix while later rows
    /// keep committing need the projection of exactly that prefix. A request
    /// past the end fails closed like [`Self::transcript_prefix_digest`]
    /// instead of projecting a shorter transcript.
    pub fn messages_for_model_boundary_prefix(
        &self,
        count: usize,
    ) -> Result<Vec<Message>, serde_json::Error> {
        let messages = self.messages.get(..count).ok_or_else(|| {
            <serde_json::Error as serde::ser::Error>::custom(format!(
                "model boundary projection requested for {count} messages but the transcript has {}",
                self.messages.len()
            ))
        })?;
        self.project_model_boundary(messages)
            .map_err(|error| <serde_json::Error as serde::ser::Error>::custom(error.to_string()))
    }

    /// The model's view of `messages`, a prefix of this session's rows.
    fn project_model_boundary(
        &self,
        messages: &[Message],
    ) -> Result<Vec<Message>, ModelBoundaryProjectionError> {
        crate::digest_observability::record_transcript_pass(
            crate::digest_observability::TranscriptPass::BoundaryProjection,
            messages.len(),
        );
        // Every operator-instruction entry row read here holds the bytes its
        // typed identity names: the transcript buffer verifies each row once,
        // and a row cannot change in place without dropping that record.
        self.verify_operator_instruction_rows(messages.len())
            .map_err(|reason| ModelBoundaryProjectionError {
                session_id: self.id().clone(),
                reason,
            })?;
        let copied = crate::fork_notice::CopiedForkRows::of(
            self.messages(),
            self.id(),
            self.metadata()
                .get(crate::fork_notice::SESSION_FORK_SEED_KEY),
        );
        let forked = crate::fork_notice::project_fork_rows(self.id(), messages, copied.as_ref());
        if forked.is_some() {
            crate::digest_observability::record_transcript_pass(
                crate::digest_observability::TranscriptPass::BoundaryCopy,
                messages.len(),
            );
        }
        let messages = forked.as_deref().unwrap_or(messages);
        // A key whose newest activation row is the session's own keeps that
        // row's body; a torn document that retired it fails closed. The
        // whole transcript is judged, not `messages`: a prefix may end
        // before the row that superseded a retired one.
        refuse_own_retired_activation_head(self.id(), self.messages()).map_err(|reason| {
            ModelBoundaryProjectionError {
                session_id: self.id().clone(),
                reason,
            }
        })?;
        // The one copy of the rows: every later step writes into it.
        let mut projected = crate::types::materialize_latest_system_prompt_versions(messages);
        crate::digest_observability::record_transcript_pass(
            crate::digest_observability::TranscriptPass::BoundaryCopy,
            messages.len(),
        );
        project_instruction_activation_rows_in_place(self.id(), &mut projected).map_err(
            |reason| ModelBoundaryProjectionError {
                session_id: self.id().clone(),
                reason,
            },
        )?;
        // Operator-instruction entries a fork copied read as history in the
        // child.
        operator_instructions::project_verified_operator_instruction_messages_in_place(
            self.id(),
            &mut projected,
        );
        crate::types::strip_tool_result_host_metadata(&mut projected);
        Ok(projected)
    }

    /// Which rows this session's transcript buffer holds
    /// ([`TranscriptRowsStamp`]): process-local, never stored, never sent.
    /// It is not the transcript's revision
    /// ([`Self::transcript_revision`]), which is the durable digest of the
    /// rows: two sessions read back from one stored document have one
    /// revision and two stamps.
    pub(crate) fn transcript_rows_stamp(&self) -> TranscriptRowsStamp {
        self.messages.rows_stamp()
    }

    /// The sums a pressure estimate takes of the transcript's assistant
    /// rows, with their shape, when the transcript buffer can vouch for
    /// them. The buffer measures each assistant row once and keeps the
    /// sums; they are process-local, never stored, never sent, and part of
    /// no digest ([`crate::agent::compact::AssistantRowsPressure`]).
    pub(crate) fn assistant_rows_pressure(
        &self,
    ) -> Option<crate::agent::compact::AssistantRowsPressure> {
        self.messages.assistant_rows_pressure()
    }

    /// Everything [`Self::messages_for_model_boundary`] reads of this
    /// session: see [`ModelBoundaryInputs`].
    pub(crate) fn model_boundary_inputs(&self) -> ModelBoundaryInputs {
        ModelBoundaryInputs {
            rows: self.transcript_rows_stamp(),
            session_id: self.id().clone(),
            fork_seed: self
                .metadata()
                .get(crate::fork_notice::SESSION_FORK_SEED_KEY)
                .cloned(),
        }
    }

    /// The text [`Session::last_assistant_text`] returns, paired with the
    /// occurrence id of the exact assistant message it was read from.
    pub(crate) fn last_assistant_text_occurrence(
        &self,
    ) -> Option<(String, Option<crate::types::AssistantMessageId>)> {
        self.messages.iter().rev().find_map(|m| match m {
            Message::BlockAssistant(a) => {
                let text = assistant_message_text(a);
                (!text.is_empty()).then_some((text, a.assistant_message_id))
            }
            _ => None,
        })
    }

    /// The text of the latest assistant message that carries tool calls,
    /// empty when it carries no text, paired with that message's occurrence
    /// id: the message of the latest tool round.
    ///
    /// A turn that ended by declaring no action reports what its own
    /// declaring message said. Unlike
    /// [`Self::last_assistant_text_occurrence`] it never reaches back to an
    /// earlier answer that has text, and it passes over the assistant
    /// messages a tool of the round appended after the round's results
    /// (they carry no tool call), so a sibling tool's output is not reported
    /// as what the agent said.
    pub(crate) fn latest_tool_round_assistant_text(
        &self,
    ) -> Option<(String, Option<crate::types::AssistantMessageId>)> {
        self.messages.iter().rev().find_map(|m| match m {
            Message::BlockAssistant(a) if a.has_tool_calls() => {
                Some((assistant_message_text(a), a.assistant_message_id))
            }
            _ => None,
        })
    }

    /// Get the last assistant message text content.
    ///
    /// Concatenates both `Text` (display) and `Transcript` (spoken) blocks
    /// in document order, since both lanes project to the same human-readable
    /// stream. Lane provenance is preserved on the underlying `AssistantBlock`
    /// for callers that need it.
    pub fn last_assistant_text(&self) -> Option<String> {
        self.last_assistant_text_occurrence().map(|(text, _)| text)
    }

    /// Count tool calls made
    pub fn tool_call_count(&self) -> usize {
        self.messages
            .iter()
            .filter_map(|m| match m {
                Message::BlockAssistant(a) => Some(
                    a.blocks
                        .iter()
                        .filter(|b| matches!(b, crate::types::AssistantBlock::ToolUse { .. }))
                        .count(),
                ),
                _ => None,
            })
            .sum()
    }

    /// Get non-component session metadata.
    ///
    /// Typed realtime/system-context reducer projections are intentionally not
    /// exposed through this raw map. WholeBlob serialization materializes its
    /// compatibility projection separately; HeadCanonical binds typed
    /// component roots.
    pub fn metadata(&self) -> &serde_json::Map<String, serde_json::Value> {
        &self.metadata
    }

    /// Borrow the accumulated projection for explicit WholeBlob compatibility
    /// encoding. HeadCanonical code must use the compact component prefix.
    pub(crate) fn whole_blob_realtime_transcript_state(
        &self,
    ) -> Option<&SessionRealtimeTranscriptState> {
        self.realtime_transcript.whole_blob_projection()
    }

    /// Inject the accumulated realtime projection into a WholeBlob metadata
    /// map. HeadCanonical digest/head builders must not call this: they bind
    /// the compact event prefix directly and never materialize this value.
    pub(crate) fn inject_realtime_whole_blob_projection(
        &self,
        metadata: &mut serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), serde_json::Error> {
        if let Some(projection) = self.whole_blob_realtime_transcript_state() {
            metadata.insert(
                SESSION_REALTIME_TRANSCRIPT_STATE_KEY.to_string(),
                serde_json::to_value(projection)?,
            );
        }
        Ok(())
    }

    /// Current authenticated realtime component-event prefix, including every
    /// event staged since the last durable acknowledgement.
    pub(crate) fn realtime_component_event_prefix(
        &self,
    ) -> Result<crate::ComponentEventPrefixAuthority, RealtimeTranscriptSidecarError> {
        self.realtime_transcript.successor_prefix()
    }

    /// Durable predecessor from which the pending realtime suffix extends.
    pub(crate) fn realtime_component_event_acknowledged_prefix(
        &self,
    ) -> &crate::ComponentEventPrefixAuthority {
        self.realtime_transcript.acknowledged_prefix()
    }

    /// Convert the inline WholeBlob realtime projection into one parked
    /// HeadCanonical snapshot event.
    ///
    /// This is an explicit store-activation seam, not an ordinary mutation
    /// fallback. Callers must persist the resulting component suffix and
    /// rebound schema-v4 head in one transaction.
    #[doc(hidden)]
    pub fn activate_realtime_component_sidecar(
        &mut self,
    ) -> Result<(), RealtimeTranscriptSidecarError> {
        let Some(value) = self.metadata.get(SESSION_REALTIME_TRANSCRIPT_STATE_KEY) else {
            // WholeBlob deserialization already parks the activation snapshot,
            // while new sessions legitimately begin with an empty prefix.
            return Ok(());
        };
        if !self.realtime_transcript.is_pristine() {
            return Err(RealtimeTranscriptSidecarError::Incoherent(
                "inline realtime projection cannot replace an active component sidecar".to_string(),
            ));
        }
        let state = serde_json::from_value(value.clone())?;
        let projection =
            SessionRealtimeTranscriptProjection::from_inline_snapshot(&self.id, state)?;
        self.metadata.remove(SESSION_REALTIME_TRANSCRIPT_STATE_KEY);
        *self.realtime_transcript = projection;
        Ok(())
    }

    /// Seal the exact realtime event suffix pending at this boundary.
    /// Seal the parked realtime activation/ordinary suffix for an atomic
    /// HeadCanonical store transaction.
    #[doc(hidden)]
    pub fn prepare_realtime_component_event_suffix(
        &self,
    ) -> Result<Option<crate::PreparedComponentEventSuffix>, RealtimeTranscriptSidecarError> {
        self.realtime_transcript.prepare_suffix()
    }

    /// Install a store-verified complete realtime sidecar projection.
    pub(crate) fn install_verified_realtime_component_sequence(
        &mut self,
        sequence: &crate::VerifiedComponentEventSequence,
    ) -> Result<(), RealtimeTranscriptSidecarError> {
        *self.realtime_transcript =
            SessionRealtimeTranscriptProjection::from_verified_sequence(&self.id, sequence)?;
        Ok(())
    }

    /// Adopt the exact prepared realtime prefix after the writing transaction
    /// acknowledges that same successor.
    pub(crate) fn acknowledge_realtime_component_event_suffix(
        &mut self,
        prepared: &crate::PreparedComponentEventSuffix,
        committed: &crate::ComponentEventPrefixAuthority,
    ) -> Result<(), RealtimeTranscriptSidecarError> {
        self.realtime_transcript
            .acknowledge_suffix(prepared, committed)
    }

    pub(crate) fn head_canonical_metadata_projection(
        &self,
    ) -> Result<Arc<SessionHeadMetadataProjection>, serde_json::Error> {
        self.local_state
            .head_canonical_metadata
            .projection(&self.metadata)
            .map_err(<serde_json::Error as serde::ser::Error>::custom)
    }

    pub(crate) fn install_head_canonical_metadata_projection(
        &mut self,
        projection: &Arc<SessionHeadMetadataProjection>,
    ) -> Result<(), String> {
        self.local_state
            .head_canonical_metadata
            .install_snapshot(projection)
    }

    pub(crate) fn acknowledge_head_canonical_metadata_projection(
        &mut self,
        projection: &Arc<SessionHeadMetadataProjection>,
    ) -> Result<(), String> {
        self.local_state
            .head_canonical_metadata
            .acknowledge(projection, &self.metadata)
    }

    /// Adopt one store-committed sticky-fallback control transition as this
    /// actor's HeadCanonical preparation baseline.
    ///
    /// The durable coordinator applied the identical typed control delta
    /// (LLM identity + tool visibility) to the identical committed parent, so
    /// this actor's live values for exactly those keys, applied to its
    /// current baseline, must hash to the committed boundary identity; any
    /// divergence fails closed. Mid-turn mutation intent for every other key
    /// is retained, so the next boundary preparation extends the committed
    /// control boundary instead of its superseded predecessor.
    pub fn acknowledge_head_canonical_control_metadata(
        &mut self,
        committed: &SessionHeadMetadataIdentity,
    ) -> Result<(), String> {
        self.local_state
            .head_canonical_metadata
            .rebase_control_commit_baseline(
                &[SESSION_METADATA_KEY, SESSION_TOOL_VISIBILITY_STATE_KEY],
                &self.metadata,
                committed,
            )
    }

    /// Adopt the runtime's store-owned finalization of committed compaction
    /// projection intents as this actor's HeadCanonical preparation baseline.
    ///
    /// After a compacting run's boundary, the runtime removes the finalized
    /// intents from the committed head in a metadata-only mutation, and this
    /// actor removes the same intents from its own map
    /// ([`Self::complete_compaction_projection_intent`]). So this actor's live
    /// value for exactly that key, applied to its current baseline, must hash
    /// to the committed boundary identity; any divergence fails closed.
    /// Mutation intent for every other key is retained. Adopting a baseline
    /// that already equals `committed` changes nothing.
    pub fn acknowledge_head_canonical_compaction_finalization(
        &mut self,
        committed: &SessionHeadMetadataIdentity,
    ) -> Result<(), String> {
        self.local_state
            .head_canonical_metadata
            .rebase_control_commit_baseline(
                &[crate::memory::SESSION_COMPACTION_PROJECTION_INTENTS_KEY],
                &self.metadata,
                committed,
            )
    }

    pub(crate) fn validate_head_canonical_metadata_acknowledgement(
        &self,
        projection: &Arc<SessionHeadMetadataProjection>,
    ) -> Result<(), String> {
        self.local_state
            .head_canonical_metadata
            .validate_acknowledgement(projection, &self.metadata)
    }

    fn mark_head_canonical_metadata_key_mutated(&mut self, key: &str) {
        self.local_state
            .head_canonical_metadata
            .mark_key_mutated(key);
    }

    fn adopt_head_canonical_metadata_baseline_from(&mut self, source: &Session) {
        self.local_state.head_canonical_metadata =
            source.local_state.head_canonical_metadata.clone();
        self.local_state.durable_rewrite_count = source.local_state.durable_rewrite_count;
    }

    /// Record that a durable HeadCanonical head of this session covers
    /// `rewrite_count` rewrite occurrences.
    ///
    /// A HeadCanonical checkpoint persists the rewrite occurrences after that
    /// head by proving the graph suffix from it, which needs their bodies, so
    /// [`Self::retire_transcript_history`] never retires past this count.
    pub(crate) fn note_durable_transcript_rewrites(&mut self, rewrite_count: u64) {
        self.local_state.durable_rewrite_count =
            Some(usize::try_from(rewrite_count).unwrap_or(usize::MAX));
    }

    /// Whether a durable HeadCanonical head describes this session. Its
    /// recovery reads a provisional tail written after a transcript rewrite
    /// as a rewrite descendant of that head; a session without one (a
    /// WholeBlob session) is recovered only from a strict continuation of its
    /// committed transcript.
    pub(crate) fn has_durable_head_canonical_head(&self) -> bool {
        self.local_state.durable_rewrite_count.is_some()
    }

    /// The graph this session holds validated in this process, when its
    /// durable HeadCanonical head bounds retirement; `None` without a durable
    /// head (a WholeBlob session retires after each compaction instead) or
    /// when the graph is not held, so nothing parses or validates it here.
    fn durable_head_held_graph(&self) -> Option<std::sync::Arc<TranscriptHistoryState>> {
        if self.local_state.durable_rewrite_count.is_none()
            || self.transcript_history_metadata_validation
                != TranscriptHistoryMetadataValidation::Validated
        {
            return None;
        }
        self.local_state.shared_state.get()
    }

    /// Retire the live graph to `retention` after a checkpoint moved this
    /// session's durable HeadCanonical head over its rewrites, and report the
    /// graph's retired count for the run's boundary commit to apply to the
    /// stored rows. Only a session with a durable head whose graph this
    /// process holds validated does any work: an unchanged graph is never
    /// parsed or validated again, and a session without a durable head
    /// answers `None`.
    pub(crate) fn retire_transcript_history_after_checkpoint(
        &mut self,
        retention: TranscriptHistoryRetention,
    ) -> Result<Option<usize>, TranscriptEditError> {
        if self.durable_head_held_graph().is_none() {
            return Ok(None);
        }
        self.retire_transcript_history(retention)?;
        Ok(self
            .durable_head_held_graph()
            .map(|history| history.retired_count()))
    }

    #[cfg(test)]
    pub(crate) fn durable_transcript_rewrite_count_for_test(&self) -> Option<usize> {
        self.local_state.durable_rewrite_count
    }

    fn set_metadata_unchecked(&mut self, key: &str, value: serde_json::Value) {
        // Reapplying an identical durable projection is not a session-content
        // mutation. In particular, cold materialization restores
        // SessionMetadata and SessionBuildState before it knows whether the
        // values changed; advancing `updated_at` for an exact no-op would
        // manufacture a content change even though the committed document is
        // unchanged.
        if self.metadata.get(key) == Some(&value) {
            return;
        }
        self.mark_head_canonical_metadata_key_mutated(key);
        self.metadata.insert(key.to_string(), value);
        if key == SESSION_TRANSCRIPT_HISTORY_STATE_KEY {
            self.metadata
                .remove(SESSION_TRANSCRIPT_REWRITE_PREFIX_AUTHORITY_KEY);
            self.local_state.shared_state.clear();
            self.transcript_history_metadata_validation =
                TranscriptHistoryMetadataValidation::RequiresValidation;
        }
        self.mark_content_mutated(SystemTime::now());
    }

    /// Install a graph a typed path already validated as the singular
    /// in-memory authority.
    ///
    /// The serialized graph and rewrite-prefix projection are absent from
    /// ordinary metadata. WholeBlob encoding synthesizes them at the explicit
    /// wire boundary; HeadCanonical consumes this shared typed state directly.
    fn install_validated_transcript_history_state(
        &mut self,
        state: TranscriptHistoryState,
    ) -> Result<(), serde_json::Error> {
        let state = std::sync::Arc::new(state);
        let unchanged = self.local_state.shared_state.get().is_some_and(|current| {
            current.graph_prefix() == state.graph_prefix()
                && current.rewrite_prefix() == state.rewrite_prefix()
                && current.head() == state.head()
        });
        self.metadata.remove(SESSION_TRANSCRIPT_HISTORY_STATE_KEY);
        self.metadata
            .remove(SESSION_TRANSCRIPT_REWRITE_PREFIX_AUTHORITY_KEY);
        if unchanged {
            self.local_state.shared_state.set(state);
            self.transcript_history_metadata_validation =
                TranscriptHistoryMetadataValidation::Validated;
            return Ok(());
        }
        self.local_state.shared_state.set(state);
        self.transcript_history_metadata_validation =
            TranscriptHistoryMetadataValidation::Validated;
        Ok(())
    }

    /// Retire transcript-history occurrences beyond `retention`.
    ///
    /// Applies the graph owner's one re-anchoring transition
    /// (`TranscriptHistoryState::retire_occurrences_beyond`) and installs
    /// the result. Commits and rolling prefix digests are unchanged, so every
    /// rewrite authority that binds the graph still verifies; only the bodies
    /// of retired occurrences go. Returns how many occurrences this call
    /// retired.
    ///
    /// A session a durable HeadCanonical head describes keeps every
    /// occurrence that head does not cover yet, even past `retention`: the
    /// next checkpoint persists them by proving the graph suffix from that
    /// head. Its next retirement after that checkpoint catches up.
    pub fn retire_transcript_history(
        &mut self,
        retention: TranscriptHistoryRetention,
    ) -> Result<usize, TranscriptEditError> {
        let Some(history) = self.validated_transcript_history_state()? else {
            return Ok(0);
        };
        if history.state().commit_count() - history.state().retired_count()
            <= retention.retained_rewrites()
        {
            return Ok(0);
        }
        let mut state = history.state().clone();
        let retired = match self.local_state.durable_rewrite_count {
            Some(durable) => state.retire_occurrences_through(
                state
                    .commit_count()
                    .saturating_sub(retention.retained_rewrites())
                    .min(durable),
            )?,
            None => state.retire_occurrences_beyond(retention)?,
        };
        if retired != 0 {
            self.install_validated_transcript_history_state(state)
                .map_err(|error| TranscriptEditError::HistoryStateMalformed(error.to_string()))?;
        }
        Ok(retired)
    }

    /// Small rewrite-prefix fact for receipt comparison.
    #[must_use]
    pub fn transcript_rewrite_prefix_authority(
        &self,
    ) -> Option<TranscriptRewritePrefixAccumulator> {
        if let Some(state) = self.local_state.shared_state.get() {
            return Some(state.rewrite_prefix().clone());
        }
        serde_json::from_value(
            self.metadata
                .get(SESSION_TRANSCRIPT_REWRITE_PREFIX_AUTHORITY_KEY)?
                .clone(),
        )
        .ok()
    }

    #[cfg(test)]
    pub(crate) fn set_metadata_unchecked_for_test(&mut self, key: &str, value: serde_json::Value) {
        self.set_metadata_unchecked(key, value);
    }

    fn fork_metadata_projection(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut metadata = self.metadata.clone();
        metadata.retain(|key, _| !is_session_authority_metadata_key(key));
        metadata
    }

    /// The compaction cadence `metadata` holds, without its two facts about
    /// one exact transcript: the last answered request's input count (the
    /// projection anchor) and a context refusal. A fork at a point and a
    /// host transcript edit leave a transcript neither was recorded on; the
    /// next answered request anchors again. `None` when the cadence holds
    /// neither fact or does not decode (the agent refuses a corrupt cadence
    /// when it loads it).
    fn compaction_cadence_without_transcript_facts(
        metadata: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<serde_json::Value> {
        let value = metadata.get(crate::compact::SESSION_COMPACTION_CADENCE_KEY)?;
        let mut cadence =
            serde_json::from_value::<crate::compact::SessionCompactionCadence>(value.clone())
                .ok()?;
        if cadence.last_answered_request.is_none()
            && cadence.last_context_refusal_boundary_index.is_none()
        {
            return None;
        }
        cadence.last_answered_request = None;
        cadence.last_context_refusal_boundary_index = None;
        serde_json::to_value(cadence).ok()
    }

    fn remove_metadata_unchecked(&mut self, key: &str) {
        let removed = self.metadata.remove(key).is_some();
        let mut changed = removed;
        if key == SESSION_TRANSCRIPT_HISTORY_STATE_KEY {
            changed |= self.local_state.shared_state.get().is_some();
            changed |= self
                .metadata
                .remove(SESSION_TRANSCRIPT_REWRITE_PREFIX_AUTHORITY_KEY)
                .is_some();
            self.local_state.shared_state.clear();
            self.transcript_history_metadata_validation =
                TranscriptHistoryMetadataValidation::Validated;
        }
        if changed {
            self.mark_head_canonical_metadata_key_mutated(key);
            self.mark_content_mutated(SystemTime::now());
        }
    }

    /// Set a metadata value when the key is not reserved for generated authority.
    pub fn try_set_metadata(
        &mut self,
        key: &str,
        value: serde_json::Value,
    ) -> Result<(), ReservedSessionMetadataKey> {
        if is_session_authority_metadata_key(key) {
            return Err(ReservedSessionMetadataKey::new(key));
        }
        self.set_metadata_unchecked(key, value);
        Ok(())
    }

    /// Set a metadata value.
    ///
    /// Reserved generated-authority metadata keys fail closed and are left
    /// untouched. Use the typed setters for those keys.
    pub fn set_metadata(&mut self, key: &str, value: serde_json::Value) {
        if let Err(err) = self.try_set_metadata(key, value) {
            tracing::warn!(error = %err, "rejected raw session metadata mutation");
        }
    }

    /// Backfill a missing metadata value without changing `updated_at`.
    ///
    /// This is only for compatibility reads that need to hydrate metadata from
    /// an older projection. Semantic metadata mutations must use
    /// [`Session::set_metadata`] so the session timestamp advances.
    pub fn backfill_metadata_if_absent(&mut self, key: &str, value: serde_json::Value) -> bool {
        if is_session_authority_metadata_key(key) {
            tracing::warn!(
                metadata_key = key,
                "rejected raw session metadata backfill for authority key"
            );
            return false;
        }
        if self.metadata.contains_key(key) {
            false
        } else {
            self.metadata.insert(key.to_string(), value);
            self.mark_head_canonical_metadata_key_mutated(key);
            true
        }
    }

    /// Remove a metadata value.
    pub fn remove_metadata(&mut self, key: &str) {
        if is_session_authority_metadata_key(key) {
            tracing::warn!(
                metadata_key = key,
                "rejected raw session metadata removal for authority key"
            );
            return;
        }
        if self.metadata.remove(key).is_some() {
            self.mark_head_canonical_metadata_key_mutated(key);
            self.mark_content_mutated(SystemTime::now());
        }
    }

    /// Store SessionMetadata in the session metadata map.
    pub fn set_session_metadata(
        &mut self,
        metadata: SessionMetadata,
    ) -> Result<(), serde_json::Error> {
        let metadata =
            session_durable_config_authority::authorize_session_metadata_persist(metadata)
                .map_err(<serde_json::Error as serde::ser::Error>::custom)?
                .into_metadata();
        let value = serde_json::to_value(metadata)?;
        self.set_metadata_unchecked(SESSION_METADATA_KEY, value);
        Ok(())
    }

    /// Load SessionMetadata from the session metadata map.
    ///
    /// If the reserved key exists but cannot pass typed generated restore,
    /// fail closed instead of treating corrupted machine facts as absent.
    pub fn session_metadata(&self) -> Option<SessionMetadata> {
        match self.try_session_metadata() {
            Ok(metadata) => metadata,
            Err(err) => fail_closed_generated_restore("session-metadata", err),
        }
    }

    /// Try to load SessionMetadata through generated restore authority.
    pub fn try_session_metadata(&self) -> Result<Option<SessionMetadata>, serde_json::Error> {
        try_session_metadata_from_map(&self.metadata)
    }

    /// Read metadata for a caller, preserving absence and redacting decoder details.
    pub fn restored_metadata(&self) -> Result<Option<SessionMetadata>, SessionError> {
        self.try_session_metadata()
            .map_err(|_| SessionError::restore_rejected(SessionRestoreRecord::Metadata))
    }

    /// Read lifecycle terminal for a caller, preserving absence and redacting decoder details.
    pub fn restored_lifecycle_terminal(
        &self,
    ) -> Result<Option<SessionLifecycleTerminal>, SessionError> {
        self.try_lifecycle_terminal()
            .map_err(|_| SessionError::restore_rejected(SessionRestoreRecord::LifecycleTerminal))
    }

    /// Read build state for a caller, preserving absence and redacting decoder details.
    pub fn restored_build_state(&self) -> Result<Option<SessionBuildState>, SessionError> {
        self.try_build_state()
            .map_err(|_| SessionError::restore_rejected(SessionRestoreRecord::BuildState))
    }

    /// Check the exact body selected for actor construction before handing
    /// it to code that relies on already restored machine facts. Independent
    /// observations such as history need only decode the records they use.
    pub fn validate_for_resume(&self) -> Result<(), SessionError> {
        self.restore_settings()
            .map(drop)
            .map_err(SessionError::restore_rejected)
    }

    /// Decode the selected snapshot once. The runtime store remains the
    /// authority for archive status even when the document terminal decodes.
    pub fn restore_settings(&self) -> Result<RestoredSessionSettings, SessionRestoreRecord> {
        let metadata = self
            .try_session_metadata()
            .map_err(|_| SessionRestoreRecord::Metadata)?;
        let deferred_turn = self
            .try_deferred_turn_state()
            .map_err(|_| SessionRestoreRecord::DeferredTurn)?;
        self.try_lifecycle_terminal()
            .map_err(|_| SessionRestoreRecord::LifecycleTerminal)?;
        let build_state = self
            .try_build_state()
            .map_err(|_| SessionRestoreRecord::BuildState)?;
        Ok(RestoredSessionSettings {
            metadata,
            deferred_turn,
            build_state,
        })
    }

    /// Store durable deferred-turn control state in the session metadata map.
    pub fn set_deferred_turn_state(
        &mut self,
        state: SessionDeferredTurnState,
    ) -> Result<(), serde_json::Error> {
        let state = validate_deferred_turn_snapshot(state)
            .map_err(<serde_json::Error as serde::ser::Error>::custom)?;
        let value = serde_json::to_value(state)?;
        self.set_metadata_unchecked(SESSION_DEFERRED_TURN_STATE_KEY, value);
        Ok(())
    }

    /// Try to load durable deferred-turn control state through generated restore authority.
    pub fn try_deferred_turn_state(
        &self,
    ) -> Result<Option<SessionDeferredTurnState>, serde_json::Error> {
        self.metadata
            .get(SESSION_DEFERRED_TURN_STATE_KEY)
            .map(|value| {
                let state = serde_json::from_value(value.clone())?;
                validate_deferred_turn_snapshot(state)
                    .map_err(<serde_json::Error as serde::de::Error>::custom)
            })
            .transpose()
    }

    /// Store the open run cursor that a round commit carries.
    pub fn set_run_cursor(&mut self, cursor: &SessionRunCursor) -> Result<(), serde_json::Error> {
        let value = serde_json::to_value(cursor)?;
        self.set_metadata_unchecked(SESSION_RUN_CURSOR_KEY, value);
        Ok(())
    }

    /// Load the open run cursor, if this session carries one.
    pub fn try_run_cursor(&self) -> Result<Option<SessionRunCursor>, serde_json::Error> {
        self.metadata
            .get(SESSION_RUN_CURSOR_KEY)
            .map(|value| serde_json::from_value(value.clone()))
            .transpose()
    }

    /// Remove the run cursor once the run's final boundary is saved.
    pub fn clear_run_cursor(&mut self) {
        self.remove_metadata_unchecked(SESSION_RUN_CURSOR_KEY);
    }

    /// Record that run `run_id` ended by declaring no action.
    ///
    /// This is the one persisted record of a declared run's end and this is
    /// its one writer. The loop calls it from the turn machine's fact at the
    /// completed terminal, right before the save that removes the run
    /// cursor, so a stored document never holds the record beside an open
    /// cursor of its run, and the record becomes durable with the run's
    /// terminal. That save is best effort like any run's closing save: where
    /// it lands nothing, the store still holds the round's commit with the
    /// declaration in its cursor, and the record is written when the run is
    /// resumed from it or by the next save that lands.
    pub(crate) fn record_declared_no_action(
        &mut self,
        run_id: &crate::lifecycle::RunId,
        declaration: &crate::no_action::NoActionDeclaration,
    ) -> Result<(), serde_json::Error> {
        let transcript_len = self.messages.len();
        let stored = StoredNoActionRecord {
            run_id: run_id.clone(),
            reason: declaration.reason.clone(),
            transcript_len,
            binding: no_action_record_binding(
                &self.id,
                run_id,
                declaration.reason.as_str(),
                transcript_len,
            ),
        };
        let value = serde_json::to_value(stored)?;
        self.set_metadata_unchecked(SESSION_NO_ACTION_RECORD_KEY, value);
        Ok(())
    }

    /// Remove the record of a declared run's end from the live session when
    /// a run starts. The removal is durable with that run's first save; the
    /// read does not rest on it ([`Self::no_action_record`]).
    pub(crate) fn clear_no_action_record(&mut self) {
        self.remove_metadata_unchecked(SESSION_NO_ACTION_RECORD_KEY);
    }

    /// This document's no-action record: the id and the declared reason of
    /// the run that ended by declaring no action, answered while that run
    /// is the last thing this document's transcript holds
    /// ([`crate::no_action::NoActionRecord`]).
    ///
    /// `None` when nothing is on record that this document is consistent
    /// with. The stored member is answered only when
    ///
    /// - it decodes and its binding verifies for this session, its run, its
    ///   reason and its place in the transcript (a copy in another session
    ///   and an edited reason, run or place are not answered);
    /// - the transcript holds exactly as many messages as when the run
    ///   ended: whatever a later run saved, a prompt alone included,
    ///   follows them, so the record is not answered after it; and
    /// - the latest assistant message that names a run names the record's.
    ///
    /// A build that does not know the record keeps the member through its
    /// own later runs and never removes it; the last two checks are what
    /// keep the earlier run's reason from being answered for them. This
    /// build also removes the member when a run starts.
    ///
    /// What the answer is not: it is not a statement about a run that left
    /// nothing in this document. A run that started after the record's and
    /// has saved nothing (it is still before its first save, it failed
    /// before it, or its process ended first) is not in the document, and
    /// the answer still names the earlier run. A session service that reads
    /// stored documents adds what it knows beside the document
    /// ([`crate::service::SessionService::read_no_action_record`]). The
    /// record always names its run: compare
    /// [`crate::no_action::NoActionRecord::run_id`] with the run you ask
    /// about. Nor does a consistent record show who wrote it: the binding is
    /// an unkeyed SHA-256 over the session, the run, the reason word and the
    /// transcript's length, so whoever can write the stored document can
    /// write a consistent record. Through this build's API only the
    /// declared end of a run writes the member.
    pub fn no_action_record(&self) -> Option<crate::no_action::NoActionRecord> {
        let stored: StoredNoActionRecord =
            serde_json::from_value(self.metadata.get(SESSION_NO_ACTION_RECORD_KEY)?.clone())
                .ok()?;
        if stored.binding
            != no_action_record_binding(
                &self.id,
                &stored.run_id,
                stored.reason.as_str(),
                stored.transcript_len,
            )
        {
            return None;
        }
        if self.messages.len() != stored.transcript_len {
            return None;
        }
        let latest_run = self.messages.iter().rev().find_map(|m| match m {
            Message::BlockAssistant(a) => a.identity.run_id.as_ref(),
            _ => None,
        })?;
        if *latest_run != stored.run_id {
            return None;
        }
        Some(crate::no_action::NoActionRecord::new(
            stored.run_id,
            crate::no_action::NoActionDeclaration::new(stored.reason),
        ))
    }

    /// The record of `run_id`, when that run ended by declaring no action
    /// and its record is answered ([`Self::no_action_record`]). A record of
    /// another run, an earlier one included, is not an answer for `run_id`.
    pub fn no_action_record_for_run(
        &self,
        run_id: &crate::lifecycle::RunId,
    ) -> Option<crate::no_action::NoActionRecord> {
        self.no_action_record()?.for_run(run_id)
    }

    /// Whether this session is a deferred template: it carries no messages
    /// and no deferred-turn state. A deferred create that resumes a template
    /// marks its first turn pending, as it does for a new session.
    pub fn is_deferred_template(&self) -> bool {
        self.messages().is_empty() && !self.metadata.contains_key(SESSION_DEFERRED_TURN_STATE_KEY)
    }

    /// Load durable deferred-turn control state from the session metadata map.
    ///
    /// Rejected durable facts fail closed through the generated restore
    /// authority. Callers that need the typed rejection must use
    /// [`Self::try_deferred_turn_state`].
    pub fn deferred_turn_state(&self) -> Option<SessionDeferredTurnState> {
        match self.try_deferred_turn_state() {
            Ok(state) => state,
            Err(err) => fail_closed_generated_restore("deferred-turn", err),
        }
    }

    /// Stage an external-callback batch without publishing any
    /// provider-visible tool results or sibling transcript effects.
    pub(crate) fn stage_pending_callback_tool_batch(
        &mut self,
        batch: PendingCallbackToolBatch,
    ) -> Result<(), PendingCallbackBatchError> {
        if matches!(
            self.callback_tool_batch_state()?,
            Some(CallbackToolBatchState::Pending { .. })
        ) {
            return Err(PendingCallbackBatchError::AlreadyStaged);
        }
        validate_pending_callback_batch(self.messages(), &batch)?;
        let value = serde_json::to_value(CallbackToolBatchState::Pending { batch })
            .map_err(|error| PendingCallbackBatchError::Malformed(error.to_string()))?;
        self.set_metadata_unchecked(SESSION_PENDING_CALLBACK_BATCH_KEY, value);
        Ok(())
    }

    fn callback_tool_batch_state(
        &self,
    ) -> Result<Option<CallbackToolBatchState>, PendingCallbackBatchError> {
        self.metadata
            .get(SESSION_PENDING_CALLBACK_BATCH_KEY)
            .map(|value| {
                serde_json::from_value(value.clone())
                    .map_err(|error| PendingCallbackBatchError::Malformed(error.to_string()))
            })
            .transpose()
    }

    /// Does this tool-result tail contain the callback results in the applied
    /// receipt? Completed siblings may be interleaved with those results.
    /// This is an accounting observation, not callback admission.
    pub(crate) fn tail_contains_applied_callback(
        &self,
        tail: &[ToolResult],
    ) -> Result<bool, PendingCallbackBatchError> {
        let Some(CallbackToolBatchState::Applied { results, .. }) =
            self.callback_tool_batch_state()?
        else {
            return Ok(false);
        };
        let mut tail = tail.iter();
        Ok(!results.is_empty() && results.iter().all(|applied| tail.any(|row| row == applied)))
    }

    /// Restore the typed callback batch. A corrupt durable record is a typed
    /// refusal, never "no pending callback".
    pub(crate) fn pending_callback_tool_batch(
        &self,
    ) -> Result<Option<PendingCallbackToolBatch>, PendingCallbackBatchError> {
        match self.callback_tool_batch_state()? {
            Some(CallbackToolBatchState::Pending { batch }) => {
                validate_pending_callback_batch(self.messages(), &batch)?;
                Ok(Some(batch))
            }
            Some(CallbackToolBatchState::Applied { .. }) | None => Ok(None),
        }
    }

    /// Validate external callback results and combine them with staged sibling
    /// results in the original assistant tool-use order, without mutation.
    pub(crate) fn resolve_pending_callback_tool_results(
        &self,
        incoming: Vec<ToolResult>,
    ) -> Result<ResolvedPendingCallbackToolResults, PendingCallbackBatchError> {
        let Some(state) = self.callback_tool_batch_state()? else {
            return Ok(ResolvedPendingCallbackToolResults::NoState);
        };
        let batch = match state {
            CallbackToolBatchState::Pending { batch } => batch,
            CallbackToolBatchState::Applied {
                tool_use_order,
                results,
                callback_settlement_failures,
                async_ops,
                ..
            } => {
                let incoming =
                    attach_callback_settlement_failures(incoming, &callback_settlement_failures);
                let incoming_by_id = unique_tool_results(incoming)?;
                let expected = tool_use_order.iter().cloned().collect::<BTreeSet<_>>();
                let actual = incoming_by_id.keys().cloned().collect::<BTreeSet<_>>();
                if actual != expected {
                    return Err(PendingCallbackBatchError::ResultSetMismatch { expected, actual });
                }
                let delivered = tool_use_order
                    .iter()
                    .map(|id| incoming_by_id.get(id).cloned())
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| {
                        PendingCallbackBatchError::Malformed(
                            "applied callback receipt is missing an ordered result".to_string(),
                        )
                    })?;
                return if delivered == results {
                    Ok(ResolvedPendingCallbackToolResults::AlreadyApplied { async_ops })
                } else {
                    Err(PendingCallbackBatchError::ConflictingRedelivery)
                };
            }
        };
        validate_pending_callback_batch(self.messages(), &batch)?;
        let incoming =
            attach_callback_settlement_failures(incoming, &batch.callback_settlement_failures);
        let incoming_by_id = unique_tool_results(incoming)?;
        let expected = batch
            .pending_tool_use_ids
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        let actual = incoming_by_id.keys().cloned().collect::<BTreeSet<_>>();
        if actual != expected {
            return Err(PendingCallbackBatchError::ResultSetMismatch { expected, actual });
        }
        let mut all_by_id = unique_tool_results(batch.completed_results.clone())?;
        all_by_id.extend(incoming_by_id);
        let ordered = batch
            .tool_use_order
            .iter()
            .map(|id| {
                all_by_id.remove(id).ok_or_else(|| {
                    PendingCallbackBatchError::Malformed(format!(
                        "no result is available for assistant tool id '{id}'"
                    ))
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        if !all_by_id.is_empty() {
            return Err(PendingCallbackBatchError::Malformed(format!(
                "results contain ids absent from assistant tool-use order: {:?}",
                all_by_id.keys().collect::<Vec<_>>()
            )));
        }
        Ok(ResolvedPendingCallbackToolResults::Pending {
            batch,
            ordered_results: ordered,
        })
    }

    /// Publish the already-resolved full `ToolResults` set and any
    /// transcript-producing sibling effects as one adjacent message batch,
    /// then replace the durable staging record with an idempotency receipt.
    pub(crate) fn commit_pending_callback_tool_results(
        &mut self,
        batch: &PendingCallbackToolBatch,
        ordered_results: Vec<ToolResult>,
        post_tool_messages: Vec<Message>,
    ) -> Result<(), PendingCallbackBatchError> {
        let current = self
            .pending_callback_tool_batch()?
            .ok_or(PendingCallbackBatchError::Missing)?;
        if &current != batch {
            return Err(PendingCallbackBatchError::Malformed(
                "pending callback batch changed between prepare and commit".to_string(),
            ));
        }
        let actual_order = ordered_results
            .iter()
            .map(|result| result.tool_use_id.clone())
            .collect::<Vec<_>>();
        if actual_order != batch.tool_use_order {
            return Err(PendingCallbackBatchError::Malformed(format!(
                "resolved result order {actual_order:?} does not match assistant order {:?}",
                batch.tool_use_order
            )));
        }
        self.push(Message::tool_results(ordered_results.clone()));
        let pending_ids = batch
            .pending_tool_use_ids
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        let applied_callback_results = ordered_results
            .into_iter()
            .filter(|result| pending_ids.contains(&result.tool_use_id))
            .collect();
        let value = serde_json::to_value(CallbackToolBatchState::Applied {
            tool_use_order: batch.pending_tool_use_ids.clone(),
            results: applied_callback_results,
            callback_settlement_failures: batch.callback_settlement_failures.clone(),
            async_ops: batch.async_ops.clone(),
            post_tool_messages,
            post_tool_messages_applied: false,
            deferred_failure: batch.deferred_failure.clone(),
        })
        .map_err(|error| PendingCallbackBatchError::Malformed(error.to_string()))?;
        self.set_metadata_unchecked(SESSION_PENDING_CALLBACK_BATCH_KEY, value);
        Ok(())
    }

    /// Restore only the failure belonging to this exact pending transcript
    /// tail. An older applied receipt cannot attach to new independent work.
    pub(crate) fn deferred_callback_continuation(
        &self,
    ) -> Result<Option<DeferredCallbackContinuation>, PendingCallbackBatchError> {
        let Some(CallbackToolBatchState::Applied {
            deferred_failure: Some(failure),
            async_ops,
            post_tool_messages,
            post_tool_messages_applied,
            ..
        }) = self.callback_tool_batch_state()?
        else {
            return Ok(None);
        };
        let messages = self.messages();
        let pending_tail = if post_tool_messages_applied {
            // The existing Applied receipt owns this exact suffix. Never scan
            // history or associate a marker with unrelated later messages.
            let Some(pending_len) = messages.len().checked_sub(post_tool_messages.len()) else {
                return Ok(None);
            };
            let (pending, suffix) = messages.split_at(pending_len);
            if suffix != post_tool_messages.as_slice() {
                return Ok(None);
            }
            pending
        } else {
            messages
        };
        let [
            ..,
            Message::BlockAssistant(assistant),
            Message::ToolResults { results, .. },
        ] = pending_tail
        else {
            return Ok(None);
        };
        if !failure.matches_assistant(assistant) {
            return Ok(None);
        }
        if !results
            .iter()
            .map(|result| result.tool_use_id.as_str())
            .eq(failure.tool_use_order.iter().map(String::as_str))
        {
            return Err(PendingCallbackBatchError::Malformed(
                "applied failure receipt does not match the pending result set".to_string(),
            ));
        }
        Ok(Some(DeferredCallbackContinuation { failure, async_ops }))
    }

    /// Clear only the exact applied marker after its engine terminal has been
    /// committed. The historical tool result remains in the transcript.
    pub(crate) fn complete_deferred_callback_failure(
        &mut self,
        expected: &DeferredToolBatchFailure,
    ) -> Result<(), PendingCallbackBatchError> {
        let Some(mut state) = self.callback_tool_batch_state()? else {
            return Ok(());
        };
        let CallbackToolBatchState::Applied {
            deferred_failure, ..
        } = &mut state
        else {
            return Ok(());
        };
        if deferred_failure.as_ref() != Some(expected) {
            return Ok(());
        }
        *deferred_failure = None;
        let value = serde_json::to_value(state)
            .map_err(|error| PendingCallbackBatchError::Malformed(error.to_string()))?;
        self.set_metadata_unchecked(SESSION_PENDING_CALLBACK_BATCH_KEY, value);
        Ok(())
    }

    /// Apply callback-staged post-tool transcript effects only after the
    /// ToolResults tail has been admitted as a pending continuation. This
    /// preserves provider adjacency and prevents the effects from hiding the
    /// continuation boundary from session admission.
    ///
    /// Each returned image is paired with the occurrence id of the assistant
    /// message that carries it (minted when the batch was applied, so a replay
    /// returns the same ids).
    pub(crate) fn apply_pending_callback_resume_effects(
        &mut self,
    ) -> Result<
        Vec<(
            Option<crate::types::AssistantMessageId>,
            crate::event::AssistantImageEvent,
        )>,
        PendingCallbackBatchError,
    > {
        let Some(CallbackToolBatchState::Applied {
            tool_use_order,
            results,
            async_ops,
            post_tool_messages,
            post_tool_messages_applied,
            callback_settlement_failures,
            deferred_failure,
        }) = self.callback_tool_batch_state()?
        else {
            return Ok(Vec::new());
        };
        if post_tool_messages_applied {
            return Ok(Vec::new());
        }
        let image_events = post_tool_messages
            .iter()
            .filter_map(|message| match message {
                Message::BlockAssistant(assistant) => Some(assistant),
                _ => None,
            })
            .flat_map(|assistant| {
                assistant
                    .blocks
                    .iter()
                    .filter_map(crate::event::AssistantImageEvent::from_assistant_block)
                    .map(|image| (assistant.assistant_message_id, image))
            })
            .collect::<Vec<_>>();
        let applied_state = CallbackToolBatchState::Applied {
            tool_use_order,
            results,
            async_ops,
            post_tool_messages: post_tool_messages.clone(),
            post_tool_messages_applied: true,
            callback_settlement_failures,
            deferred_failure,
        };
        let value = serde_json::to_value(applied_state)
            .map_err(|error| PendingCallbackBatchError::Malformed(error.to_string()))?;
        self.push_batch(post_tool_messages);
        self.set_metadata_unchecked(SESSION_PENDING_CALLBACK_BATCH_KEY, value);
        Ok(image_events)
    }

    /// Realize the typed session lifecycle-terminal projection in the session
    /// metadata map.
    ///
    /// The lifecycle-terminal fact is owned by the canonical
    /// [`session_document::SessionDocumentMachineAuthority`]; production archive paths
    /// call this only to realize a machine-emitted `SessionArchiveResolved`
    /// verdict (the value written mirrors the machine's decision — the shell
    /// decides nothing here).
    pub fn set_lifecycle_terminal(
        &mut self,
        terminal: SessionLifecycleTerminal,
    ) -> Result<(), serde_json::Error> {
        let value = serde_json::to_value(terminal)?;
        self.set_metadata_unchecked(SESSION_LIFECYCLE_TERMINAL_KEY, value);
        Ok(())
    }

    /// Try to load the typed session lifecycle-terminal fact.
    ///
    /// Reads the typed [`SESSION_LIFECYCLE_TERMINAL_KEY`]; an absent key means
    /// no terminal fact.
    pub fn try_lifecycle_terminal(
        &self,
    ) -> Result<Option<SessionLifecycleTerminal>, serde_json::Error> {
        try_lifecycle_terminal_from_map(&self.metadata)
    }

    /// Load the typed session lifecycle-terminal fact, failing closed on a
    /// corrupt typed value.
    ///
    /// Callers that need the typed rejection must use
    /// [`Self::try_lifecycle_terminal`].
    pub fn lifecycle_terminal(&self) -> Option<SessionLifecycleTerminal> {
        match self.try_lifecycle_terminal() {
            Ok(state) => state,
            Err(err) => fail_closed_generated_restore("session-lifecycle-terminal", err),
        }
    }

    /// Store recoverable build-only session state in the session metadata map.
    pub fn set_build_state(&mut self, state: SessionBuildState) -> Result<(), serde_json::Error> {
        let state = session_durable_config_authority::authorize_session_build_state_persist(state)
            .map_err(<serde_json::Error as serde::ser::Error>::custom)?
            .into_state();
        let value = serde_json::to_value(state)?;
        self.set_metadata_unchecked(SESSION_BUILD_STATE_KEY, value);
        Ok(())
    }

    /// Load recoverable build-only session state from the session metadata map.
    ///
    /// If the reserved key exists but cannot pass typed generated restore,
    /// fail closed instead of treating corrupted machine facts as absent.
    pub fn build_state(&self) -> Option<SessionBuildState> {
        match self.try_build_state() {
            Ok(state) => state,
            Err(err) => fail_closed_generated_restore("session-build-state", err),
        }
    }

    /// Try to load recoverable build-only session state through generated restore authority.
    pub fn try_build_state(&self) -> Result<Option<SessionBuildState>, serde_json::Error> {
        try_session_build_state_from_map(&self.metadata)
    }

    /// Store durable tool-visibility control state in the session metadata map.
    pub fn set_tool_visibility_state(
        &mut self,
        state: AuthorizedSessionToolVisibilityState,
    ) -> Result<(), serde_json::Error> {
        let value = serde_json::to_value(state.into_state())?;
        self.set_metadata_unchecked(SESSION_TOOL_VISIBILITY_STATE_KEY, value);
        Ok(())
    }

    /// Test-only metadata clear for compatibility assertions.
    ///
    /// Production paths persist an explicit generated-authority projection
    /// rather than making durable absence carry semantic default truth.
    #[cfg(test)]
    pub(crate) fn clear_tool_visibility_state(&mut self) {
        self.remove_metadata_unchecked(SESSION_TOOL_VISIBILITY_STATE_KEY);
    }

    /// Load durable tool-visibility control state from the session metadata map.
    pub fn tool_visibility_state(
        &self,
    ) -> Result<Option<SessionToolVisibilityState>, serde_json::Error> {
        self.try_tool_visibility_state()
    }

    /// Load durable tool-visibility control state while distinguishing absent
    /// metadata from malformed canonical metadata.
    pub fn try_tool_visibility_state(
        &self,
    ) -> Result<Option<SessionToolVisibilityState>, serde_json::Error> {
        try_tool_visibility_state_from_map(&self.metadata)
    }

    /// Load typed transcript revision state from metadata.
    pub fn transcript_history_state(
        &self,
    ) -> Result<Option<TranscriptHistoryState>, serde_json::Error> {
        if let Some(state) = self.local_state.shared_state.get() {
            return Ok(Some(state.as_ref().clone()));
        }
        self.metadata
            .get(SESSION_TRANSCRIPT_HISTORY_STATE_KEY)
            .map(|value| serde_json::from_value(value.clone()))
            .transpose()
    }

    /// [`Self::transcript_history_state`] served from the per-instance
    /// shared cache: one parse per graph value, shared by `Arc` thereafter.
    /// Every write to the history key clears the cache.
    ///
    /// Public for graph-walk consumers (the session-service rewrite-chain
    /// persistence loop materializes 1-2 projections PER COMMIT; a fresh
    /// owned parse per call re-materializes every retained body each time —
    /// the 2026-07-29 per-turn latency incident's dominant clone).
    pub fn transcript_history_state_shared(
        &self,
    ) -> Result<Option<std::sync::Arc<TranscriptHistoryState>>, serde_json::Error> {
        if let Some(state) = self.local_state.shared_state.get() {
            return Ok(Some(state));
        }
        let Some(state) = self.transcript_history_state()? else {
            return Ok(None);
        };
        let state = std::sync::Arc::new(state);
        self.local_state
            .shared_state
            .set(std::sync::Arc::clone(&state));
        Ok(Some(state))
    }

    /// This session's transcript graph together with the proof that it
    /// validates.
    ///
    /// Prefer this over pairing [`Self::validate_transcript_history_state`]
    /// with a separate parse. That pairing establishes the fact and then drops
    /// it on the floor: the parsed value carries no evidence, so every guard it
    /// is handed to re-derives the same whole-graph proof at O(document) cost.
    /// A session whose in-memory marker already records the validation returns
    /// the sealed graph without re-verifying; anything else pays exactly one
    /// full verification here, and no consumer pays again.
    pub fn validated_transcript_history_state(
        &self,
    ) -> Result<Option<ValidatedTranscriptHistory>, TranscriptEditError> {
        let Some(state) = self
            .transcript_history_state_shared()
            .map_err(|err| TranscriptEditError::HistoryStateMalformed(err.to_string()))?
        else {
            return Ok(None);
        };
        if self.transcript_history_metadata_validation
            == TranscriptHistoryMetadataValidation::Validated
        {
            return Ok(Some(ValidatedTranscriptHistory::adopt_session_validated(
                state,
            )));
        }
        Err(TranscriptEditError::HistoryStateMalformed(
            "transcript-history graph has structural bytes but no verified materialization or construction authority"
                .to_string(),
        ))
    }

    /// This session's transcript graph, but ONLY when the session's own marker
    /// already proves it.
    ///
    /// [`Self::validated_transcript_history_state`] SEALS an unmarked graph,
    /// which costs a whole-graph hash. A caller that wants the proof as an
    /// OPTIMIZATION — evidence that lets it skip work it would otherwise do —
    /// has already spent the saving by the time that hash finishes, so this
    /// reports absence rather than paying for evidence. Absence here is never
    /// a verdict about the graph; it only means no proof is on hand for free.
    pub fn already_validated_transcript_history_state(
        &self,
    ) -> Result<Option<ValidatedTranscriptHistory>, serde_json::Error> {
        if self.transcript_history_metadata_validation
            != TranscriptHistoryMetadataValidation::Validated
        {
            return Ok(None);
        }
        Ok(self
            .transcript_history_state_shared()?
            .map(ValidatedTranscriptHistory::adopt_session_validated))
    }

    /// Prove that `state.head` is either the exact live transcript revision or
    /// a content-addressed prefix ancestor of the live transcript.
    ///
    /// `state` must already have crossed graph validation: that proof binds the
    /// retained head body's messages to `state.head`. The remaining relation is
    /// therefore one prefix digest over the live buffer. Warm append paths serve
    /// it from the retained boundary witness; cold/replay callers may pay one
    /// fail-closed prefix derivation.
    pub(crate) fn live_transcript_extends_history_head(
        &self,
        state: &TranscriptHistoryState,
        live_revision: &str,
    ) -> Result<bool, TranscriptEditError> {
        if state.head() == live_revision {
            return Ok(true);
        }
        let current_count = u64::try_from(self.messages.len()).map_err(|_| {
            TranscriptEditError::HistoryStateMalformed(
                "live transcript row count exceeds u64".to_string(),
            )
        })?;
        let endpoint = state.final_endpoint_witness().ok_or_else(|| {
            TranscriptEditError::HistoryStateMalformed(
                "compact transcript graph has no final endpoint witness".to_string(),
            )
        })?;
        if self.exact_message_row_lineage_extends(endpoint.row_prefix(), current_count) {
            return Ok(true);
        }

        let live_prefix_revision = self
            .transcript_prefix_digest(endpoint.message_count())
            .map_err(|error| {
                TranscriptEditError::HistoryStateMalformed(format!(
                    "failed to derive live transcript prefix revision: {error}"
                ))
            })?;
        Ok(live_prefix_revision == state.head())
    }

    /// Load exact compaction projection intents carried to the runtime's
    /// atomic-apply outbox by this session snapshot.
    pub fn compaction_projection_intents(
        &self,
    ) -> Result<Vec<crate::memory::CompactionProjectionIntent>, serde_json::Error> {
        self.metadata
            .get(crate::memory::SESSION_COMPACTION_PROJECTION_INTENTS_KEY)
            .map(|value| serde_json::from_value(value.clone()))
            .transpose()
            .map(Option::unwrap_or_default)
    }

    /// Load persisted compaction intents only after proving that every
    /// already-carried projection ID is backed by this session's validated
    /// transcript graph.
    ///
    /// This is deliberately a validation boundary, not an ID constructor:
    /// durable typed rewrite tags and legacy records can confirm an existing
    /// identity during recovery but cannot mint a new identity.
    pub fn validated_compaction_projection_intents(
        &self,
    ) -> Result<Vec<crate::memory::CompactionProjectionIntent>, serde_json::Error> {
        let intents = self.compaction_projection_intents()?;
        if intents.is_empty() {
            return Ok(intents);
        }
        let history = self
            .validated_transcript_history_state()
            .map_err(|error| <serde_json::Error as serde::ser::Error>::custom(error.to_string()))?;
        let mut unique = std::collections::HashSet::new();
        for intent in &intents {
            if intent.projection.session_id() != self.id() {
                return Err(<serde_json::Error as serde::ser::Error>::custom(
                    "compaction projection outbox intent has a foreign session id",
                ));
            }
            if !unique.insert(intent.projection.clone()) {
                return Err(<serde_json::Error as serde::ser::Error>::custom(
                    "compaction projection outbox contains a duplicate rewrite identity",
                ));
            }
            let backed = history.as_ref().is_some_and(|history| {
                history.commits().any(|commit| {
                    intent
                        .projection
                        .matches_transcript_rewrite(self.id(), commit)
                })
            });
            if !backed {
                return Err(<serde_json::Error as serde::ser::Error>::custom(format!(
                    "compaction projection outbox intent {} has no matching TranscriptRewriteCommit",
                    intent.projection.revision()
                )));
            }
        }
        Ok(intents)
    }

    /// Record one invisible staged-memory intent only after its exact
    /// TranscriptRewriteCommit is present in the session graph.
    pub fn add_compaction_projection_intent(
        &mut self,
        intent: crate::memory::CompactionProjectionIntent,
    ) -> Result<(), serde_json::Error> {
        if intent.projection.session_id() != self.id() {
            return Err(<serde_json::Error as serde::ser::Error>::custom(
                "compaction projection intent session does not match snapshot session",
            ));
        }
        let history = self
            .validated_transcript_history_state()
            .map_err(|error| <serde_json::Error as serde::ser::Error>::custom(error.to_string()))?
            .ok_or_else(|| {
                <serde_json::Error as serde::ser::Error>::custom(
                    "compaction projection intent requires transcript history state",
                )
            })?;
        let owns_commit = history.commits().any(|commit| {
            commit.parent_revision == intent.projection.parent_revision()
                && commit.revision == intent.projection.revision()
                && intent
                    .projection
                    .matches_transcript_rewrite(self.id(), commit)
        });
        if !owns_commit {
            return Err(<serde_json::Error as serde::ser::Error>::custom(
                "compaction projection intent is not backed by the session transcript graph",
            ));
        }
        let mut intents = self.validated_compaction_projection_intents()?;
        if let Some(existing) = intents
            .iter()
            .find(|existing| existing.projection == intent.projection)
        {
            if existing == &intent {
                return Ok(());
            }
            return Err(<serde_json::Error as serde::ser::Error>::custom(
                "compaction projection intent conflicts with an existing rewrite identity",
            ));
        }
        intents.push(intent);
        self.set_metadata_unchecked(
            crate::memory::SESSION_COMPACTION_PROJECTION_INTENTS_KEY,
            serde_json::to_value(intents)?,
        );
        Ok(())
    }

    /// Remove an intent after the runtime outbox has finalized its staged
    /// memory batch. Idempotent for repeated recovery finalization.
    pub fn complete_compaction_projection_intent(
        &mut self,
        projection: &crate::memory::CompactionProjectionId,
    ) -> Result<Option<crate::memory::CompactionProjectionIntent>, serde_json::Error> {
        let mut intents = self.compaction_projection_intents()?;
        let Some(position) = intents
            .iter()
            .position(|intent| &intent.projection == projection)
        else {
            return Ok(None);
        };
        let completed = intents.remove(position);
        if intents.is_empty() {
            self.remove_metadata_unchecked(
                crate::memory::SESSION_COMPACTION_PROJECTION_INTENTS_KEY,
            );
        } else {
            self.set_metadata_unchecked(
                crate::memory::SESSION_COMPACTION_PROJECTION_INTENTS_KEY,
                serde_json::to_value(intents)?,
            );
        }
        Ok(Some(completed))
    }

    /// Validate the retained transcript revision graph, when present.
    pub fn validate_transcript_history_state(&self) -> Result<(), TranscriptEditError> {
        if self.transcript_history_metadata_validation
            == TranscriptHistoryMetadataValidation::Validated
        {
            return Ok(());
        }
        if self.local_state.shared_state.get().is_some()
            || self
                .metadata
                .contains_key(SESSION_TRANSCRIPT_HISTORY_STATE_KEY)
        {
            return Err(TranscriptEditError::HistoryStateMalformed(
                "transcript-history graph has not crossed verified materialization or construction authority"
                    .to_string(),
            ));
        }
        Ok(())
    }

    /// Clear retained transcript revision metadata after a caller has
    /// materialized the desired message projection.
    pub fn clear_transcript_history_state(&mut self) {
        self.remove_metadata_unchecked(SESSION_TRANSCRIPT_HISTORY_STATE_KEY);
    }

    /// Adopt a durable head's non-transcript persisted state onto a recovery
    /// document whose transcript was rebuilt through the typed mutation seam.
    ///
    /// This is a mechanical document seam, not target-store write authority. A
    /// persistence implementation must still atomically validate its own
    /// observation and fencing preconditions before committing the resulting
    /// bytes.
    ///
    /// Exhaustive over the persisted envelope (`SessionSerde` and its
    /// borrowed encode view `SessionSerdeRef`):
    /// - `version`, `id`, `created_at` — identity fields the digest-verified
    ///   prefix relation already proved equal; untouched.
    /// - `messages` (and the inline transcript-history graph under
    ///   [`SESSION_TRANSCRIPT_HISTORY_STATE_KEY`]) — rebuilt by recovery
    ///   through the mutation seam; owned by the target.
    /// - the lifecycle terminal — merged through generated
    ///   `SessionDocumentMachineAuthority` because Archived is absorbing; it
    ///   never rides the generic metadata overwrite.
    /// - `updated_at`, `usage`, and EVERY other metadata key (compaction
    ///   projection intents, visibility state, deferred context, ...) — the
    ///   head's values are the newer durable truth and are adopted verbatim,
    ///   including deletions.
    ///
    /// Anyone adding a persisted field must classify it here: the head is read
    /// through an exhaustive `SessionSerdeRef` destructure with no `..` rest
    /// pattern, so an unclassified addition is a compile error at this
    /// adoption site rather than a field that silently reverts to the stale
    /// snapshot value on every recovery.
    pub fn adopt_recovered_head_state(&mut self, head: &Session) -> Result<(), String> {
        const RECOVERY_OWNED_KEYS: [&str; 3] = [
            SESSION_TRANSCRIPT_HISTORY_STATE_KEY,
            SESSION_TRANSCRIPT_REWRITE_PREFIX_AUTHORITY_KEY,
            SESSION_LIFECYCLE_TERMINAL_KEY,
        ];
        let recovered_archived = self
            .try_lifecycle_terminal()
            .map_err(|error| format!("recovered lifecycle-terminal is malformed: {error}"))?
            == Some(SessionLifecycleTerminal::Archived);
        let head_terminal = head
            .try_lifecycle_terminal()
            .map_err(|error| format!("durable-head lifecycle-terminal is malformed: {error}"))?;
        let head_archived = head_terminal == Some(SessionLifecycleTerminal::Archived);
        let mut lifecycle_authority = session_document::SessionDocumentMachineAuthority::new();
        let lifecycle_merge = lifecycle_authority
            .resolve_session_document_lifecycle_merge(
                session_document::SessionDocumentKey::new(self.id.to_string()),
                recovered_archived,
                head_archived,
            )
            .map_err(|error| {
                format!("session document authority rejected recovered lifecycle merge: {error}")
            })?
            .into_iter()
            .find_map(|effect| {
                match effect {
                session_document::SessionDocumentEffect::SessionDocumentLifecycleMergeResolved {
                    merge,
                } => Some(merge),
                _ => None,
            }
            })
            .ok_or_else(|| {
                "session document authority emitted no recovered lifecycle merge".to_string()
            })?;
        // The bindings below ARE the classification: identity-invariant and
        // recovery-owned fields are bound to `_`-prefixed names precisely
        // because reading them from the head would be wrong.
        let SessionSerdeRef {
            version: _identity_version,
            id: _identity_id,
            messages: _recovery_owned_messages,
            created_at: _identity_created_at,
            updated_at: head_updated_at,
            metadata: head_metadata,
            usage: head_usage,
            model_routing_control: head_model_routing_control,
        } = persisted_envelope_ref(head, None);
        self.usage = head_usage.clone();
        // The committed handoff log is durable-head truth, exactly like usage:
        // recovery adopts the head's records rather than retaining a local tail
        // that the durable head never acknowledged.
        *self.model_routing_control =
            model_routing_control::SessionModelRoutingControlHistory::from_records(
                head_model_routing_control.to_vec(),
            )
            .map_err(|error| {
                format!("durable-head model-routing control history is malformed: {error}")
            })?;
        // `head` was materialized from the exact authenticated metadata state
        // that owns these general values. Adopt that baseline together with
        // the values instead of diffing or re-hashing the complete map.
        self.adopt_head_canonical_metadata_baseline_from(head);
        self.metadata.retain(|key, _| {
            RECOVERY_OWNED_KEYS.contains(&key.as_str()) || head_metadata.contains_key(key)
        });
        for (key, value) in head_metadata {
            if RECOVERY_OWNED_KEYS.contains(&key.as_str()) {
                continue;
            }
            self.metadata.insert(key.clone(), value.clone());
        }
        match lifecycle_merge {
            session_document::SessionDocumentLifecycleMerge::CarryArchived => self
                .set_lifecycle_terminal(SessionLifecycleTerminal::Archived)
                .map_err(|error| {
                    format!("failed to realize absorbing Archived terminal: {error}")
                })?,
            session_document::SessionDocumentLifecycleMerge::CarryAuthority => {
                match head_terminal {
                    Some(terminal) => self.set_lifecycle_terminal(terminal).map_err(|error| {
                        format!("failed to realize durable-head lifecycle terminal: {error}")
                    })?,
                    None => {
                        self.remove_metadata_unchecked(SESSION_LIFECYCLE_TERMINAL_KEY);
                    }
                }
            }
        }
        // A recovered document is committed, and a committed body never
        // carries a run cursor: recovery closes the run it attributes. The
        // head's timestamp is restored below, so the removal stays
        // deterministic.
        self.remove_metadata_unchecked(SESSION_RUN_CURSOR_KEY);
        self.mark_content_mutated(*head_updated_at);
        Ok(())
    }

    /// Return the retained immutable body for a transcript revision.
    pub fn transcript_revision_body(
        &self,
        revision: &str,
    ) -> Result<Option<TranscriptRevisionBody>, serde_json::Error> {
        let Some(history) = self
            .validated_transcript_history_state()
            .map_err(|error| <serde_json::Error as serde::ser::Error>::custom(error.to_string()))?
        else {
            return Ok(None);
        };
        if !history.state().contains_revision(revision) {
            return Ok(None);
        }
        history
            .materialize_revision(revision)
            .map(Some)
            .map_err(|error| <serde_json::Error as serde::ser::Error>::custom(error.to_string()))
    }

    /// Return the ordered messages for a retained transcript revision.
    pub fn transcript_revision_messages(
        &self,
        revision: &str,
    ) -> Result<Option<Vec<Message>>, serde_json::Error> {
        Ok(self
            .transcript_revision_body(revision)?
            .map(|body| body.messages))
    }

    /// Materialize this session projection from a typed transcript history graph.
    pub fn apply_transcript_history_state(
        &mut self,
        mut state: TranscriptHistoryState,
    ) -> Result<(), TranscriptEditError> {
        state.compact_mechanical_revision_bodies()?;
        self.apply_proved_transcript_history_state(state)
    }

    /// Materialize this session from a proof-bearing transcript-history
    /// projection without re-validating every retained body.
    ///
    /// The capability can only be minted by a full validator or by
    /// proof-preserving graph transformations such as
    /// [`ValidatedTranscriptHistory::project_at_revision`]. This keeps the
    /// write seam fail-closed while letting a rewrite-chain persistence walk
    /// project each already-proved prefix without turning `N` commits into
    /// `N` full-graph verification passes.
    pub fn apply_validated_transcript_history_state(
        &mut self,
        validated: ValidatedTranscriptHistory,
    ) -> Result<(), TranscriptEditError> {
        let mut state = validated.into_state();
        // The graph is already proved, so pruning is the construction-safe
        // half only. Calling `compact_mechanical_revision_bodies()` here
        // would discard the capability and re-run FullVerify.
        state.prune_mechanical_revision_bodies();
        self.apply_proved_transcript_history_state(state)
    }

    /// Install a proof-bearing AUDITED graph while preserving an extending
    /// live transcript.
    ///
    /// Replay consumers reconstruct rewrite history independently from the
    /// current strand tail. Replacing `messages` with the audited endpoint
    /// would discard that tail; manufacturing a mechanical graph head would
    /// copy it into retained history. This seam does neither. It canonicalizes
    /// the proved graph to its latest audited endpoint, proves that endpoint is
    /// the exact live revision or a content-addressed live prefix, and installs
    /// only the graph metadata.
    pub fn install_validated_audited_transcript_history_preserving_live(
        &mut self,
        validated: ValidatedTranscriptHistory,
    ) -> Result<(), TranscriptEditError> {
        let mut state = validated.into_state();
        state.canonicalize_to_latest_audited_head();
        let live_revision = self
            .transcript_content_digest()
            .map_err(|error| TranscriptEditError::HistoryStateMalformed(error.to_string()))?;
        if !self.live_transcript_extends_history_head(&state, &live_revision)? {
            return Err(TranscriptEditError::HistoryStateMalformed(format!(
                "audited transcript head {} is not a prefix ancestor of live revision {live_revision}",
                state.head()
            )));
        }
        // Installing a store- or audit-proved graph is materialization of
        // authority that already belongs to this transcript, not a new domain
        // mutation. The rewrite mutation seams advance `updated_at` after
        // changing content; this projection-only seam must remain neutral.
        self.install_validated_transcript_history_state(state)
            .map_err(|error| TranscriptEditError::HistoryStateMalformed(error.to_string()))
    }

    /// Clone the persisted envelope around a proof-bearing transcript
    /// projection without cloning the source graph's metadata value.
    ///
    /// `Session::clone()` is cheap for live messages but deep-clones every
    /// metadata value. Once transcript history is present, that includes the
    /// complete retained graph, so a rewrite-chain walk that immediately
    /// replaces the graph still copied all retained bodies once per commit.
    /// This constructor copies every other persisted field exactly, omits only
    /// the graph the sealed projection replaces, and then installs that
    /// projection through the proof-preserving apply seam.
    pub fn with_validated_transcript_history_projection(
        &self,
        validated: ValidatedTranscriptHistory,
    ) -> Result<Self, TranscriptEditError> {
        let mut projected = self.clone_persisted_envelope_without_transcript_history();
        projected.apply_validated_transcript_history_state(validated)?;
        Ok(projected)
    }

    /// Clone the persisted envelope at the exact parent of one proved rewrite
    /// occurrence.
    ///
    /// Cross-store reconciliation may observe a durable strand that predates
    /// ordinary appends included in a later committed rewrite parent. The
    /// parent must land before the typed rewrite door can adopt that
    /// occurrence. This projection derives the exact parent body and preceding
    /// graph prefix from the Session's already-validated graph, without
    /// inventing timestamps or re-running the rewrite.
    pub fn with_validated_transcript_rewrite_parent_projection(
        &self,
        validated: &ValidatedTranscriptHistory,
        commit: &TranscriptRewriteCommit,
    ) -> Result<Self, TranscriptEditError> {
        let carried = self.validated_transcript_history_state()?.ok_or_else(|| {
            TranscriptEditError::HistoryStateMalformed(
                "session carries no transcript graph for parent projection".to_string(),
            )
        })?;
        if !carried.shares_exact_state_with(validated) {
            return Err(TranscriptEditError::HistoryStateMalformed(
                "parent projection proof does not belong to this Session".to_string(),
            ));
        }
        let commit_index = commit
            .rewrite_generation
            .checked_sub(1)
            .and_then(|index| usize::try_from(index).ok())
            .ok_or_else(|| {
                TranscriptEditError::HistoryStateMalformed(format!(
                    "rewrite occurrence generation {} cannot address this graph",
                    commit.rewrite_generation
                ))
            })?;
        let bound = validated.state().commit(commit_index).ok_or_else(|| {
            TranscriptEditError::HistoryStateMalformed(format!(
                "rewrite occurrence generation {} is outside the proved graph",
                commit.rewrite_generation
            ))
        })?;
        if bound != commit {
            return Err(TranscriptEditError::HistoryStateMalformed(format!(
                "rewrite occurrence generation {} does not match the proved graph commit",
                commit.rewrite_generation
            )));
        }

        let parent_body = validated.materialize_rewrite_parent(commit)?;
        let mut projected = self.clone_persisted_envelope_without_transcript_history();
        if commit_index != 0 {
            let previous_commit = validated.state().commit(commit_index - 1).ok_or_else(|| {
                TranscriptEditError::HistoryStateMalformed(
                    "rewrite parent projection lost its preceding occurrence".to_string(),
                )
            })?;
            projected.apply_validated_transcript_history_state(
                validated.project_at_rewrite_commit(previous_commit)?,
            )?;
        }
        let realtime_rebase = projected.prepare_realtime_transcript_rebase_after_rewrite(
            &parent_body.messages,
            RealtimeTranscriptSnapshotReasonV1::RecoveryRebase,
        )?;
        projected
            .realtime_transcript
            .apply_prepared_rebase(realtime_rebase);
        projected.messages.replace(parent_body.messages);
        projected.mark_content_mutated(parent_body.created_at);
        let projected_revision = projected
            .transcript_content_digest()
            .map_err(|error| TranscriptEditError::HistoryStateMalformed(error.to_string()))?;
        if projected_revision != commit.parent_revision {
            return Err(TranscriptEditError::HistoryStateMalformed(format!(
                "proved parent projection digest {projected_revision} differs from commit parent {}",
                commit.parent_revision
            )));
        }
        Ok(projected)
    }

    fn clone_persisted_envelope_without_transcript_history(&self) -> Self {
        let metadata = self
            .metadata
            .iter()
            .filter(|(key, _)| key.as_str() != SESSION_TRANSCRIPT_HISTORY_STATE_KEY)
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        Self {
            version: self.version,
            id: self.id.clone(),
            messages: self.messages.clone(),
            created_at: self.created_at,
            updated_at: self.updated_at,
            metadata,
            realtime_transcript: self.realtime_transcript.clone(),
            local_state: Box::default(),
            transcript_history_metadata_validation: TranscriptHistoryMetadataValidation::Validated,
            usage: self.usage.clone(),
            model_routing_control: self.model_routing_control.clone(),
        }
    }

    fn apply_proved_transcript_history_state(
        &mut self,
        state: TranscriptHistoryState,
    ) -> Result<(), TranscriptEditError> {
        let head_body = state.materialize_revision(state.head())?;
        let realtime_rebase = self.prepare_realtime_transcript_rebase_after_rewrite(
            &head_body.messages,
            RealtimeTranscriptSnapshotReasonV1::RecoveryRebase,
        )?;
        let mut updated_at = head_body.created_at;
        for commit in state.commits() {
            if commit.committed_at > updated_at {
                updated_at = commit.committed_at;
            }
        }
        self.install_validated_transcript_history_state(state)
            .map_err(|err| TranscriptEditError::HistoryStateMalformed(err.to_string()))?;
        self.realtime_transcript
            .apply_prepared_rebase(realtime_rebase);
        // SEAM 7 (non-append): the projection adopts a graph head body.
        self.messages.replace(head_body.messages);
        self.mark_content_mutated(updated_at);
        Ok(())
    }

    /// Current LIVE transcript revision.
    ///
    /// The retained graph's `head` is the latest audited rewrite endpoint and
    /// may be a prefix ancestor after ordinary appends. Live identity always
    /// comes from the message buffer and its incremental digest accumulator.
    pub fn transcript_revision(&self) -> Result<String, serde_json::Error> {
        self.transcript_content_digest()
    }

    /// Mint canonical live context authority from this exact Session clone.
    /// The execution owner retains this same clone for executor custody.
    pub fn canonical_context_revision(
        &self,
    ) -> Result<crate::CanonicalContextRevision, serde_json::Error> {
        self.transcript_revision()
            .map(crate::CanonicalContextRevision::from_transcript_revision)
    }

    /// Mint the live context revision of the first `count` live messages: the
    /// same digest a committed head carried when exactly those rows were its
    /// whole transcript. Fails closed past the end like
    /// [`Self::transcript_prefix_digest`].
    pub fn canonical_context_prefix_revision(
        &self,
        count: usize,
    ) -> Result<crate::CanonicalContextRevision, serde_json::Error> {
        self.transcript_prefix_digest(count)
            .map(crate::CanonicalContextRevision::from_transcript_revision)
    }

    /// Monotonic durable generation for same-session transcript rewrites.
    /// Ordinary message appends advance the content revision but do not change
    /// this value, allowing live config refresh after normal turns while still
    /// forcing reopen after a rewrite.
    pub fn transcript_rewrite_generation(&self) -> Result<u64, serde_json::Error> {
        Ok(self
            .transcript_history_state_shared()?
            .and_then(|state| state.last_commit().map(|commit| commit.rewrite_generation))
            .unwrap_or(0))
    }

    /// Commit a same-session transcript rewrite and advance the transcript head.
    ///
    /// The replacement rows are caller-authored content, so every
    /// `assistant_message_id` they carry is cleared. To put a revision this
    /// session retains back in place with its occurrence ids, use
    /// [`Self::retained_transcript_revision_rows`] and
    /// [`Self::commit_transcript_revision_restore`].
    pub fn commit_transcript_rewrite(
        &mut self,
        selection: TranscriptRewriteSelection,
        replacement: Vec<Message>,
        reason: TranscriptRewriteReason,
        actor: Option<String>,
        expected_parent_revision: Option<String>,
    ) -> Result<TranscriptRewriteCommit, TranscriptEditError> {
        self.commit_transcript_rewrite_with_provenance(
            selection,
            replacement,
            reason,
            actor,
            expected_parent_revision,
            RewriteReplacementProvenance::CallerAuthored,
        )
    }

    /// Read the rows of a transcript revision this session retains, to
    /// restore it with [`Self::commit_transcript_revision_restore`].
    ///
    /// The current revision resolves to the live transcript (restoring it
    /// surfaces [`TranscriptEditError::NoOpRewrite`]); any other revision must
    /// be retained by this session's revision graph. Returns `None` when the
    /// session retains no body for `revision`.
    pub fn retained_transcript_revision_rows(
        &self,
        revision: &str,
    ) -> Result<Option<RetainedTranscriptRevisionRows>, TranscriptEditError> {
        let head = self
            .transcript_revision()
            .map_err(|err| TranscriptEditError::HistoryStateMalformed(err.to_string()))?;
        let messages = if revision == head {
            self.messages.to_vec()
        } else {
            let Some(history) = self.validated_transcript_history_state()? else {
                return Ok(None);
            };
            // A retired revision is known but no longer restorable: refuse
            // naming the oldest retained revision instead of "not retained".
            if history.state().is_retired_revision(revision) {
                return Err(history.state().retired_revision_refusal(revision));
            }
            if !history.state().contains_revision(revision) {
                return Ok(None);
            }
            history.materialize_revision(revision)?.messages
        };
        Ok(Some(RetainedTranscriptRevisionRows {
            session_id: self.id.clone(),
            revision: revision.to_string(),
            messages,
        }))
    }

    /// This session with every image it holds inline rewritten to a blob
    /// reference, in its live rows and in every body its transcript graph
    /// retains, together with the payloads a blob store must hold before the
    /// result is persisted; `None` when it holds no inline image.
    ///
    /// Each image becomes a reference named by [`crate::content_blob_id`] of
    /// its media type and data, which is the form transcript digests already
    /// canonicalize an inline image to. The transcript revision, every
    /// rewrite commit and the rewrite prefix are therefore unchanged; the row
    /// lineage and graph prefix the bodies' bytes bind are re-derived, and
    /// the result is decoded as a persisted WholeBlob document, so it passes
    /// the same validation. Pure and deterministic: no blob is written.
    /// Inline video has no blob form and stays as row content.
    pub fn with_inline_images_externalized(
        &self,
    ) -> Result<Option<InlineImageExternalization>, TranscriptEditError> {
        let malformed = |error: &dyn std::fmt::Display| {
            TranscriptEditError::HistoryStateMalformed(error.to_string())
        };
        let mut collector = crate::image_content::InlineImageCollector::default();
        let history = match self
            .transcript_history_state()
            .map_err(|error| malformed(&error))?
        {
            Some(state) => {
                state.with_bodies_rewritten(&mut |message| collector.externalize(message))?
            }
            None => None,
        };
        let mut messages = self.messages().to_vec();
        let mut live_changed = false;
        for message in &mut messages {
            live_changed |= collector.externalize(message);
        }
        if history.is_none() && !live_changed {
            return Ok(None);
        }
        let mut document = serde_json::to_value(self).map_err(|error| malformed(&error))?;
        let fields = document.as_object_mut().ok_or_else(|| {
            TranscriptEditError::HistoryStateMalformed(
                "a WholeBlob session document is not an object".to_string(),
            )
        })?;
        fields.insert(
            "messages".to_string(),
            serde_json::to_value(&messages).map_err(|error| malformed(&error))?,
        );
        if let Some(history) = history {
            let metadata = fields
                .get_mut("metadata")
                .and_then(serde_json::Value::as_object_mut)
                .ok_or_else(|| {
                    TranscriptEditError::HistoryStateMalformed(
                        "a WholeBlob session document with a transcript graph has no metadata"
                            .to_string(),
                    )
                })?;
            metadata.insert(
                SESSION_TRANSCRIPT_HISTORY_STATE_KEY.to_string(),
                serde_json::to_value(&history).map_err(|error| malformed(&error))?,
            );
        }
        let bytes = serde_json::to_vec(&document).map_err(|error| malformed(&error))?;
        let session = Self::decode_whole_blob_document(&bytes)
            .map_err(|error| malformed(&error))?
            .into_session();
        let revision = |session: &Self| {
            session
                .transcript_revision()
                .map_err(|error| malformed(&error))
        };
        if revision(&session)? != revision(self)? {
            return Err(TranscriptEditError::HistoryStateMalformed(
                "externalizing inline images changed the transcript revision".to_string(),
            ));
        }
        Ok(Some(InlineImageExternalization {
            session,
            payloads: collector.into_payloads(),
        }))
    }

    /// Restore a revision this session retains as its whole live transcript.
    ///
    /// This is a full-range rewrite with the same validation, audit commit and
    /// realtime handling as [`Self::commit_transcript_rewrite`], except that
    /// the rows are not caller-authored: core read them from this session's
    /// own retained history, so each restored assistant row is the occurrence
    /// that was committed and keeps its `assistant_message_id` verbatim. Rows
    /// read from another session are refused.
    pub fn commit_transcript_revision_restore(
        &mut self,
        rows: RetainedTranscriptRevisionRows,
        reason: TranscriptRewriteReason,
        actor: Option<String>,
        expected_parent_revision: Option<String>,
    ) -> Result<TranscriptRewriteCommit, TranscriptEditError> {
        let RetainedTranscriptRevisionRows {
            session_id,
            revision,
            messages,
        } = rows;
        if session_id != self.id {
            return Err(TranscriptEditError::InvalidTranscriptShape(format!(
                "transcript revision {revision} was read from session {session_id}, not {}",
                self.id
            )));
        }
        let selection = TranscriptRewriteSelection::MessageRange {
            start: 0,
            end: self.messages.len(),
        };
        self.commit_transcript_rewrite_with_provenance(
            selection,
            messages,
            reason,
            actor,
            expected_parent_revision,
            RewriteReplacementProvenance::RetainedRevision,
        )
    }

    fn commit_transcript_rewrite_with_provenance(
        &mut self,
        selection: TranscriptRewriteSelection,
        mut replacement: Vec<Message>,
        reason: TranscriptRewriteReason,
        actor: Option<String>,
        expected_parent_revision: Option<String>,
        provenance: RewriteReplacementProvenance,
    ) -> Result<TranscriptRewriteCommit, TranscriptEditError> {
        let selection = selection.into_current_edit_semantic();
        if selection.semantic() == TranscriptRewriteSemantic::Compaction {
            return Err(TranscriptEditError::InvalidTranscriptShape(
                "typed compaction rewrites require a core-validated compaction witness".to_string(),
            ));
        }
        for message in &mut replacement {
            match message {
                Message::User(user) => {
                    user.identity.realtime_origin = None;
                    // Turn-input authorship is stamped at admission from the
                    // turn's work attribution; a caller cannot author it.
                    if provenance == RewriteReplacementProvenance::CallerAuthored {
                        user.identity.turn_input = None;
                    }
                }
                Message::BlockAssistant(assistant) => {
                    assistant.identity.realtime_origin = None;
                    match provenance {
                        // A caller-authored row is new content, not the
                        // occurrence that streamed: the replaced id stays
                        // readable only in the parent revision and is never
                        // re-attached here. Its turn-input authorship is
                        // session-owned provenance like the realtime origin,
                        // so a caller rewrite cannot claim runtime-authored
                        // input either.
                        RewriteReplacementProvenance::CallerAuthored => {
                            assistant.assistant_message_id = None;
                            assistant.identity.turn_input = None;
                        }
                        // A row core read from this session's retained
                        // history is the committed occurrence itself.
                        RewriteReplacementProvenance::RetainedRevision => {}
                    }
                }
                Message::SystemNotice(notice) => notice.runtime_origin = None,
                _ => {}
            }
        }
        self.validate_generic_rewrite_prompt_versions(&replacement)?;
        self.commit_transcript_rewrite_authorized(
            selection,
            replacement,
            reason,
            actor,
            expected_parent_revision,
        )
    }

    /// Prove that a generic rewrite only reuses versioned System rows already
    /// owned by this session lineage.
    ///
    /// Prompt-version identities are minted exclusively by the keyed prompt
    /// update operation. Generic rewrites may retain, move, or restore an exact
    /// current/historical row, but they must not author a new identity or
    /// change the content/timestamp carried by an existing identity.
    fn validate_generic_rewrite_prompt_versions(
        &self,
        replacement: &[Message],
    ) -> Result<(), TranscriptEditError> {
        let unknown_versioned = replacement
            .iter()
            .filter(|message| {
                matches!(
                    message,
                    Message::System(system) if system.prompt_version.is_some()
                )
            })
            .filter(|message| !self.messages().iter().any(|current| current == *message))
            .collect::<Vec<_>>();
        if unknown_versioned.is_empty() {
            return Ok(());
        }

        let historical_bodies = self
            .validated_transcript_history_state()?
            .map(|history| history.materialize_revision_bodies())
            .transpose()?
            .unwrap_or_default();
        for message in unknown_versioned {
            if historical_bodies
                .iter()
                .any(|body| body.messages.iter().any(|historical| historical == message))
            {
                continue;
            }
            let Some(identity) = (match message {
                Message::System(system) => system.prompt_version.as_ref(),
                _ => None,
            }) else {
                continue;
            };
            return Err(TranscriptEditError::InvalidTranscriptShape(format!(
                "generic transcript rewrite cannot mint or alter system prompt key '{}' version {}; use the explicit keyed prompt-update operation",
                identity.key,
                identity.version.get(),
            )));
        }
        Ok(())
    }

    /// Commit a host transcript edit: a generic rewrite, a revision restore
    /// or a keyed system-prompt update. The edited transcript is not the one
    /// the compaction cadence's input count counted or its context refusal
    /// was recorded on, so the commit drops both; a compaction commits
    /// through [`Self::commit_transcript_rewrite_bound`] and its agent
    /// handles them.
    fn commit_transcript_rewrite_authorized(
        &mut self,
        selection: TranscriptRewriteSelection,
        replacement: Vec<Message>,
        reason: TranscriptRewriteReason,
        actor: Option<String>,
        expected_parent_revision: Option<String>,
    ) -> Result<TranscriptRewriteCommit, TranscriptEditError> {
        let commit = self.commit_transcript_rewrite_bound(
            selection,
            replacement,
            reason,
            actor,
            expected_parent_revision,
            RewriteCommitGuard::Generic,
        )?;
        if let Some(cadence) = Self::compaction_cadence_without_transcript_facts(&self.metadata) {
            self.set_metadata_unchecked(crate::compact::SESSION_COMPACTION_CADENCE_KEY, cadence);
        }
        Ok(commit)
    }

    /// [`Self::commit_transcript_rewrite_authorized`] under `guard`. The
    /// compaction authority passes its minted revision
    /// ([`RewriteCommitGuard::Compaction`]), so the rebuilt side of the token
    /// binds against the one digest this commit computes anyway instead of a
    /// second whole-document hash at the authorization seam; a mismatch fails
    /// closed before any state is touched. A system-row prune passes the
    /// activation bodies the session-document authority authorized it to
    /// retire ([`RewriteCommitGuard::Retiring`]).
    fn commit_transcript_rewrite_bound(
        &mut self,
        selection: TranscriptRewriteSelection,
        replacement: Vec<Message>,
        reason: TranscriptRewriteReason,
        actor: Option<String>,
        expected_parent_revision: Option<String>,
        guard: RewriteCommitGuard<'_>,
    ) -> Result<TranscriptRewriteCommit, TranscriptEditError> {
        let parent_revision = self
            .transcript_revision()
            .map_err(|err| TranscriptEditError::HistoryStateMalformed(err.to_string()))?;
        if let Some(expected) = expected_parent_revision
            && expected != parent_revision
        {
            return Err(TranscriptEditError::RevisionConflict {
                expected,
                actual: parent_revision,
            });
        }

        let (start, end) = selection.bounds();
        let message_count = self.messages.len();
        if start > end || end > message_count {
            return Err(TranscriptEditError::InvalidRewriteRange {
                start,
                end,
                message_count,
            });
        }

        let replacement_len = replacement.len();
        let mut rewritten = Vec::with_capacity(
            start
                .saturating_add(replacement_len)
                .saturating_add(message_count.saturating_sub(end)),
        );
        rewritten.extend_from_slice(&self.messages[..start]);
        rewritten.extend(replacement.iter().cloned());
        rewritten.extend_from_slice(&self.messages[end..]);
        validate_transcript_tool_result_shape(&rewritten)?;
        crate::types::validate_system_prompt_version_order(&rewritten)
            .map_err(TranscriptEditError::InvalidTranscriptShape)?;
        validate_instruction_activation_messages(&rewritten)
            .map_err(TranscriptEditError::InvalidTranscriptShape)?;
        // Whether this rewrite moves an instruction activation row to
        // another offset. Releases before activation places compare
        // activation rows at their offsets, so they refuse the record of such
        // a rewrite: its document is written at envelope 5 (below).
        let mut shifts_activation_offsets = false;
        let expected_revision = match guard {
            RewriteCommitGuard::Compaction { expected_revision } => Some(expected_revision),
            RewriteCommitGuard::Generic | RewriteCommitGuard::Retiring(_) => None,
        };
        if expected_revision.is_none() {
            // Instruction activation rows are compared by place: the same
            // rows, byte for byte, in the same order, each with the same
            // conversation rows before it, whatever their offsets. A rewrite
            // may add, remove or reorder ordinary System rows around one (a
            // keyed prompt update inserts a later version before it), but
            // cannot mint, alter, move, erase or restore one across
            // conversational content. A system-row prune's rows are compared
            // with the source as its authorized retirement leaves it, so it
            // may retire exactly the bodies the session-document authority
            // authorized, and nothing else.
            let retired_parent = match guard {
                RewriteCommitGuard::Retiring(retirement) => {
                    Some(retirement.applied_to(self.messages()))
                }
                RewriteCommitGuard::Generic | RewriteCommitGuard::Compaction { .. } => None,
            };
            let parent = retired_parent.as_deref().unwrap_or(self.messages());
            if instruction_activation_places(parent) != instruction_activation_places(&rewritten) {
                return Err(TranscriptEditError::InvalidTranscriptShape(
                    "same-session transcript rewrite cannot mint, alter, move, erase, or restore instruction activation boundaries"
                        .to_string(),
                ));
            }
            shifts_activation_offsets = instruction_activation_offsets(self.messages())
                != instruction_activation_offsets(&rewritten);
            // Only a run start appends an operator-instruction entry row, and
            // only the validated compaction fold takes entry rows out and
            // inserts a snapshot. Entry rows are compared by identity and by
            // their place among the conversation rows and the System rows of
            // their gap, not by offset: a keyed prompt update adopts a row in
            // place and inserts its later version before them.
            if operator_instructions::operator_instruction_entry_places(self.messages())
                != operator_instructions::operator_instruction_entry_places(&rewritten)
            {
                return Err(TranscriptEditError::InvalidTranscriptShape(
                    "same-session transcript rewrite cannot mint, alter, move, erase, or restore operator instruction entries"
                        .to_string(),
                ));
            }
        }
        // A commit that moves an activation row to another offset, or that
        // retires a body (a retiring prune), records the envelope-5 marker
        // once it is installed: the stored instruction state is read now,
        // so a state that does not read refuses the commit before anything
        // changes, and the recording after it cannot fail.
        let records_envelope_marker = shifts_activation_offsets
            || matches!(
                guard,
                RewriteCommitGuard::Retiring(retirement) if retirement.retired_bodies() > 0
            );
        if records_envelope_marker {
            self.instruction_target_state()
                .map_err(|error| TranscriptEditError::HistoryStateMalformed(error.to_string()))?;
        }
        // One required hash of the genuinely new content, computed FIRST so
        // the whole-span digests below reuse it instead of re-hashing the
        // same bytes. The reuse conditions are slice-identity arithmetic,
        // never rewrite semantics: a partial-span edit keeps paying O(span).
        let revision = transcript_messages_digest(&rewritten)
            .map_err(|err| TranscriptEditError::HistoryStateMalformed(err.to_string()))?;
        if let Some(expected) = expected_revision
            && expected != revision
        {
            return Err(TranscriptEditError::InvalidTranscriptShape(
                "validated compaction witness does not authorize this exact transcript rebuild"
                    .to_string(),
            ));
        }
        if revision == parent_revision {
            return Err(TranscriptEditError::NoOpRewrite { revision });
        }
        let original_span_digest = if start == 0 && end == message_count {
            // The span IS the whole live transcript; the accumulator serves
            // its digest in O(delta), byte-identical to the free function.
            self.transcript_content_digest()
                .map_err(|err| TranscriptEditError::HistoryStateMalformed(err.to_string()))?
        } else {
            transcript_messages_digest(&self.messages[start..end])
                .map_err(|err| TranscriptEditError::HistoryStateMalformed(err.to_string()))?
        };
        let replacement_digest = if start == 0 && start + replacement_len == rewritten.len() {
            // The replacement span IS the whole rewritten transcript.
            revision.clone()
        } else {
            transcript_messages_digest(&rewritten[start..start + replacement_len])
                .map_err(|err| TranscriptEditError::HistoryStateMalformed(err.to_string()))?
        };
        let realtime_rebase = self.prepare_realtime_transcript_rebase_after_rewrite(
            &rewritten,
            RealtimeTranscriptSnapshotReasonV1::TranscriptRewrite,
        )?;
        let prior_history = self.validated_transcript_history_state()?;
        let rewrite_generation = prior_history
            .as_ref()
            .and_then(|history| history.last_commit())
            .map_or(Some(1), |commit| commit.rewrite_generation.checked_add(1))
            .ok_or_else(|| {
                TranscriptEditError::HistoryStateMalformed(
                    "transcript rewrite generation exhausted u64".to_string(),
                )
            })?;
        let committed_at = SystemTime::now();
        let commit = TranscriptRewriteCommit {
            rewrite_generation,
            parent_revision,
            revision,
            selection,
            original_span_digest,
            replacement_digest,
            messages_before: message_count,
            messages_after: rewritten.len(),
            reason,
            actor,
            committed_at,
        };
        let commit = self.finish_compact_transcript_rewrite(
            prior_history,
            commit,
            replacement,
            rewritten,
            realtime_rebase,
        )?;
        if shifts_activation_offsets {
            // The graph now retains a record that moved an activation row
            // to another offset: the document carries a fact only envelope 5
            // reads ([`Self::carries_operator_instruction_facts`]). The
            // stored state was read before the commit, so this records the
            // marker or keeps the state already recorded.
            self.record_unowned_instruction_state()
                .map_err(|error| TranscriptEditError::HistoryStateMalformed(error.to_string()))?;
        }
        Ok(commit)
    }

    fn finish_compact_transcript_rewrite(
        &mut self,
        prior_history: Option<ValidatedTranscriptHistory>,
        commit: TranscriptRewriteCommit,
        replacement: Vec<Message>,
        rewritten: Vec<Message>,
        realtime_rebase: PreparedRealtimeTranscriptRebase,
    ) -> Result<TranscriptRewriteCommit, TranscriptEditError> {
        let parent_row_prefix = self
            .exact_message_row_prefix_at(u64::try_from(self.messages.len()).map_err(|_| {
                TranscriptEditError::HistoryStateMalformed(
                    "live transcript row count exceeds u64".to_string(),
                )
            })?)
            .ok_or_else(|| {
                TranscriptEditError::HistoryStateMalformed(
                    "live transcript has no exact row-lineage authority".to_string(),
                )
            })?;
        let (start, end) = commit.selection.bounds();
        let serialized_replacement = replacement
            .iter()
            .map(serde_json::to_vec)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| TranscriptEditError::HistoryStateMalformed(error.to_string()))?;
        let start = u64::try_from(start).map_err(|_| {
            TranscriptEditError::HistoryStateMalformed(
                "rewrite start exceeds durable row coordinates".to_string(),
            )
        })?;
        let end = u64::try_from(end).map_err(|_| {
            TranscriptEditError::HistoryStateMalformed(
                "rewrite end exceeds durable row coordinates".to_string(),
            )
        })?;
        let result_row_prefix = parent_row_prefix
            .replace_serialized_range(start, end, &serialized_replacement)
            .map_err(|error| TranscriptEditError::HistoryStateMalformed(error.to_string()))?;
        let result_witness = TranscriptEndpointWitness::from_messages_with_row_prefix(
            &rewritten,
            result_row_prefix.clone(),
        )
        .map_err(|error| TranscriptEditError::HistoryStateMalformed(error.to_string()))?;

        let state = match prior_history {
            None => {
                let parent = TranscriptRevisionBody {
                    revision: commit.parent_revision.clone(),
                    parent_revision: None,
                    messages: self.messages.to_vec(),
                    created_at: self.updated_at,
                };
                TranscriptHistoryState::from_authorized_first_rewrite(
                    parent,
                    parent_row_prefix,
                    &commit.revision,
                    &rewritten,
                    commit.committed_at,
                    result_row_prefix.clone(),
                    replacement,
                    commit.clone(),
                )?
            }
            Some(history) => {
                let mut state = history.state().clone();
                let endpoint = state.final_endpoint_witness().ok_or_else(|| {
                    TranscriptEditError::HistoryStateMalformed(
                        "compact transcript graph has no final endpoint witness".to_string(),
                    )
                })?;
                if self.messages.len() < endpoint.message_count() {
                    return Err(TranscriptEditError::HistoryStateMalformed(
                        "live rewrite parent is shorter than the audited endpoint".to_string(),
                    ));
                }
                let appended = self.messages[endpoint.message_count()..].to_vec();
                let serialized_appended = appended
                    .iter()
                    .map(serde_json::to_vec)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| {
                        TranscriptEditError::HistoryStateMalformed(error.to_string())
                    })?;
                let exact_append_prefix = endpoint
                    .row_prefix()
                    .extend_serialized_rows(&serialized_appended)
                    .map_err(|error| {
                        TranscriptEditError::HistoryStateMalformed(error.to_string())
                    })?;
                let parent_advance = if exact_append_prefix == parent_row_prefix {
                    TranscriptParentAdvance::ExactAppend { appended }
                } else if self
                    .transcript_prefix_digest(endpoint.message_count())
                    .map_err(|error| {
                        TranscriptEditError::HistoryStateMalformed(error.to_string())
                    })?
                    == state.head()
                {
                    TranscriptParentAdvance::ContentAddressedAppend { appended }
                } else {
                    return Err(TranscriptEditError::HistoryStateMalformed(
                        "live rewrite parent is not an exact audited append".to_string(),
                    ));
                };
                let messages_before_base = endpoint.message_count();
                state.append_authorized_rewrite(
                    commit.clone(),
                    messages_before_base,
                    parent_advance,
                    parent_row_prefix,
                    replacement,
                    result_witness,
                    self.updated_at,
                    commit.committed_at,
                )?;
                state
            }
        };
        self.install_validated_transcript_history_state(state)
            .map_err(|error| TranscriptEditError::HistoryStateMalformed(error.to_string()))?;
        self.realtime_transcript
            .apply_prepared_rebase(realtime_rebase);
        self.messages.replace(rewritten);
        // Every successful rewrite changes provider-visible transcript bytes
        // or their durable boundary mapping. A prior provider-authored cache
        // proof therefore cannot survive rewrite, restore, or compaction.
        self.invalidate_authored_cache_breakpoints();
        self.mark_content_mutated(commit.committed_at);
        if !self.install_exact_message_row_prefix(result_row_prefix) {
            return Err(TranscriptEditError::HistoryStateMalformed(
                "failed to install rewrite result row-lineage authority".to_string(),
            ));
        }
        Ok(commit)
    }

    /// Store typed mob operator authority inside canonical build-state metadata.
    ///
    /// Store the mob operator authority projection inside build-state metadata.
    ///
    /// The projection is durable compatibility data only: serialization drops
    /// the generated authority seal, so behavior must re-enter generated
    /// authority before using restored facts.
    pub fn set_mob_tool_authority_context(
        &mut self,
        authority_context: Option<MobToolAuthorityContext>,
    ) -> Result<(), serde_json::Error> {
        if let Some(authority_context) = authority_context.as_ref()
            && !authority_context.is_generated_authority_context()
        {
            return Err(<serde_json::Error as serde::de::Error>::custom(
                "mob authority context was not minted by generated authority",
            ));
        }
        let mut build_state = self.build_state().ok_or_else(|| {
            <serde_json::Error as serde::de::Error>::custom(format!(
                "session {} is missing session build state",
                self.id
            ))
        })?;
        build_state.mob_tool_authority_context = authority_context;
        self.set_build_state(build_state)
    }

    /// Apply one change to the session's recorded MCP attachment intents in
    /// its durable build state.
    pub fn apply_mcp_attachment_intent_mutation(
        &mut self,
        mutation: crate::mcp_session_intent::McpAttachmentIntentMutation,
    ) -> Result<crate::mcp_session_intent::McpAttachmentIntentRecorded, String> {
        let mut build_state = self
            .build_state()
            .ok_or_else(|| format!("session {} is missing session build state", self.id))?;
        let recorded = crate::mcp_session_intent::apply_mcp_attachment_intent_mutation(
            &mut build_state.mcp_attachment_intents,
            &mut build_state.mcp_attachment_intent_revision,
            mutation,
        )
        .map_err(|error| error.to_string())?;
        if recorded.changed {
            self.set_build_state(build_state)
                .map_err(|error| error.to_string())?;
        }
        Ok(recorded)
    }

    /// Load the in-memory generated mob operator authority, if still present.
    ///
    /// Stored/deserialized contexts deliberately fail this check and are not
    /// returned as behavior authority.
    pub fn mob_tool_authority_context(&self) -> Option<MobToolAuthorityContext> {
        self.build_state()
            .and_then(|state| state.mob_tool_authority_context)
            .filter(MobToolAuthorityContext::is_generated_authority_context)
    }

    /// The committed model-routing control history.
    ///
    /// Read-only by design: appends go through
    /// [`Self::append_model_routing_control_record`] so the log's
    /// well-formedness rules cannot be bypassed.
    #[must_use]
    pub fn model_routing_control(
        &self,
    ) -> &model_routing_control::SessionModelRoutingControlHistory {
        &self.model_routing_control
    }

    /// Append one committed model-routing control record.
    ///
    /// The append is idempotent for an exactly-equal record and refuses,
    /// typed, anything that would make the committed log ambiguous.
    pub fn append_model_routing_control_record(
        &mut self,
        record: model_routing_control::SessionModelRoutingControlRecord,
    ) -> Result<
        model_routing_control::ModelRoutingControlAppendOutcome,
        model_routing_control::ModelRoutingControlAppendError,
    > {
        let outcome = self.model_routing_control.append(record)?;
        if matches!(
            outcome,
            model_routing_control::ModelRoutingControlAppendOutcome::Appended
        ) {
            self.mark_content_mutated(SystemTime::now());
        }
        Ok(outcome)
    }

    /// Fork the session at a specific message index
    ///
    /// Creates a new session with a subset of messages. The messages are copied
    /// (not shared) since the new session has a different prefix.
    pub fn fork_at(&self, index: usize) -> Self {
        let now = SystemTime::now();
        let truncated = self.messages[..index.min(self.messages.len())].to_vec();
        let id = SessionId::new();
        let mut metadata = self.fork_metadata_projection();
        if let Some(cadence) = Self::compaction_cadence_without_transcript_facts(&metadata) {
            metadata.insert(
                crate::compact::SESSION_COMPACTION_CADENCE_KEY.to_string(),
                cadence,
            );
        }
        let mut forked = Self {
            version: session_version(),
            realtime_transcript: Box::new(SessionRealtimeTranscriptProjection::empty(&id)),
            id,
            messages: TranscriptMessages::from_fresh_branch(truncated),
            created_at: now,
            updated_at: now,
            metadata,
            local_state: Box::default(),
            transcript_history_metadata_validation: TranscriptHistoryMetadataValidation::Validated,
            // Usage is this session's own spend. A fork's prefix was paid for
            // by the source; copying the source's lifetime counters made the
            // child's first turn report the source's whole history as its
            // own (a downstream app saw 1.76e9 input tokens on a one-word reply).
            usage: Usage::default(),
            // A fork is a new session identity with its own run lineage. An
            // owed handoff belongs to the originating session's runtime, so it
            // must not be inherited: otherwise parent and fork could each
            // realize the same committed intent.
            model_routing_control: Box::new(
                model_routing_control::SessionModelRoutingControlHistory::new(),
            ),
        };
        forked.record_instruction_state_of_copied_rows(self.carries_operator_instruction_facts());
        // The guidance state travels with the rows the fork copied: a text
        // the prefix holds is not given to the fork again, a text whose
        // rows the prefix leaves out is owed once.
        forked.carry_guidance_state_of_copied_rows(self);
        forked
    }

    /// Fork at one complete transcript boundary.
    ///
    /// Unlike [`Self::fork_at`], this operation refuses out-of-range indices
    /// and any prefix that separates an assistant tool-use message from its
    /// complete tool-results group. Durable fork owners use this constructor
    /// before persisting a branch, so an admitted child can never begin with a
    /// dangling provider tool call or an orphan tool result.
    pub fn fork_at_complete_boundary(&self, index: usize) -> Result<Self, TranscriptEditError> {
        if index > self.messages.len() {
            return Err(TranscriptEditError::MessageIndexOutOfBounds {
                message_index: index,
                message_count: self.messages.len(),
            });
        }
        let forked = self.fork_at(index);
        validate_transcript_tool_result_shape(forked.messages())?;
        Ok(forked)
    }

    /// Fork at one complete transcript boundary under a caller-chosen child id.
    ///
    /// Identical to [`Self::fork_at_complete_boundary`] except the branch
    /// identity is supplied instead of minted here. Durable fork owners that
    /// must reserve a *planned* child identity before the branch is persisted
    /// use this so a crashed create can be retried without ever producing a
    /// second child for the same request. The existing fork constructors keep
    /// minting their own identity and are unchanged.
    pub fn fork_at_complete_boundary_with_identity(
        &self,
        index: usize,
        child_session_id: SessionId,
    ) -> Result<Self, TranscriptEditError> {
        let mut forked = self.fork_at_complete_boundary(index)?;
        forked.realtime_transcript = Box::new(SessionRealtimeTranscriptProjection::empty(
            &child_session_id,
        ));
        forked.id = child_session_id;
        Ok(forked)
    }

    /// Fork the session and replace the message at `message_index`.
    ///
    /// The returned session contains the original prefix before
    /// `message_index`, followed by the typed replacement. Later source
    /// messages are intentionally omitted so follow-up work continues from the
    /// edited branch rather than replaying stale descendants.
    pub fn fork_replacing(
        &self,
        message_index: usize,
        replacement: TranscriptReplacement,
    ) -> Result<Self, TranscriptEditError> {
        let Some(original) = self.messages.get(message_index) else {
            return Err(TranscriptEditError::MessageIndexOutOfBounds {
                message_index,
                message_count: self.messages.len(),
            });
        };

        let replacement_message = match replacement {
            TranscriptReplacement::Message { message } => message,
            TranscriptReplacement::UserContentBlock { block_index, block } => {
                let Message::User(user) = original else {
                    return Err(TranscriptEditError::MessageRoleMismatch {
                        message_index,
                        expected: "user",
                        actual: message_role_name(original),
                    });
                };
                if block_index >= user.content.len() {
                    return Err(TranscriptEditError::BlockIndexOutOfBounds {
                        block_kind: "user content block",
                        block_index,
                        block_count: user.content.len(),
                    });
                }
                let mut edited = user.clone();
                edited.content[block_index] = block;
                Message::User(edited)
            }
            TranscriptReplacement::AssistantBlock { block_index, block } => {
                let Message::BlockAssistant(assistant) = original else {
                    return Err(TranscriptEditError::MessageRoleMismatch {
                        message_index,
                        expected: "block_assistant",
                        actual: message_role_name(original),
                    });
                };
                if block_index >= assistant.blocks.len() {
                    return Err(TranscriptEditError::BlockIndexOutOfBounds {
                        block_kind: "assistant block",
                        block_index,
                        block_count: assistant.blocks.len(),
                    });
                }
                let mut edited = assistant.clone();
                edited.blocks[block_index] = block;
                Message::BlockAssistant(edited)
            }
            TranscriptReplacement::ToolResultContentBlock {
                result_index,
                block_index,
                block,
            } => {
                let Message::ToolResults {
                    results,
                    created_at,
                } = original
                else {
                    return Err(TranscriptEditError::MessageRoleMismatch {
                        message_index,
                        expected: "tool_results",
                        actual: message_role_name(original),
                    });
                };
                let Some(result) = results.get(result_index) else {
                    return Err(TranscriptEditError::BlockIndexOutOfBounds {
                        block_kind: "tool result",
                        block_index: result_index,
                        block_count: results.len(),
                    });
                };
                if block_index >= result.content.len() {
                    return Err(TranscriptEditError::BlockIndexOutOfBounds {
                        block_kind: "tool result content block",
                        block_index,
                        block_count: result.content.len(),
                    });
                }
                let mut edited_results = results.clone();
                edited_results[result_index].content[block_index] = block;
                Message::ToolResults {
                    results: edited_results,
                    created_at: *created_at,
                }
            }
        };

        if matches!(
            &replacement_message,
            Message::System(system) if system.instruction_activation.is_some()
        ) {
            return Err(TranscriptEditError::InvalidTranscriptShape(
                "fork replacement cannot mint an instruction activation; fork-at may only copy exact source-prefix activations"
                    .to_string(),
            ));
        }
        if matches!(
            &replacement_message,
            Message::System(system) if system.instruction_entry.is_some()
        ) {
            return Err(TranscriptEditError::InvalidTranscriptShape(
                "fork replacement cannot mint an operator instruction entry; fork-at may only copy exact source-prefix entries"
                    .to_string(),
            ));
        }

        // The edited row is new content on a new branch. It keeps no
        // occurrence id, whether it replaced a whole message or one block of
        // an assistant message; the inherited prefix keeps its ids.
        let mut replacement_message = replacement_message;
        if let Message::BlockAssistant(assistant) = &mut replacement_message {
            assistant.assistant_message_id = None;
        }
        let mut forked = self.fork_at(message_index);
        forked.push(replacement_message);
        validate_transcript_tool_result_shape(forked.messages())?;
        Ok(forked)
    }

    /// Fork the entire session (full history)
    ///
    /// This is O(1) - the new session shares the message buffer via Arc.
    /// Copy-on-write occurs when either session mutates its messages.
    pub fn fork(&self) -> Self {
        let now = SystemTime::now();
        let id = SessionId::new();
        let mut forked = Self {
            version: session_version(),
            realtime_transcript: Box::new(SessionRealtimeTranscriptProjection::empty(&id)),
            id,
            messages: self.messages.clone(),
            created_at: now,
            updated_at: now,
            metadata: self.fork_metadata_projection(),
            local_state: Box::default(),
            transcript_history_metadata_validation: TranscriptHistoryMetadataValidation::Validated,
            usage: Usage::default(), // see fork_at: a fork owns only its own spend
            // See `fork_at`: a new identity inherits no handoff log at all,
            // owed or settled.
            model_routing_control: Box::new(
                model_routing_control::SessionModelRoutingControlHistory::new(),
            ),
        };
        // A source without the instruction state holds no entry row, so a
        // fork of one stays O(1).
        forked.record_instruction_state_of_copied_rows(self.carries_operator_instruction_facts());
        // A whole fork holds every row its source holds, and its guidance
        // state with them; a source without one keeps the fork O(1).
        forked.carry_guidance_state_of_copied_rows(self);
        forked
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

/// Summary metadata for listing sessions
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SessionMeta {
    pub id: SessionId,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    pub message_count: usize,
    pub total_tokens: u64,
    #[serde(default)]
    pub metadata: serde_json::Map<String, serde_json::Value>,
}

/// Metadata required to reliably resume a session across interfaces.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SessionMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_fallback: Option<crate::model_fallback::ModelFallbackProvenance>,
    /// Per-entity schema version byte.
    ///
    /// Mandatory on read: a persisted row missing the byte (or carrying a
    /// non-current value) fails closed through the generated persistence
    /// version authority instead of silently defaulting. Stamped with the
    /// current `SESSION_METADATA_SCHEMA_VERSION` on every persist.
    pub schema_version: u32,
    pub model: String,
    pub max_tokens: u32,
    #[serde(default = "crate::config::default_structured_output_retries")]
    pub structured_output_retries: u32,
    pub provider: Provider,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_hosted_server_id: Option<String>,
    /// Typed provider parameter overrides persisted with the session.
    /// Parsed fail-closed at the serde boundary — no JSON bag survives here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_params: Option<crate::lifecycle::run_primitive::ProviderParamsOverride>,
    pub tooling: SessionTooling,
    #[serde(default)]
    pub keep_alive: bool,
    pub comms_name: Option<String>,
    /// Friendly metadata for peer discovery (populated when comms is enabled).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_meta: Option<PeerMeta>,
    /// Realm identity for cross-surface storage sharing/isolation.
    ///
    /// Typed [`crate::RealmId`]; the realm slug is validated at the serde
    /// boundary. `RealmId` serializes transparently as its slug string, so the
    /// durable JSON shape is identical to the prior `Option<String>` form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<crate::RealmId>,
    /// Optional process/agent instance identifier within a realm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    /// Backend pinned by the realm manifest (e.g. "sqlite", "jsonl", "memory").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    /// Config generation used when this session was created/resumed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_generation: Option<u64>,
    /// Realm-scoped auth binding (Phase 3 provider-auth redesign).
    ///
    /// Persisted intent for the auth/backend binding this session resolved
    /// through. On resume, `apply_resumed_session_metadata` writes this
    /// back into `AgentBuildConfig.auth_binding` so the same realm
    /// binding is re-resolved. Never carries secret material — leases
    /// are rebuilt from the active realm connection set at resume time.
    /// Older persisted sessions without the field deserialize as `None`
    /// (backward compatible via `#[serde(default)]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_binding: Option<crate::AuthBindingRef>,
    /// Typed durable identity of a mob member, when this session was created by
    /// the mob runtime.
    ///
    /// This is the canonical owner of the `(mob_id, role, member)` identity
    /// fact used by mob ownership routing on resume/restart. It replaces the
    /// prior recovery-by-string-split of `comms_name` plus a realm
    /// format-string check. `comms_name`/`realm_id`/`peer_meta` remain as the
    /// transport routing name and discovery metadata.
    ///
    /// Older persisted sessions without the field deserialize as `None`
    /// (backward compatible via `#[serde(default)]`), so old rows read as
    /// "no typed binding" rather than failing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mob_member_binding: Option<crate::MobMemberBinding>,
}

/// Canonical durable LLM identity for a session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub struct SessionLlmIdentity {
    pub model: String,
    pub provider: Provider,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_hosted_server_id: Option<String>,
    /// Typed provider parameter overrides carried on the durable identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_params: Option<crate::lifecycle::run_primitive::ProviderParamsOverride>,
    /// Realm-scoped auth binding this session resolves credentials
    /// through. Carried on the identity so mid-session hot-swaps
    /// (`apply_live_session_llm_identity`) re-resolve against the
    /// same realm the session was created with — preventing
    /// cross-realm credential bleed in multi-tenant setups. Dogma
    /// §12 (dynamic policy follows dynamic identity): on swap the
    /// factory re-enters `ProviderRuntimeRegistry::resolve` against
    /// this binding, not a new synthesized env-default realm.
    ///
    /// Projection (dogma §1/§13): canonical owner is
    /// `SessionMetadata.auth_binding`; this field is the
    /// read/write projection used by hot-swap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_binding: Option<crate::AuthBindingRef>,
}

/// Typed per-turn override request for a session LLM identity.
///
/// `provider_params`, `reasoning_effort` and `auth_binding` carry the canonical
/// Inherit/Set/Clear tri-state via [`TurnMetadataOverride`]: `None` preserves
/// the durable value, `Some(Set)` overrides it for this turn, and `Some(Clear)`
/// removes it. The illegal "set and clear" fourth state is structurally
/// unrepresentable, so the resolver needs no reject branch for it.
pub struct SessionLlmIdentityOverride<'a> {
    pub model: Option<&'a str>,
    pub provider: Option<Provider>,
    /// Exact configured route for a self-hosted model. This cannot be inferred
    /// from provider/model when multiple local servers expose the same model
    /// identifier.
    pub self_hosted_server_id: Option<&'a str>,
    pub provider_params:
        Option<TurnMetadataOverride<&'a crate::lifecycle::run_primitive::ProviderParamsOverride>>,
    /// The session's provider-neutral reasoning effort level, decided on its
    /// own beside `provider_params` (see [`resolve_session_provider_params`]).
    pub reasoning_effort:
        Option<TurnMetadataOverride<crate::model_profile::capabilities::EffortLevel>>,
    pub auth_binding: Option<TurnMetadataOverride<&'a crate::AuthBindingRef>>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SessionLlmIdentityOverrideError {
    #[error("provider override requires model on an existing session")]
    ProviderRequiresModel,
    #[error("{0}")]
    ProviderModelMismatch(String),
    #[error("self-hosted provider requires a registered model alias; '{model}' is not configured")]
    MissingSelfHostedAlias { model: String },
    #[error("self_hosted_server_id requires provider 'self_hosted'")]
    SelfHostedServerRequiresSelfHostedProvider,
    #[error("self_hosted_server_id must not be empty")]
    EmptySelfHostedServerId,
    #[error(
        "self-hosted model '{model}' is configured on server '{configured}', not requested server '{requested}'"
    )]
    SelfHostedServerMismatch {
        model: String,
        requested: String,
        configured: String,
    },
    /// The change names the reasoning effort level in two places that
    /// disagree. `top_level` is what the `reasoning_effort` field asks for:
    /// `Some(level)` when it sets a level, `None` when it clears the level.
    /// `nested` is the level the new `provider_params` name.
    #[error("{}", reasoning_effort_disagreement_text(*top_level, *nested))]
    ReasoningEffortSpellingsDisagree {
        top_level: Option<crate::model_profile::capabilities::EffortLevel>,
        nested: crate::model_profile::capabilities::EffortLevel,
    },
}

/// The text of
/// [`SessionLlmIdentityOverrideError::ReasoningEffortSpellingsDisagree`]:
/// what each place asks for, then what a caller can do.
fn reasoning_effort_disagreement_text(
    top_level: Option<crate::model_profile::capabilities::EffortLevel>,
    nested: crate::model_profile::capabilities::EffortLevel,
) -> String {
    let nested = nested.as_wire_str();
    match top_level {
        Some(top_level) => format!(
            "reasoning_effort is '{}' but provider_params.reasoning_effort is '{nested}': set \
             one of them, or the same level in both",
            top_level.as_wire_str()
        ),
        None => format!(
            "reasoning_effort is cleared but provider_params.reasoning_effort is '{nested}': \
             clear the level or name one, not both"
        ),
    }
}

/// Resolve a turn-time model/provider/auth override against the current
/// durable session identity.
///
/// The model registry is the authority for catalog ownership. A model-only
/// override follows catalog ownership when the target model is registered;
/// uncatalogued models keep the current provider so custom aliases remain
/// possible.
pub fn resolve_session_llm_identity_override(
    current: &SessionLlmIdentity,
    registry: &crate::ModelRegistry,
    overrides: SessionLlmIdentityOverride<'_>,
) -> Result<SessionLlmIdentity, SessionLlmIdentityOverrideError> {
    if overrides.provider.is_some() && overrides.model.is_none() {
        return Err(SessionLlmIdentityOverrideError::ProviderRequiresModel);
    }

    let model = overrides
        .model
        .map(str::to_string)
        .unwrap_or_else(|| current.model.clone());
    let provider = if let Some(provider) = overrides.provider {
        provider
    } else if overrides.model.is_some() {
        registry
            .entry(&model)
            .map_or(current.provider, |entry| entry.provider)
    } else {
        current.provider
    };

    if (overrides.model.is_some() || overrides.provider.is_some())
        && let Some(reason) = registry.provider_override_mismatch_reason(provider, &model)
    {
        return Err(SessionLlmIdentityOverrideError::ProviderModelMismatch(
            reason,
        ));
    }

    let provider_params = resolve_session_provider_params(
        current.provider_params.as_ref(),
        overrides.provider_params,
        overrides.reasoning_effort,
    )?;
    if overrides.self_hosted_server_id.is_some() && provider != Provider::SelfHosted {
        return Err(SessionLlmIdentityOverrideError::SelfHostedServerRequiresSelfHostedProvider);
    }
    let self_hosted_server_id = if provider == Provider::SelfHosted {
        if let Some(requested_server_id) = overrides.self_hosted_server_id {
            if requested_server_id.trim().is_empty() {
                return Err(SessionLlmIdentityOverrideError::EmptySelfHostedServerId);
            }
            let entry = registry
                .entry_for_provider(Provider::SelfHosted, &model)
                .ok_or_else(|| SessionLlmIdentityOverrideError::MissingSelfHostedAlias {
                    model: model.clone(),
                })?;
            let configured_server_id = entry
                .self_hosted
                .as_ref()
                .map(|server| server.server_id.as_str())
                .ok_or_else(|| SessionLlmIdentityOverrideError::MissingSelfHostedAlias {
                    model: model.clone(),
                })?;
            if configured_server_id != requested_server_id {
                return Err(SessionLlmIdentityOverrideError::SelfHostedServerMismatch {
                    model,
                    requested: requested_server_id.to_string(),
                    configured: configured_server_id.to_string(),
                });
            }
            Some(requested_server_id.to_string())
        } else if overrides.model.is_none() {
            current.self_hosted_server_id.clone().or_else(|| {
                registry
                    .entry_for_provider(Provider::SelfHosted, &model)
                    .and_then(|entry| entry.self_hosted.as_ref())
                    .map(|server| server.server_id.clone())
            })
        } else {
            let entry = registry
                .entry_for_provider(Provider::SelfHosted, &model)
                .ok_or_else(|| SessionLlmIdentityOverrideError::MissingSelfHostedAlias {
                    model: model.clone(),
                })?;
            entry
                .self_hosted
                .as_ref()
                .map(|server| server.server_id.clone())
        }
    } else {
        None
    };

    let auth_binding = resolve_session_auth_binding(
        current.provider,
        current.auth_binding.as_ref(),
        provider,
        overrides.auth_binding,
    );

    Ok(SessionLlmIdentity {
        model,
        provider,
        self_hosted_server_id,
        provider_params,
        auth_binding,
    })
}

/// The provider params a session carries across an LLM identity change.
///
/// One rule for every seam that moves a session's identity: a turn or hot-swap
/// override ([`resolve_session_llm_identity_override`]), the recovered build of
/// a session that is not live
/// ([`crate::session_recovery::resolve_effective_turn_config`]) and a resumed
/// build ([`resolve_resumed_session_llm_identity`]).
///
/// `params_override` replaces the params (`Set`) or removes them (`Clear`);
/// absent keeps them. The provider-neutral reasoning effort level inside the
/// params is decided on its own, so it is sticky across a params change:
///
/// - `reasoning_effort` is `Set(level)`: that level; `Clear`: no level;
/// - `reasoning_effort` is absent and the new params name the nested
///   `reasoning_effort` key: that level;
/// - otherwise the current level, even when the params are replaced without
///   the key, or cleared.
///
/// A params value that holds only the level is created when one is needed,
/// and a params value that clearing the level leaves empty is dropped. With no
/// level anywhere the result is the params tri-state alone.
///
/// A change that names the level in both places, the field and the nested
/// key of its new params, must ask for one outcome. Two different levels are
/// refused, and so is a field that clears the level beside new params that
/// name one, whatever level that is
/// ([`SessionLlmIdentityOverrideError::ReasoningEffortSpellingsDisagree`]).
/// The same level in both is accepted, and a clear beside new params that
/// name no level is a clear.
pub fn resolve_session_provider_params(
    current: Option<&crate::lifecycle::run_primitive::ProviderParamsOverride>,
    params_override: Option<
        TurnMetadataOverride<&crate::lifecycle::run_primitive::ProviderParamsOverride>,
    >,
    reasoning_effort: Option<TurnMetadataOverride<crate::model_profile::capabilities::EffortLevel>>,
) -> Result<
    Option<crate::lifecycle::run_primitive::ProviderParamsOverride>,
    SessionLlmIdentityOverrideError,
> {
    if let (Some(TurnMetadataOverride::Set(params)), Some(field)) =
        (params_override.as_ref(), reasoning_effort.as_ref())
        && let Some(nested) = params.reasoning_effort
    {
        let top_level = match field {
            TurnMetadataOverride::Set(level) => Some(*level),
            TurnMetadataOverride::Clear => None,
        };
        if top_level != Some(nested) {
            return Err(
                SessionLlmIdentityOverrideError::ReasoningEffortSpellingsDisagree {
                    top_level,
                    nested,
                },
            );
        }
    }
    Ok(session_provider_params_rule(
        current,
        params_override,
        reasoning_effort,
    ))
}

/// The provider params a build seats from a request that names the
/// provider-neutral reasoning effort level beside its params.
///
/// Every surface that takes `reasoning_effort` as a parameter of its own
/// (session create on RPC, REST, MCP, the CLI and the web runtime, and the
/// resume inputs that rebuild a session) folds it into the build's params
/// here, so the level has one home, the params' `reasoning_effort` key, and
/// one rule: [`resolve_session_provider_params`], for a build that has no
/// params yet.
///
/// - A level (`Set`) is written into the params. Params that name the nested
///   key too must name the same level.
/// - `Clear` (a resume input that removes the session's level) leaves the
///   params without a level, and is refused beside params that name one.
/// - Absent leaves the params as given, their nested key included.
///
/// A resumed build whose request names the level also claims it
/// ([`crate::service::ResumeOverrideMask::reasoning_effort`]), so that the
/// result decides the session's level: the level it holds, or none.
pub fn resolve_build_provider_params(
    params: Option<&crate::lifecycle::run_primitive::ProviderParamsOverride>,
    reasoning_effort: Option<TurnMetadataOverride<crate::model_profile::capabilities::EffortLevel>>,
) -> Result<
    Option<crate::lifecycle::run_primitive::ProviderParamsOverride>,
    SessionLlmIdentityOverrideError,
> {
    resolve_session_provider_params(
        None,
        params.map(TurnMetadataOverride::Set),
        reasoning_effort,
    )
}

/// The rule of [`resolve_session_provider_params`], for a change whose two
/// spellings of the level cannot disagree: either that function compared
/// them, or the caller holds the level in one place.
fn session_provider_params_rule(
    current: Option<&crate::lifecycle::run_primitive::ProviderParamsOverride>,
    params_override: Option<
        TurnMetadataOverride<&crate::lifecycle::run_primitive::ProviderParamsOverride>,
    >,
    reasoning_effort: Option<TurnMetadataOverride<crate::model_profile::capabilities::EffortLevel>>,
) -> Option<crate::lifecycle::run_primitive::ProviderParamsOverride> {
    let level = match (&reasoning_effort, &params_override) {
        (Some(TurnMetadataOverride::Set(level)), _) => Some(*level),
        (Some(TurnMetadataOverride::Clear), _) => None,
        (None, Some(TurnMetadataOverride::Set(params))) if params.reasoning_effort.is_some() => {
            params.reasoning_effort
        }
        (None, _) => current.and_then(|params| params.reasoning_effort),
    };
    let mut params = match params_override {
        Some(TurnMetadataOverride::Clear) => None,
        Some(TurnMetadataOverride::Set(value)) => Some(value.clone()),
        None => current.cloned(),
    };
    match level {
        Some(level) => {
            params.get_or_insert_with(Default::default).reasoning_effort = Some(level);
        }
        None => {
            // Only a params value that held a level can be emptied by
            // clearing it: an empty params value the caller set stays.
            let emptied = params
                .as_mut()
                .is_some_and(|held| held.reasoning_effort.take().is_some() && held.is_empty());
            if emptied {
                params = None;
            }
        }
    }
    params
}

/// The credential binding a session carries across an LLM identity change.
///
/// One rule for every seam that moves a session's identity: a turn or hot-swap
/// override ([`resolve_session_llm_identity_override`]) and a resumed build
/// ([`resolve_resumed_session_llm_identity`]). `Set` names the binding and
/// `Clear` removes it. With neither, a provider change drops the current
/// binding, because a binding serves one provider and the new provider
/// resolves its own route as a fresh session would, while the same provider
/// keeps the current binding.
#[must_use]
pub fn resolve_session_auth_binding(
    current_provider: Provider,
    current_binding: Option<&crate::AuthBindingRef>,
    target_provider: Provider,
    binding_override: Option<TurnMetadataOverride<&crate::AuthBindingRef>>,
) -> Option<crate::AuthBindingRef> {
    match binding_override {
        Some(TurnMetadataOverride::Clear) => None,
        Some(TurnMetadataOverride::Set(value)) => Some(value.clone()),
        None if target_provider != current_provider => None,
        None => current_binding.cloned(),
    }
}

/// The LLM identity a resumed session builds with.
///
/// One rule for every resume merge (a mob member's, the agent factory's, the
/// member-host preflight's). `candidate` holds the build's values, and its
/// `auth_binding` is a binding the build names explicitly. A field `mask`
/// lists keeps the build's value; every other field restores `durable`.
///
/// - The self-hosted server follows the route: a build that claims the model,
///   the provider or the server keeps its own server, and otherwise the
///   durable server stays.
/// - The provider params follow the one params rule
///   ([`resolve_session_provider_params`]): a build that claims
///   `provider_params` replaces the durable params with its own (removes them
///   when it has none), and the durable reasoning effort level stays unless
///   the build's params name a level; a build that claims `reasoning_effort`
///   seats the level its params name, or none. A build holds the level in one
///   place, its params, so the two spellings cannot disagree here.
/// - The binding follows [`resolve_resumed_session_auth_binding`].
#[must_use]
pub fn resolve_resumed_session_llm_identity(
    candidate: SessionLlmIdentity,
    durable: &SessionLlmIdentity,
    mask: &crate::service::ResumeOverrideMask,
) -> SessionLlmIdentity {
    let provider = if mask.provider {
        candidate.provider
    } else {
        durable.provider
    };
    let auth_binding = resolve_resumed_session_auth_binding(
        durable,
        provider,
        candidate.auth_binding.as_ref(),
        mask.auth_binding,
    );
    // What the build claims, in the rule's terms: its params (or their
    // removal) when it claims `provider_params`, and the level its params
    // name (or none) when it claims `reasoning_effort`.
    let build_params = candidate.provider_params.as_ref();
    let params_claim = mask.provider_params.then_some(match build_params {
        Some(params) => TurnMetadataOverride::Set(params),
        None => TurnMetadataOverride::Clear,
    });
    let level_claim = mask.reasoning_effort.then_some(
        match build_params.and_then(|params| params.reasoning_effort) {
            Some(level) => TurnMetadataOverride::Set(level),
            None => TurnMetadataOverride::Clear,
        },
    );
    let provider_params =
        session_provider_params_rule(durable.provider_params.as_ref(), params_claim, level_claim);
    SessionLlmIdentity {
        model: if mask.model {
            candidate.model
        } else {
            durable.model.clone()
        },
        provider,
        self_hosted_server_id: if mask.model || mask.provider || mask.self_hosted_server_id {
            candidate.self_hosted_server_id
        } else {
            durable.self_hosted_server_id.clone()
        },
        provider_params,
        auth_binding,
    }
}

/// The binding part of [`resolve_resumed_session_llm_identity`], for a build
/// that settles its provider after the merge.
///
/// A binding the build names explicitly wins. A build that claims the binding
/// without naming one clears it. Otherwise [`resolve_session_auth_binding`]
/// decides against the durable binding: kept for the same provider, dropped
/// for a provider change. The synthetic env-default binding is never restored:
/// it is not a durable, config-resolvable identity.
#[must_use]
pub fn resolve_resumed_session_auth_binding(
    durable: &SessionLlmIdentity,
    target_provider: Provider,
    explicit_binding: Option<&crate::AuthBindingRef>,
    binding_masked: bool,
) -> Option<crate::AuthBindingRef> {
    let binding_override = match (explicit_binding, binding_masked) {
        (Some(binding), _) => Some(TurnMetadataOverride::Set(binding)),
        (None, true) => Some(TurnMetadataOverride::Clear),
        (None, false) => None,
    };
    resolve_session_auth_binding(
        durable.provider,
        durable
            .auth_binding
            .as_ref()
            .filter(|binding| !binding.is_env_default()),
        target_provider,
        binding_override,
    )
}

/// Live request policy paired with a session LLM identity hot-swap.
///
/// `SessionLlmIdentity` is the durable semantic identity. This projection is
/// the per-turn request policy the live agent must use for the next LLM call,
/// including provider params and provider-native request defaults resolved for
/// the same target model/provider.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct SessionLlmRequestPolicy {
    pub model: String,
    /// Credential authority selected for this resolved route. This is live
    /// request policy, not model identity: several provider routes may share
    /// one account-scoped credential lifecycle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_identity: Option<crate::AuthCredentialIdentity>,
    /// Typed explicit provider parameter overrides for the next LLM call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_params: Option<crate::lifecycle::run_primitive::ProviderParamsOverride>,
    /// Typed provider-native request defaults resolved for the swapped target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_tool_defaults: Option<crate::lifecycle::run_primitive::ProviderTag>,
    /// Narrow-only final policy for provider-native server tools.
    #[serde(default)]
    pub provider_native_tools: ProviderNativeToolPolicy,
    /// How operator-instruction entries lower on the target as its backend
    /// serves it, resolved with the config that resolves the target's
    /// binding (`ModelRegistry::instruction_lowering_for_identity`). A live
    /// hot swap installs it: the agent holds no config to judge the new
    /// binding itself. Live policy only, never serialized; a deserialized
    /// policy lowers no entry.
    #[serde(skip, default = "lowering_of_a_deserialized_request_policy")]
    pub operator_instruction_lowering: crate::InstructionLowering,
}

/// A request policy read back from bytes carries no resolved lowering: it
/// lowers no operator-instruction entry.
fn lowering_of_a_deserialized_request_policy() -> crate::InstructionLowering {
    crate::InstructionLowering::Unavailable
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ProviderNativeToolPolicy {
    #[default]
    Inherit,
    DisableAll,
}

impl ProviderNativeToolPolicy {
    #[must_use]
    pub fn narrow(self, other: Self) -> Self {
        if matches!(self, Self::DisableAll) || matches!(other, Self::DisableAll) {
            Self::DisableAll
        } else {
            Self::Inherit
        }
    }
}

impl SessionMetadata {
    /// Return the current durable LLM identity for this session.
    pub fn llm_identity(&self) -> SessionLlmIdentity {
        SessionLlmIdentity {
            model: self.model.clone(),
            provider: self.provider,
            self_hosted_server_id: self.self_hosted_server_id.clone(),
            provider_params: self.provider_params.clone(),
            auth_binding: self.auth_binding.clone(),
        }
    }

    /// Overwrite the durable LLM identity while preserving unrelated session metadata.
    pub fn apply_llm_identity(&mut self, identity: &SessionLlmIdentity) {
        self.model_fallback = None;
        self.model = identity.model.clone();
        self.provider = identity.provider;
        self.self_hosted_server_id = identity.self_hosted_server_id.clone();
        self.provider_params = identity.provider_params.clone();
        self.auth_binding = identity.auth_binding.clone();
    }
}

/// Key used to store SessionMetadata in Session metadata map.
pub const SESSION_METADATA_KEY: &str = "session_metadata";

/// Caller intent for a tool category.
///
/// Distinguishes "no opinion / didn't exist" (`Inherit`) from explicit
/// `Enable` / `Disable` so that resumed sessions don't freeze tool
/// availability at the capabilities of the Meerkat version that created them.
///
/// **Dogma §10:** Inherit, disable, and set are different facts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ToolCategoryOverride {
    /// No explicit intent — inherit runtime/factory default.
    #[default]
    Inherit,
    /// Explicitly enabled by caller.
    Enable,
    /// Explicitly disabled by caller.
    Disable,
}

impl ToolCategoryOverride {
    /// Resolve this override against a runtime default.
    ///
    /// - `Enable` → `true`
    /// - `Disable` → `false`
    /// - `Inherit` → `runtime_default`
    #[must_use]
    pub fn resolve(self, runtime_default: bool) -> bool {
        match self {
            Self::Enable => true,
            Self::Disable => false,
            Self::Inherit => runtime_default,
        }
    }

    /// Convert to `Option<bool>` for feeding `AgentBuildConfig` override fields.
    ///
    /// - `Enable` → `Some(true)`
    /// - `Disable` → `Some(false)`
    /// - `Inherit` → `None` (factory default wins)
    #[must_use]
    pub fn to_override(self) -> Option<bool> {
        match self {
            Self::Enable => Some(true),
            Self::Disable => Some(false),
            Self::Inherit => None,
        }
    }

    /// Construct from a resolved effective bool.
    ///
    /// **Warning:** this collapses `Inherit` into `Enable`/`Disable`. Prefer
    /// [`Self::from_override`] when persisting session metadata so that `Inherit`
    /// survives across save/resume cycles. Only use `from_effective` in test
    /// helpers or when constructing metadata from external sources that only
    /// provide a resolved bool.
    #[must_use]
    pub fn from_effective(enabled: bool) -> Self {
        if enabled { Self::Enable } else { Self::Disable }
    }

    /// Construct from an `Option<bool>` override field, preserving `Inherit`.
    ///
    /// - `Some(true)` → `Enable`
    /// - `Some(false)` → `Disable`
    /// - `None` → `Inherit` (factory default was used, no explicit intent)
    ///
    /// This is the inverse of [`Self::to_override`] and should be used when persisting
    /// session tooling metadata so that `Inherit` survives across save/resume
    /// cycles.
    #[must_use]
    pub fn from_override(value: Option<bool>) -> Self {
        match value {
            Some(true) => Self::Enable,
            Some(false) => Self::Disable,
            None => Self::Inherit,
        }
    }
}

/// Administrative per-category member-tool intent.
///
/// This carrier deliberately keeps `Inherit`, `Enable`, and `Disable`
/// distinct. Materialization resolves each field through its existing
/// category owner; carrying the aggregate does not merge those owners.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ToolCategoryOverrides {
    #[serde(default)]
    pub builtins: ToolCategoryOverride,
    #[serde(default)]
    pub shell: ToolCategoryOverride,
    #[serde(default)]
    pub comms: ToolCategoryOverride,
    #[serde(default)]
    pub mob: ToolCategoryOverride,
    #[serde(default)]
    pub memory: ToolCategoryOverride,
    #[serde(default)]
    pub schedule: ToolCategoryOverride,
    #[serde(default)]
    pub workgraph: ToolCategoryOverride,
    #[serde(default)]
    pub image_generation: ToolCategoryOverride,
    #[serde(default)]
    pub web_search: ToolCategoryOverride,
}

/// Tooling intent captured at session creation time.
///
/// Fields use [`ToolCategoryOverride`] to distinguish "no opinion" from
/// explicit enable/disable (Dogma §10). On resume, `Inherit` falls through
/// to the factory's current runtime default, allowing new tool categories
/// to become available without re-creating the session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub struct SessionTooling {
    #[serde(default)]
    pub builtins: ToolCategoryOverride,
    #[serde(default)]
    pub shell: ToolCategoryOverride,
    #[serde(default)]
    pub comms: ToolCategoryOverride,
    /// Mob (multi-agent orchestration) tools.
    #[serde(default)]
    pub mob: ToolCategoryOverride,
    /// Semantic memory.
    #[serde(default)]
    pub memory: ToolCategoryOverride,
    /// Scheduler tools.
    #[serde(default)]
    pub schedule: ToolCategoryOverride,
    /// WorkGraph durable work tools.
    #[serde(default)]
    pub workgraph: ToolCategoryOverride,
    /// Assistant image generation.
    #[serde(default)]
    pub image_generation: ToolCategoryOverride,
    /// Meerkat-owned fallback web search.
    #[serde(default)]
    pub web_search: ToolCategoryOverride,
    /// Effective call-level tool execution policy for this session's builds.
    ///
    /// Persisted RESOLVED (never `Inherit`): the factory fails the build
    /// closed on an unresolved `Inherit` before metadata is written, so this
    /// field only ever holds `AllowList`/`DenyList`. Absent means
    /// unrestricted. Spawn/fork resolution reads this field as the parent's
    /// effective policy when a child requests `Inherit` (transitive
    /// containment — a restricted parent cannot mint an unrestricted child
    /// by spawning).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_access_policy: Option<crate::ops::ToolAccessPolicy>,
    /// The launch part of [`Self::tool_access_policy`]: the policy a host or
    /// parent granted, without any [`crate::ops::DeclaredToolRestriction`]
    /// (a mob profile's read-only or deny declaration). A resume restores
    /// this and recomputes the declaration from the current configuration.
    ///
    /// `None` only on sessions persisted before the launch part was recorded
    /// (an unrestricted launch is [`crate::ops::SpawnToolAccessPolicy::Unrestricted`]).
    /// Their `tool_access_policy` may already include an older declaration,
    /// so a resume treats it as the launch policy: still contained, possibly
    /// narrower than the current configuration asks for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawn_tool_access_policy: Option<crate::ops::SpawnToolAccessPolicy>,
    /// Stable application policy identity governing consequence narrowing.
    #[serde(default)]
    pub application_tool_policy: crate::ApplicationToolPolicyBinding,
    /// Active skills at session creation time (for deterministic resume).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_skills: Option<Vec<crate::skills::SkillKey>>,
    /// The tool families and names this session's builds mark grant-gated:
    /// a gated name stays hidden and refused until a live scoped tool grant
    /// opens it. A resume restores it.
    #[serde(
        default,
        skip_serializing_if = "crate::tool_grant::GrantGatedTools::is_empty"
    )]
    pub grant_gated: crate::tool_grant::GrantGatedTools,
}

impl From<&Session> for SessionMeta {
    fn from(session: &Session) -> Self {
        Self {
            id: session.id.clone(),
            created_at: session.created_at,
            updated_at: session.updated_at,
            message_count: session.messages.len(),
            total_tokens: session.total_tokens(),
            metadata: session.metadata.clone(),
        }
    }
}

/// Decode the typed [`SESSION_METADATA_KEY`] fact from a session metadata map
/// through the generated restore authority.
///
/// Canonical single decoder: [`Session::try_session_metadata`] and every
/// metadata-only read seam ([`PersistedSessionMetadataView`]) delegate here so
/// the full-session and metadata-only decode paths can never drift.
///
/// Fail-closed: a present-but-corrupt value is an error, never "absent".
pub fn try_session_metadata_from_map(
    metadata: &serde_json::Map<String, serde_json::Value>,
) -> Result<Option<SessionMetadata>, serde_json::Error> {
    let Some(value) = metadata.get(SESSION_METADATA_KEY) else {
        return Ok(None);
    };
    let mut metadata = serde_json::from_value::<SessionMetadata>(value.clone())?;
    metadata.schema_version =
        session_persistence_version_authority::restore_session_metadata_schema_version(
            metadata.schema_version,
        )
        .map_err(<serde_json::Error as serde::de::Error>::custom)?;
    session_durable_config_authority::restore_session_metadata(metadata)
        .map(Some)
        .map_err(<serde_json::Error as serde::de::Error>::custom)
}

/// Decode the durable build state from a session metadata map, through the
/// generated restore authority.
///
/// Canonical single decoder: [`Session::try_build_state`] and the
/// metadata-only read ([`SessionMetadataDocument::try_build_state`], a
/// HeadCanonical head's metadata map) delegate here, so the full-session and
/// metadata-only decode paths can never drift. An absent key is `None`; a
/// present-but-corrupt value fails closed.
pub fn try_session_build_state_from_map(
    metadata: &serde_json::Map<String, serde_json::Value>,
) -> Result<Option<SessionBuildState>, serde_json::Error> {
    let Some(value) = metadata.get(SESSION_BUILD_STATE_KEY) else {
        return Ok(None);
    };
    let state = serde_json::from_value::<SessionBuildState>(value.clone())?;
    session_durable_config_authority::restore_session_build_state(state)
        .map(Some)
        .map_err(<serde_json::Error as serde::de::Error>::custom)
}

/// Decode the durable tool-visibility control state from a session metadata
/// map.
///
/// Canonical single decoder: [`Session::try_tool_visibility_state`] and the
/// metadata-only restriction read delegate here. An absent key is `None`; a
/// present-but-corrupt value fails closed.
pub fn try_tool_visibility_state_from_map(
    metadata: &serde_json::Map<String, serde_json::Value>,
) -> Result<Option<SessionToolVisibilityState>, serde_json::Error> {
    metadata
        .get(SESSION_TOOL_VISIBILITY_STATE_KEY)
        .map(|value| serde_json::from_value(value.clone()))
        .transpose()
}

/// Decode the typed [`SESSION_LIFECYCLE_TERMINAL_KEY`] fact from a session
/// metadata map.
///
/// Canonical single decoder: [`Session::try_lifecycle_terminal`] and every
/// metadata-only read seam delegate here. An absent key means no terminal
/// fact; a present-but-corrupt value fails closed.
pub fn try_lifecycle_terminal_from_map(
    metadata: &serde_json::Map<String, serde_json::Value>,
) -> Result<Option<SessionLifecycleTerminal>, serde_json::Error> {
    match metadata.get(SESSION_LIFECYCLE_TERMINAL_KEY) {
        Some(value) => serde_json::from_value(value.clone()).map(Some),
        None => Ok(None),
    }
}

/// Typed metadata-only view of a persisted session row or snapshot.
///
/// The metadata read seam's currency (meta ask-24 clause 3): carries the
/// session identity plus the two typed session-authority metadata facts,
/// decoded fail-closed through the canonical map-level decoders. Consumers
/// that only need ownership/policy/lifecycle facts read this view instead of
/// materializing the full session document.
#[derive(Debug, Clone)]
pub struct PersistedSessionMetadataView {
    pub session_id: SessionId,
    pub session_metadata: Option<SessionMetadata>,
    pub lifecycle_terminal: Option<SessionLifecycleTerminal>,
}

impl PersistedSessionMetadataView {
    /// Build the view from a persisted metadata map (e.g. a
    /// [`SessionMeta`] row projection).
    ///
    /// Fail-closed: corrupt values under either reserved key are an error,
    /// never treated as absent.
    pub fn try_from_metadata_map(
        session_id: SessionId,
        metadata: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<Self, serde_json::Error> {
        Self::decode(session_id, metadata).map_err(|(_, error)| error)
    }

    /// Project the view from a fully materialized session document.
    pub fn try_from_session(session: &Session) -> Result<Self, serde_json::Error> {
        Self::try_from_metadata_map(session.id().clone(), session.metadata())
    }

    /// Preserve the failed record for callers without disclosing its contents.
    pub fn restore_from_metadata_map(
        session_id: SessionId,
        metadata: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<Self, SessionError> {
        Self::decode(session_id, metadata)
            .map_err(|(record, _)| SessionError::restore_rejected(record))
    }

    /// Apply the same caller projection when a store supplies a full snapshot.
    pub fn restore_from_session(session: &Session) -> Result<Self, SessionError> {
        Self::restore_from_metadata_map(session.id().clone(), session.metadata())
    }

    fn decode(
        session_id: SessionId,
        metadata: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<Self, (SessionRestoreRecord, serde_json::Error)> {
        Ok(Self {
            session_id,
            session_metadata: try_session_metadata_from_map(metadata)
                .map_err(|error| (SessionRestoreRecord::Metadata, error))?,
            lifecycle_terminal: try_lifecycle_terminal_from_map(metadata)
                .map_err(|error| (SessionRestoreRecord::LifecycleTerminal, error))?,
        })
    }

    /// Typed durable mob member identity carried on the session metadata,
    /// if any.
    pub fn mob_member_binding(&self) -> Option<&crate::MobMemberBinding> {
        self.session_metadata.as_ref()?.mob_member_binding.as_ref()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {

    #[test]
    fn restore_rejected_preserves_record_kind_and_absence() {
        fn assert_unwind_safe<T: std::panic::UnwindSafe + std::panic::RefUnwindSafe>() {}
        assert_unwind_safe::<crate::SurfaceSessionRecoveryError>();
        let empty = Session::new();
        assert!(empty.restored_metadata().unwrap().is_none());
        empty.validate_for_resume().unwrap();
        for (key, record) in [
            (SESSION_METADATA_KEY, "metadata"),
            (SESSION_DEFERRED_TURN_STATE_KEY, "deferred_turn"),
            (SESSION_LIFECYCLE_TERMINAL_KEY, "lifecycle_terminal"),
            (SESSION_BUILD_STATE_KEY, "build_state"),
        ] {
            let mut session = Session::new();
            let sentinel = serde_json::json!("private test value");
            session.set_metadata_unchecked(key, sentinel.clone());
            let Err(crate::SurfaceSessionRecoveryError::RestoreRejected(category)) =
                crate::session_recovery::SessionDefaults::from_session(&session)
            else {
                panic!("a rejected snapshot must not supply defaults");
            };
            assert_eq!(serde_json::to_value(category).unwrap(), record);
            let refusal = session.validate_for_resume().unwrap_err();
            assert!(refusal.is_restore_rejected());
            assert!(!refusal.to_string().contains("private test value"));
            assert_eq!(
                refusal.structured_data().unwrap(),
                serde_json::json!({
                    "kind": "session_restore_rejected",
                    "record": record,
                    "retryable": false
                })
            );
            assert_eq!(session.metadata().get(key), Some(&sentinel));
        }
    }

    #[test]
    fn a_system_notice_record_appends_its_requests_once_with_its_notice() {
        use crate::tool_process::{
            InterruptedToolRunDisposition, ToolProcessCessation, ToolProcessSpawner,
        };
        use crate::types::{SystemNoticeBlock, SystemNoticeMessage, SystemNoticeRecord};

        let run_id = crate::lifecycle::RunId::new();
        let record = SystemNoticeRecord {
            requests: vec![crate::types::UserMessage::text("create the effect file")],
            notice: SystemNoticeMessage::tool_process_interrupted(vec![
                SystemNoticeBlock::ToolProcessInterrupted {
                    run_id,
                    tool_call_id: Some("call-1".to_owned()),
                    spawner: ToolProcessSpawner::ShellCall,
                    cessation: ToolProcessCessation::KilledByRecovery { members: 1 },
                    disposition: InterruptedToolRunDisposition::InputsSettled {
                        inputs: 1,
                        unrestored: Vec::new(),
                    },
                },
            ]),
        };
        let mut session = Session::new();
        assert_eq!(
            session.append_system_notice_once(record.clone()),
            crate::service::AppendSystemContextStatus::Applied
        );
        // Redelivery after a crash between recording and acknowledgement.
        assert_eq!(
            session.append_system_notice_once(record),
            crate::service::AppendSystemContextStatus::Duplicate
        );
        let messages = session.messages();
        assert_eq!(messages.len(), 2, "the request and the notice, once each");
        assert!(matches!(&messages[0], Message::User(user)
            if user.text_content() == "create the effect file"));
        assert!(matches!(&messages[1], Message::SystemNotice(_)));
    }

    /// A resumed run's round answers its interrupted foreground shell call
    /// with an outcome-uncertain result. The call's custody evidence, settled
    /// once the run has ended, then owes the model no notice: its block is
    /// left out, and a notice left with no block appends nothing. A call of
    /// another run with the same id, a call the transcript does not answer,
    /// a background job started by the answered call, and a block that
    /// settled the run's inputs still get their blocks.
    #[test]
    fn an_interrupted_shell_call_the_transcript_answers_owes_no_notice() {
        use crate::tool_process::{
            InterruptedToolRunDisposition, ToolProcessCessation, ToolProcessSpawner,
        };
        use crate::types::{SystemNoticeBlock, SystemNoticeMessage, SystemNoticeRecord};

        let run_id = crate::lifecycle::RunId::new();
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text(
            "create the effect file".to_string(),
        )));
        let mut asked = BlockAssistantMessage::new(
            vec![AssistantBlock::ToolUse {
                id: "call-1".to_string(),
                name: "shell".to_string(),
                args: serde_json::value::RawValue::from_string("{}".to_string())
                    .expect("valid tool args"),
                meta: None,
            }],
            StopReason::ToolUse,
        );
        asked.identity = asked.identity.with_run_id(run_id.clone());
        session.push(Message::BlockAssistant(asked));
        session.push(Message::tool_results(vec![ToolResult::new(
            "call-1".to_string(),
            "the outcome of this call is uncertain; it was not run again".to_string(),
            true,
        )]));
        let block = |run_id: &crate::lifecycle::RunId, tool_call_id: &str, spawner| {
            SystemNoticeBlock::ToolProcessInterrupted {
                run_id: run_id.clone(),
                tool_call_id: Some(tool_call_id.to_string()),
                spawner,
                cessation: ToolProcessCessation::KilledByRecovery { members: 1 },
                disposition: InterruptedToolRunDisposition::RunCompleted,
            }
        };
        let notice = |blocks| SystemNoticeRecord {
            requests: Vec::new(),
            notice: SystemNoticeMessage::tool_process_interrupted(blocks),
        };
        let answered = block(&run_id, "call-1", ToolProcessSpawner::ShellCall);
        let transcript = session.messages().len();

        assert_eq!(
            session.append_system_notice_once(notice(vec![answered.clone()])),
            crate::service::AppendSystemContextStatus::Duplicate
        );
        assert_eq!(
            session.messages().len(),
            transcript,
            "a call the transcript answers owes no notice"
        );

        let other_run = block(
            &crate::lifecycle::RunId::new(),
            "call-1",
            ToolProcessSpawner::ShellCall,
        );
        let unanswered = block(&run_id, "call-2", ToolProcessSpawner::ShellCall);
        let job = block(
            &run_id,
            "call-1",
            ToolProcessSpawner::BackgroundJob {
                job_id: "job-1".to_string(),
            },
        );
        let settled = SystemNoticeBlock::ToolProcessInterrupted {
            run_id,
            tool_call_id: Some("call-1".to_string()),
            spawner: ToolProcessSpawner::ShellCall,
            cessation: ToolProcessCessation::KilledByRecovery { members: 1 },
            disposition: InterruptedToolRunDisposition::InputsSettled {
                inputs: 1,
                unrestored: Vec::new(),
            },
        };
        assert_eq!(
            session.append_system_notice_once(notice(vec![
                answered,
                other_run.clone(),
                unanswered.clone(),
                job.clone(),
                settled.clone(),
            ])),
            crate::service::AppendSystemContextStatus::Applied
        );
        let expected = vec![other_run, unanswered, job, settled];
        let messages = session.messages();
        assert_eq!(messages.len(), transcript + 1, "one notice");
        assert!(
            matches!(&messages[transcript], Message::SystemNotice(recorded)
                if recorded.blocks == expected),
            "only the answered call's block is left out: {:?}",
            messages[transcript]
        );
    }

    fn test_turn_usage(usage: Usage) -> crate::types::TurnUsage {
        crate::types::TurnUsage::host_declared(crate::Provider::Other, "session-test", usage)
    }

    /// Turn-input authorship is session-owned provenance stamped at
    /// admission: a caller-authored rewrite that claims runtime-authored
    /// input on its replacement rows commits them with the claim cleared.
    #[test]
    fn caller_rewrite_clears_runtime_authored_turn_input() -> Result<(), Box<dyn std::error::Error>>
    {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("before".to_string())));
        let mut user = UserMessage::text("rewritten request".to_string());
        user.identity.turn_input = Some(crate::types::TranscriptTurnInput::RuntimeAuthored);
        let mut assistant = BlockAssistantMessage::snapshot(vec![AssistantBlock::Text {
            text: "rewritten reply".to_string(),
            meta: None,
        }]);
        assistant.identity.turn_input = Some(crate::types::TranscriptTurnInput::RuntimeAuthored);
        session.commit_transcript_rewrite(
            TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
            vec![Message::User(user), Message::BlockAssistant(assistant)],
            TranscriptRewriteReason::new("unit-test"),
            Some("unit-test".to_string()),
            None,
        )?;
        let messages = session.messages();
        assert!(matches!(&messages[0], Message::User(user)
            if user.text_content() == "rewritten request" && user.identity.turn_input.is_none()));
        assert!(matches!(&messages[1], Message::BlockAssistant(assistant)
            if assistant.identity.turn_input.is_none()));
        Ok(())
    }

    #[test]
    fn audited_history_install_accepts_exact_live_revision_without_row_lineage()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut source = Session::new();
        source.push(Message::User(UserMessage::text("before".to_string())));
        source.commit_transcript_rewrite(
            TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
            vec![Message::User(UserMessage::text("after".to_string()))],
            TranscriptRewriteReason::new("unit-test"),
            Some("unit-test".to_string()),
            None,
        )?;

        let state = source
            .transcript_history_state()?
            .ok_or_else(|| std::io::Error::other("source history missing"))?;
        let validated = ValidatedTranscriptHistory::seal_owned(state.clone())?;
        let mut slim_document = serde_json::to_value(&source)?;
        slim_document["metadata"]
            .as_object_mut()
            .ok_or_else(|| std::io::Error::other("session metadata is not an object"))?
            .remove(SESSION_TRANSCRIPT_HISTORY_STATE_KEY);
        let mut replay: Session = serde_json::from_value(slim_document)?;
        let live_revision = replay.transcript_content_digest()?;
        let endpoint = state
            .final_endpoint_witness()
            .ok_or_else(|| std::io::Error::other("history endpoint missing"))?;

        assert_eq!(state.head(), live_revision);
        assert!(
            !replay.exact_message_row_lineage_extends(
                endpoint.row_prefix(),
                u64::try_from(replay.messages().len())?,
            ),
            "the replay fixture must lack the exact endpoint row lineage"
        );
        replay.install_validated_audited_transcript_history_preserving_live(validated)?;

        Ok(())
    }

    #[test]
    fn audited_history_install_accepts_live_append_without_row_lineage()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut source = Session::new();
        source.push(Message::User(UserMessage::text("before".to_string())));
        source.commit_transcript_rewrite(
            TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
            vec![Message::User(UserMessage::text("after".to_string()))],
            TranscriptRewriteReason::new("unit-test"),
            Some("unit-test".to_string()),
            None,
        )?;

        let state = source
            .transcript_history_state()?
            .ok_or_else(|| std::io::Error::other("source history missing"))?;
        let validated = ValidatedTranscriptHistory::seal_owned(state.clone())?;
        let mut slim_document = serde_json::to_value(&source)?;
        slim_document["metadata"]
            .as_object_mut()
            .ok_or_else(|| std::io::Error::other("session metadata is not an object"))?
            .remove(SESSION_TRANSCRIPT_HISTORY_STATE_KEY);
        slim_document["messages"][0]["created_at"] =
            serde_json::Value::String("2020-01-01T00:00:00Z".to_string());
        let mut replay: Session = serde_json::from_value(slim_document)?;
        replay.push(Message::User(UserMessage::text("appended".to_string())));
        let live_revision = replay.transcript_content_digest()?;
        let current_row_prefix =
            crate::SessionMessageRowPrefixAccumulator::from_messages(replay.messages())?;
        assert!(replay.install_exact_message_row_prefix(current_row_prefix));

        assert_ne!(state.head(), live_revision);
        assert!(
            replay.live_transcript_extends_history_head(&state, &live_revision)?,
            "the audited endpoint content digest must prove the live transcript prefix"
        );
        replay.install_validated_audited_transcript_history_preserving_live(validated)?;
        replay.commit_transcript_rewrite(
            TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
            vec![Message::User(UserMessage::text("repaired".to_string()))],
            TranscriptRewriteReason::new("unit-test"),
            Some("unit-test".to_string()),
            Some(live_revision),
        )?;
        let repaired = replay
            .transcript_history_state()?
            .ok_or_else(|| std::io::Error::other("repaired history missing"))?;
        assert_eq!(
            repaired.parent_transition(1),
            Some(TranscriptRewriteParentTransition::ContentAddressedAppend),
            "adapter-rematerialized rows must reanchor lineage explicitly"
        );
        let restored: Session = serde_json::from_slice(&serde_json::to_vec(&replay)?)?;
        assert_eq!(
            restored.transcript_content_digest()?,
            replay.transcript_content_digest()?
        );

        Ok(())
    }

    /// Ordinary append does not consult or rewrite transcript-history
    /// metadata, regardless of whether the session's parsed-graph cache is
    /// warm or requires validation.
    ///
    /// Control session takes the slow path (its history-validation flag is
    /// flipped back to `RequiresValidation` before every append, which is the
    /// state an unchecked metadata write leaves behind); the subject takes the
    /// Both sessions must retain the same audited head, commits, and bodies;
    /// only their live transcript digest advances.
    #[test]
    fn ordinary_append_graph_is_independent_of_validation_cache_state()
    -> Result<(), Box<dyn std::error::Error>> {
        fn seeded() -> Result<Session, Box<dyn std::error::Error>> {
            let mut session = Session::new();
            session.push(Message::User(UserMessage::text("A".to_string())));
            session.push(Message::User(UserMessage::text("B".to_string())));
            session.commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![Message::User(UserMessage::text("B2".to_string()))],
                TranscriptRewriteReason::new("unit-test"),
                Some("unit-test".to_string()),
                None,
            )?;
            Ok(session)
        }

        let mut subject = seeded()?;
        let mut control = subject.clone();

        for index in 0..4 {
            let message = Message::User(UserMessage::text(format!("append {index}")));
            subject.push(message.clone());

            // Force the control down the full validating path.
            let value = serde_json::to_value(
                control
                    .transcript_history_state()?
                    .ok_or_else(|| std::io::Error::other("control history missing"))?,
            )?;
            control.set_metadata_unchecked_for_test(SESSION_TRANSCRIPT_HISTORY_STATE_KEY, value);
            control.transcript_history_metadata_validation =
                TranscriptHistoryMetadataValidation::RequiresValidation;
            control.push(message);

            let subject_state = subject
                .transcript_history_state()?
                .ok_or_else(|| std::io::Error::other("subject history missing"))?;
            let control_state = control
                .transcript_history_state()?
                .ok_or_else(|| std::io::Error::other("control history missing"))?;
            assert_eq!(
                subject_state.head(),
                control_state.head(),
                "head at {index}"
            );
            assert_eq!(
                subject_state.commits().collect::<Vec<_>>(),
                control_state.commits().collect::<Vec<_>>(),
                "commits at {index}"
            );
            let project = |state: &TranscriptHistoryState| {
                let mut bodies = state
                    .materialize_revision_bodies()
                    .expect("audited bodies should materialize")
                    .into_iter()
                    .map(|body| (body.revision, body.messages))
                    .collect::<Vec<_>>();
                bodies.sort_by(|left, right| left.0.cmp(&right.0));
                bodies
            };
            assert_eq!(
                project(&subject_state),
                project(&control_state),
                "retained bodies at {index}"
            );
            subject.validate_transcript_history_state()?;
        }
        Ok(())
    }
    use super::*;
    use crate::realtime_transcript::RealtimeTranscriptRole;
    use crate::types::{
        AssistantBlock, BlockAssistantMessage, ContentBlock, StopReason, SystemMessage, Usage,
        UserMessage,
    };
    use std::sync::Arc;

    fn rewrite_record_at(
        state: &TranscriptHistoryState,
        edge_index: usize,
    ) -> TranscriptRewriteRecord {
        let commit = state
            .commit(edge_index)
            .unwrap_or_else(|| panic!("rewrite occurrence {edge_index} should exist"))
            .clone();
        let parent_body = state
            .materialize_occurrence_parent(edge_index)
            .unwrap_or_else(|error| {
                panic!("rewrite occurrence {edge_index} parent should materialize: {error}")
            });
        let revision_body = state
            .materialize_occurrence_child(edge_index)
            .unwrap_or_else(|error| {
                panic!("rewrite occurrence {edge_index} child should materialize: {error}")
            });
        TranscriptRewriteRecord::new(commit, parent_body, revision_body).unwrap_or_else(|error| {
            panic!("rewrite occurrence {edge_index} should validate: {error}")
        })
    }

    fn replace_all_bytes(haystack: &mut Vec<u8>, needle: &[u8], replacement: &[u8]) -> usize {
        let mut replaced = 0;
        let mut cursor = 0;
        while let Some(offset) = haystack[cursor..]
            .windows(needle.len())
            .position(|candidate| candidate == needle)
        {
            let start = cursor + offset;
            haystack.splice(start..start + needle.len(), replacement.iter().copied());
            cursor = start + replacement.len();
            replaced += 1;
        }
        replaced
    }

    fn released_0810_transcript_messages_digest_with_raw_spelling(
        messages: &[Message],
        canonical_raw: &str,
        released_raw: &str,
    ) -> String {
        let canonical = canonicalize_released_0810_messages_for_digest(messages);
        let mut bytes = serde_json::to_vec(&canonical).expect("released digest form serializes");
        replace_all_bytes(
            &mut bytes,
            canonical_raw.as_bytes(),
            released_raw.as_bytes(),
        );
        format!("sha256:{:x}", Sha256::digest(bytes))
    }

    fn released_0810_document(
        session: &Session,
        head: String,
        revisions: Vec<TranscriptRevisionBody>,
    ) -> serde_json::Value {
        let state = session
            .transcript_history_state()
            .expect("current history should decode")
            .expect("current history should exist");
        let mut commits = serde_json::to_value(state.commits().cloned().collect::<Vec<_>>())
            .expect("commits should serialize");
        for commit in commits.as_array_mut().expect("commit vector") {
            let fields = commit.as_object_mut().expect("commit object");
            fields.remove("rewrite_generation");
            let selection = fields
                .get_mut("selection")
                .and_then(serde_json::Value::as_object_mut)
                .expect("selection object");
            if matches!(
                selection.get("type").and_then(serde_json::Value::as_str),
                Some("edit_message_range" | "compaction_message_range")
            ) {
                let range = selection
                    .remove("range")
                    .and_then(|value| value.as_object().cloned())
                    .expect("typed range object");
                *selection = serde_json::Map::from_iter([
                    (
                        "type".to_string(),
                        serde_json::Value::String("message_range".to_string()),
                    ),
                    (
                        "start".to_string(),
                        range.get("start").cloned().expect("range start"),
                    ),
                    (
                        "end".to_string(),
                        range.get("end").cloned().expect("range end"),
                    ),
                ]);
            }
        }

        let mut document = serde_json::to_value(session).expect("current session should serialize");
        document["version"] = serde_json::json!(2);
        let metadata = document["metadata"]
            .as_object_mut()
            .expect("metadata object");
        metadata.remove(SESSION_TRANSCRIPT_REWRITE_PREFIX_AUTHORITY_KEY);
        metadata.insert(
            SESSION_TRANSCRIPT_HISTORY_STATE_KEY.to_string(),
            serde_json::json!({
                "head": head,
                "commits": commits,
                "revisions": revisions,
                "digest_format": TRANSCRIPT_DIGEST_FORMAT_RELEASED_0810,
            }),
        );
        document
    }

    fn transient_context(text: &str) -> TurnRequestContext {
        TurnRequestContext::new(text.to_string()).expect("non-empty transient context")
    }

    fn request_only(contexts: Vec<TurnRequestContext>) -> crate::lifecycle::TurnBoundaryDelivery {
        crate::lifecycle::TurnBoundaryDelivery::RequestOnly(contexts)
    }

    fn durable_notice(detail: &str) -> crate::lifecycle::TurnBoundaryDelivery {
        crate::lifecycle::TurnBoundaryDelivery::DurableAppends(
            crate::lifecycle::DurableTurnBoundaryAppends::try_new(
                crate::lifecycle::InputId::new(),
                vec![crate::lifecycle::ConversationAppend {
                    runtime_source: None,
                    role: crate::lifecycle::ConversationAppendRole::SystemNotice,
                    content: crate::lifecycle::CoreRenderable::SystemNotice {
                        kind: crate::types::SystemNoticeKind::Generic,
                        body: Some(detail.to_string()),
                        blocks: Vec::new(),
                    },
                    identity: None,
                }],
                None,
            )
            .expect("eligible durable notice"),
        )
    }

    const BOTH: crate::lifecycle::boundary_delivery::BoundaryDeliveryAcceptance =
        crate::lifecycle::boundary_delivery::BoundaryDeliveryAcceptance::RequestOnlyAndDurable;
    const REQUEST_ONLY: crate::lifecycle::boundary_delivery::BoundaryDeliveryAcceptance =
        crate::lifecycle::boundary_delivery::BoundaryDeliveryAcceptance::RequestOnly;

    async fn wait_for_boundary_window(
        handle: &TransientTurnContextStateHandle,
        predicate: impl Fn(&TransientTurnContextBoundaryLifecycle) -> bool,
        what: &str,
    ) {
        for _ in 0..1_000 {
            if predicate(&handle.boundary.lock()) {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("{what} did not happen");
    }

    async fn wait_for_transient_boundary_request(handle: &TransientTurnContextStateHandle) {
        wait_for_boundary_window(
            handle,
            |lifecycle| {
                matches!(
                    &lifecycle.window,
                    TransientTurnContextBoundaryWindow::Open {
                        request_only: Some(_),
                        ..
                    }
                )
            },
            "request-only boundary registration",
        )
        .await;
    }

    async fn wait_for_open_durable_request(handle: &TransientTurnContextStateHandle) {
        wait_for_boundary_window(
            handle,
            |lifecycle| {
                matches!(
                    &lifecycle.window,
                    TransientTurnContextBoundaryWindow::Open {
                        durable: Some(_),
                        ..
                    }
                )
            },
            "durable boundary registration",
        )
        .await;
    }

    async fn wait_for_next_boundary_durable(handle: &TransientTurnContextStateHandle) {
        wait_for_boundary_window(
            handle,
            |lifecycle| lifecycle.next_boundary_durable.is_some(),
            "durable next-boundary registration",
        )
        .await;
    }

    #[test]
    fn prepared_transient_boundary_authority_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<PreparedTransientTurnContextBoundary>();
        assert_send::<crate::lifecycle::CoreBoundaryStageOutput>();
    }
    #[tokio::test]
    async fn transient_boundary_runner_first_consumes_no_context() {
        let state = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let taken = state
            .take_pending_at_exact_boundary(&run_id, BOTH)
            .await
            .expect("consume empty boundary");
        assert!(taken.request_only.is_empty());
        assert!(taken.durable.is_empty());
        let error = state
            .prepare_active_turn_boundary(&run_id, request_only(vec![transient_context("late")]))
            .await
            .expect_err("runner-first boundary is closed");
        assert!(error.is_unavailable());
    }
    #[tokio::test]
    async fn transient_boundary_prepare_commit_publishes_exact_order_once() {
        let state = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let prepare_state = state.clone();
        let prepare_run_id = run_id.clone();
        let prepare = tokio::spawn(async move {
            prepare_state
                .prepare_active_turn_boundary(
                    &prepare_run_id,
                    request_only(vec![
                        transient_context(" first "),
                        transient_context("second"),
                    ]),
                )
                .await
        });
        wait_for_transient_boundary_request(&state).await;
        let runner_state = state.clone();
        let runner_run_id = run_id.clone();
        let runner = tokio::spawn(async move {
            runner_state
                .take_pending_at_exact_boundary(&runner_run_id, BOTH)
                .await
        });
        let prepared = prepare
            .await
            .expect("prepare task")
            .expect("parked preparation");
        let stage = prepared.into_stage_output(None);
        assert!(stage.delivery_witness().is_none());
        stage.commit().expect("publish transient context");
        let taken = runner.await.expect("runner task").expect("runner consume");
        assert!(taken.durable.is_empty());
        assert_eq!(
            taken
                .request_only
                .iter()
                .map(TurnRequestContext::as_str)
                .collect::<Vec<_>>(),
            vec![" first ", "second"]
        );
    }

    #[tokio::test]
    async fn transient_boundary_prepare_abort_releases_runner_without_context() {
        let state = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let prepare_state = state.clone();
        let prepare_run_id = run_id.clone();
        let prepare = tokio::spawn(async move {
            prepare_state
                .prepare_active_turn_boundary(
                    &prepare_run_id,
                    request_only(vec![transient_context("must not publish")]),
                )
                .await
        });
        wait_for_transient_boundary_request(&state).await;
        let runner_state = state.clone();
        let runner_run_id = run_id.clone();
        let runner = tokio::spawn(async move {
            runner_state
                .take_pending_at_exact_boundary(&runner_run_id, BOTH)
                .await
        });
        let prepared = prepare
            .await
            .expect("prepare task")
            .expect("parked preparation");
        prepared
            .into_stage_output(None)
            .abort()
            .expect("abort transient context");
        assert!(
            runner
                .await
                .expect("runner task")
                .expect("runner released")
                .request_only
                .is_empty()
        );
    }

    #[tokio::test]
    async fn dropping_pending_transient_boundary_preparation_revokes_exact_request() {
        let state = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let prepare_state = state.clone();
        let prepare_run_id = run_id.clone();
        let prepare = tokio::spawn(async move {
            prepare_state
                .prepare_active_turn_boundary(
                    &prepare_run_id,
                    request_only(vec![transient_context("cancelled before park")]),
                )
                .await
        });
        wait_for_transient_boundary_request(&state).await;

        prepare.abort();
        let error = prepare
            .await
            .expect_err("aborted preparation task must report cancellation");
        assert!(error.is_cancelled());

        let taken = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            state.take_pending_at_exact_boundary(&run_id, BOTH),
        )
        .await
        .expect("dropping preparation must wake and release the exact boundary")
        .expect("the still-active boundary remains valid");
        assert!(taken.request_only.is_empty());
    }

    #[tokio::test]
    async fn durable_boundary_delivery_parks_and_applies_once_on_an_open_window() {
        let state = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let prepare_state = state.clone();
        let prepare_run_id = run_id.clone();
        let prepare = tokio::spawn(async move {
            prepare_state
                .prepare_active_turn_boundary(&prepare_run_id, durable_notice("job done"))
                .await
        });
        wait_for_open_durable_request(&state).await;
        let runner_state = state.clone();
        let runner_run_id = run_id.clone();
        let runner = tokio::spawn(async move {
            runner_state
                .take_pending_at_exact_boundary(&runner_run_id, BOTH)
                .await
        });
        let prepared = prepare
            .await
            .expect("prepare task")
            .expect("parked durable preparation");
        let stage = prepared.into_stage_output(None);
        assert!(stage.session_snapshot().is_none());
        let witness = stage
            .delivery_witness()
            .cloned()
            .expect("durable preparation carries a witness");
        assert_eq!(
            witness.outcome(),
            crate::lifecycle::CoreBoundaryDeliveryOutcome::Pending
        );
        stage.commit().expect("publish durable appends");
        let taken = runner.await.expect("runner task").expect("runner consume");
        assert!(taken.request_only.is_empty());
        let [accepted] = <[_; 1]>::try_from(taken.durable).unwrap_or_else(|taken| {
            panic!("one durable delivery reaches the runner: {}", taken.len())
        });
        assert!(accepted.witness.same_delivery(&witness));
        assert_eq!(accepted.appends.messages().len(), 1);
        assert!(state.record_durable_apply(&accepted.witness));
        assert_eq!(
            witness.outcome(),
            crate::lifecycle::CoreBoundaryDeliveryOutcome::Applied
        );
        assert!(
            !state.record_durable_apply(&accepted.witness),
            "a delivery applies at most once"
        );
    }

    #[tokio::test]
    async fn durable_boundary_delivery_waits_across_a_closed_window_for_the_next_boundary() {
        let state = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        // The runner consumed the first boundary: the model is now streaming
        // and the window is closed.
        let taken = state
            .take_pending_at_exact_boundary(&run_id, BOTH)
            .await
            .expect("consume first boundary");
        assert!(taken.durable.is_empty());

        let prepare_state = state.clone();
        let prepare_run_id = run_id.clone();
        let prepare = tokio::spawn(async move {
            prepare_state
                .prepare_active_turn_boundary(&prepare_run_id, durable_notice("late"))
                .await
        });
        wait_for_next_boundary_durable(&state).await;
        assert!(
            !prepare.is_finished(),
            "a durable delivery waits, it does not fail"
        );

        // The model returned tool calls: the next boundary opens and the
        // waiting delivery attaches to it.
        state
            .open_next_boundary(&run_id)
            .expect("open post-tool boundary");
        wait_for_open_durable_request(&state).await;
        let runner_state = state.clone();
        let runner_run_id = run_id.clone();
        let runner = tokio::spawn(async move {
            runner_state
                .take_pending_at_exact_boundary(&runner_run_id, BOTH)
                .await
        });
        prepare
            .await
            .expect("prepare task")
            .expect("parked at the next boundary")
            .into_stage_output(None)
            .commit()
            .expect("publish durable appends");
        let taken = runner.await.expect("runner task").expect("runner consume");
        assert_eq!(taken.durable.len(), 1);
    }

    fn durable_appends(detail: &str) -> crate::lifecycle::DurableTurnBoundaryAppends {
        match durable_notice(detail) {
            crate::lifecycle::TurnBoundaryDelivery::DurableAppends(appends) => appends,
            _ => unreachable!("durable_notice builds a durable delivery"),
        }
    }

    type RunnerTake = tokio::task::JoinHandle<
        Result<crate::lifecycle::boundary_delivery::TakenBoundaryDelivery, CoreBoundaryStageError>,
    >;

    /// A run whose runner is parked at its first boundary with one durable
    /// delivery (`first`) registered: the claim's publication authority and
    /// the parked runner's take.
    async fn parked_durable_claim(
        state: &TransientTurnContextStateHandle,
        run_id: &RunId,
        first: &str,
    ) -> (crate::lifecycle::CoreBoundaryStageOutput, RunnerTake) {
        let prepare_state = state.clone();
        let prepare_run_id = run_id.clone();
        let first = durable_notice(first);
        let prepare = tokio::spawn(async move {
            prepare_state
                .prepare_active_turn_boundary(&prepare_run_id, first)
                .await
        });
        wait_for_open_durable_request(state).await;
        let runner_state = state.clone();
        let runner_run_id = run_id.clone();
        let runner = tokio::spawn(async move {
            runner_state
                .take_pending_at_exact_boundary(&runner_run_id, BOTH)
                .await
        });
        let stage = prepare
            .await
            .expect("prepare task")
            .expect("parked durable preparation")
            .into_stage_output(None);
        (stage, runner)
    }

    fn notice_bodies(
        taken: &[crate::lifecycle::boundary_delivery::AcceptedDurableTurnAppends],
    ) -> Vec<String> {
        taken
            .iter()
            .map(|accepted| format!("{:?}", accepted.appends.messages()))
            .collect()
    }

    #[tokio::test]
    async fn durable_claim_publishes_its_attached_deliveries_in_attach_order() {
        let state = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let (mut stage, runner) = parked_durable_claim(&state, &run_id, "claim-first").await;
        let first = stage.delivery_witness().cloned().expect("own witness");
        let second = stage
            .attach_durable_delivery(durable_appends("claim-second"))
            .expect("attach to the parked claim");
        let third = stage
            .attach_durable_delivery(durable_appends("claim-third"))
            .expect("attach to the parked claim");
        assert!(!first.same_delivery(&second) && !second.same_delivery(&third));
        assert!(
            !runner.is_finished(),
            "the runner stays parked until the one authority resolves"
        );
        stage.commit().expect("publish the claim");

        let taken = runner.await.expect("runner task").expect("runner consume");
        assert_eq!(taken.durable.len(), 3, "one delivery per input");
        let bodies = notice_bodies(&taken.durable);
        for (index, detail) in ["claim-first", "claim-second", "claim-third"]
            .into_iter()
            .enumerate()
        {
            assert!(
                bodies[index].contains(detail),
                "{detail} at {index}: {bodies:?}"
            );
        }
        for (accepted, witness) in taken.durable.iter().zip([&first, &second, &third]) {
            assert!(accepted.witness.same_delivery(witness));
            assert_eq!(
                witness.outcome(),
                crate::lifecycle::CoreBoundaryDeliveryOutcome::Pending
            );
            assert!(state.record_durable_apply(&accepted.witness));
            assert!(
                !state.record_durable_apply(&accepted.witness),
                "a delivery applies at most once"
            );
        }
        assert_eq!(state.durable_apply_ordinal(), 3);
        // Attached deliveries are the run's own: a discarded image loses
        // every one of them.
        state.discard_uncommitted_durable_deliveries(&run_id);
        for witness in [&first, &second, &third] {
            assert_eq!(
                witness.outcome(),
                crate::lifecycle::CoreBoundaryDeliveryOutcome::Discarded
            );
        }
    }

    #[tokio::test]
    async fn delivery_withdrawn_from_a_parked_claim_is_never_taken_and_the_rest_are() {
        let state = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let (mut stage, runner) = parked_durable_claim(&state, &run_id, "claim-own").await;
        let own = stage.delivery_witness().cloned().expect("own witness");
        let kept = stage
            .attach_durable_delivery(durable_appends("claim-kept"))
            .expect("attach");
        let refused = stage
            .attach_durable_delivery(durable_appends("claim-refused"))
            .expect("attach");
        let last = stage
            .attach_durable_delivery(durable_appends("claim-last"))
            .expect("attach");
        // The holder's own delivery and one attached delivery leave the
        // claim; the claim itself stays.
        stage.withdraw_durable_delivery(&own).expect("withdraw own");
        stage
            .withdraw_durable_delivery(&refused)
            .expect("withdraw attached");
        assert!(
            stage
                .withdraw_durable_delivery(&refused)
                .expect_err("a delivery leaves a claim once")
                .to_string()
                .contains("not part of this parked boundary claim")
        );
        for witness in [&own, &refused] {
            assert_eq!(
                witness.outcome(),
                crate::lifecycle::CoreBoundaryDeliveryOutcome::Withdrawn
            );
        }
        stage.commit().expect("publish what is left");

        let taken = runner.await.expect("runner task").expect("runner consume");
        let bodies = notice_bodies(&taken.durable);
        assert_eq!(bodies.len(), 2, "{bodies:?}");
        assert!(bodies[0].contains("claim-kept") && bodies[1].contains("claim-last"));
        assert!(taken.durable[0].witness.same_delivery(&kept));
        assert!(taken.durable[1].witness.same_delivery(&last));
        assert!(
            !state.record_durable_apply(&refused),
            "a withdrawn delivery can never be applied"
        );
    }

    #[tokio::test]
    async fn aborting_a_durable_claim_withdraws_every_attached_delivery() {
        let state = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let (mut stage, runner) = parked_durable_claim(&state, &run_id, "claim-own").await;
        let own = stage.delivery_witness().cloned().expect("own witness");
        let attached = stage
            .attach_durable_delivery(durable_appends("claim-attached"))
            .expect("attach");
        drop(stage);
        let taken = runner.await.expect("runner task").expect("runner consume");
        assert!(
            taken.durable.is_empty(),
            "an aborted claim publishes nothing"
        );
        for witness in [&own, &attached] {
            assert_eq!(
                witness.outcome(),
                crate::lifecycle::CoreBoundaryDeliveryOutcome::Withdrawn
            );
        }
    }

    #[tokio::test]
    async fn request_only_preparation_takes_no_durable_delivery() {
        let state = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let prepare_state = state.clone();
        let prepare_run_id = run_id.clone();
        let prepare = tokio::spawn(async move {
            prepare_state
                .prepare_active_turn_boundary(
                    &prepare_run_id,
                    request_only(vec![transient_context("request only")]),
                )
                .await
        });
        wait_for_transient_boundary_request(&state).await;
        let runner_state = state.clone();
        let runner_run_id = run_id.clone();
        let runner = tokio::spawn(async move {
            runner_state
                .take_pending_at_exact_boundary(&runner_run_id, BOTH)
                .await
        });
        let mut stage = prepare
            .await
            .expect("prepare task")
            .expect("parked request-only preparation")
            .into_stage_output(None);
        let error = stage
            .attach_durable_delivery(durable_appends("misplaced"))
            .expect_err("a request-only preparation is no durable claim");
        assert!(
            matches!(error, CoreBoundaryStageError::Fault { .. }),
            "{error}"
        );
        stage.commit().expect("publish request-only context");
        let taken = runner.await.expect("runner task").expect("runner consume");
        assert_eq!(taken.request_only.len(), 1);
        assert!(taken.durable.is_empty());
    }

    #[tokio::test]
    async fn waiting_durable_delivery_is_withdrawn_when_the_run_ends_first() {
        let state = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        state
            .take_pending_at_exact_boundary(&run_id, BOTH)
            .await
            .expect("consume first boundary");
        let prepare_state = state.clone();
        let prepare_run_id = run_id.clone();
        let prepare = tokio::spawn(async move {
            prepare_state
                .prepare_active_turn_boundary(&prepare_run_id, durable_notice("too late"))
                .await
        });
        wait_for_next_boundary_durable(&state).await;
        let witness = {
            let lifecycle = state.boundary.lock();
            match &lifecycle.next_boundary_durable {
                Some(RegisteredBoundaryRequest {
                    payload: BoundaryPayload::Durable(deliveries),
                    ..
                }) if deliveries.len() == 1 => deliveries[0].witness.clone(),
                _ => panic!("durable delivery waits for the next boundary"),
            }
        };
        // The model returned final text: the run ends without another boundary.
        drop(guard);
        let error = prepare
            .await
            .expect("prepare task")
            .expect_err("run ended before a boundary opened");
        assert!(error.is_unavailable());
        assert_eq!(
            witness.outcome(),
            crate::lifecycle::CoreBoundaryDeliveryOutcome::Withdrawn
        );
    }

    fn request_only_at_next_boundary(
        contexts: Vec<TurnRequestContext>,
    ) -> crate::lifecycle::TurnBoundaryDelivery {
        crate::lifecycle::TurnBoundaryDelivery::RequestOnlyAtNextBoundary(contexts)
    }

    async fn wait_for_next_boundary_request_only(handle: &TransientTurnContextStateHandle) {
        wait_for_boundary_window(
            handle,
            |lifecycle| lifecycle.next_boundary_request_only.is_some(),
            "request-only next-boundary registration",
        )
        .await;
    }

    /// A request-only delivery that must wait for the run's next boundary:
    /// unlike plain request-only, a closed window does not refuse it; it
    /// attaches when the next boundary opens and reaches exactly that model
    /// request.
    #[tokio::test]
    async fn awaited_request_only_waits_across_a_closed_window_for_the_next_boundary() {
        let state = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        state
            .take_pending_at_exact_boundary(&run_id, BOTH)
            .await
            .expect("consume first boundary");
        // Plain request-only is refused on the closed window.
        let refused = state
            .prepare_active_turn_boundary(&run_id, request_only(vec![transient_context("now")]))
            .await
            .expect_err("closed window");
        assert!(refused.is_unavailable());

        let prepare_state = state.clone();
        let prepare_run_id = run_id.clone();
        let prepare = tokio::spawn(async move {
            prepare_state
                .prepare_active_turn_boundary(
                    &prepare_run_id,
                    request_only_at_next_boundary(vec![transient_context("into notes.md")]),
                )
                .await
        });
        wait_for_next_boundary_request_only(&state).await;
        assert!(!prepare.is_finished(), "it waits, it does not fail");
        // A second awaited request for the same boundary is refused.
        let second = state
            .prepare_active_turn_boundary(
                &run_id,
                request_only_at_next_boundary(vec![transient_context("again")]),
            )
            .await
            .expect_err("one waiting request-only delivery per boundary");
        assert!(second.is_unavailable());

        state
            .open_next_boundary(&run_id)
            .expect("open post-tool boundary");
        let runner_state = state.clone();
        let runner_run_id = run_id.clone();
        let runner = tokio::spawn(async move {
            runner_state
                .take_pending_at_exact_boundary(&runner_run_id, BOTH)
                .await
        });
        prepare
            .await
            .expect("prepare task")
            .expect("parked at the next boundary")
            .into_stage_output(None)
            .commit()
            .expect("publish request context");
        let taken = runner.await.expect("runner task").expect("runner consume");
        assert_eq!(taken.request_only.len(), 1);
        assert!(taken.durable.is_empty(), "never Session state");
    }

    #[tokio::test]
    async fn awaited_request_only_is_withdrawn_when_the_run_ends_first() {
        let state = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        state
            .take_pending_at_exact_boundary(&run_id, BOTH)
            .await
            .expect("consume first boundary");
        let prepare_state = state.clone();
        let prepare_run_id = run_id.clone();
        let prepare = tokio::spawn(async move {
            prepare_state
                .prepare_active_turn_boundary(
                    &prepare_run_id,
                    request_only_at_next_boundary(vec![transient_context("too late")]),
                )
                .await
        });
        wait_for_next_boundary_request_only(&state).await;
        // The model returned final text: the run ends without another boundary.
        drop(guard);
        let error = prepare
            .await
            .expect("prepare task")
            .expect_err("run ended before a boundary opened");
        assert!(error.is_unavailable());
        assert!(!state.has_waiting_delivery_for_test());
    }

    #[tokio::test]
    async fn awaited_request_only_without_an_active_run_is_unavailable() {
        let state = TransientTurnContextStateHandle::new();
        let error = state
            .prepare_active_turn_boundary(
                &RunId::new(),
                request_only_at_next_boundary(vec![transient_context("nobody")]),
            )
            .await
            .expect_err("no active run");
        assert!(error.is_unavailable());
    }

    #[tokio::test]
    async fn committed_but_untaken_durable_delivery_is_withdrawn_when_the_runner_drops() {
        let state = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let prepare_state = state.clone();
        let prepare_run_id = run_id.clone();
        let prepare = tokio::spawn(async move {
            prepare_state
                .prepare_active_turn_boundary(&prepare_run_id, durable_notice("hard cancel"))
                .await
        });
        wait_for_open_durable_request(&state).await;
        let runner_state = state.clone();
        let runner_run_id = run_id.clone();
        let runner = tokio::spawn(async move {
            runner_state
                .take_pending_at_exact_boundary(&runner_run_id, BOTH)
                .await
        });
        let stage = prepare
            .await
            .expect("prepare task")
            .expect("parked durable preparation")
            .into_stage_output(None);
        let witness = stage.delivery_witness().cloned().expect("durable witness");
        // A hard cancel drops the runner's future while it is parked.
        runner.abort();
        let _ = runner.await;
        assert_eq!(
            witness.outcome(),
            crate::lifecycle::CoreBoundaryDeliveryOutcome::Withdrawn
        );
        assert!(
            stage.commit().is_err(),
            "publication after the runner left is stale"
        );
    }

    /// How long a row lets a parked runner show that it stays parked for a
    /// delivery it holds.
    const RUNNER_STAYS_AT_THE_BOUNDARY: std::time::Duration = std::time::Duration::from_millis(100);

    /// Waits until the runner's take did one of two things: decided to keep
    /// its boundary for an acknowledged delivery (the count moved past
    /// `waits_before`), or returned. `true` for the first.
    async fn runner_keeps_the_boundary_for_an_announcement<T>(
        state: &TransientTurnContextStateHandle,
        runner: &tokio::task::JoinHandle<T>,
        waits_before: u64,
    ) -> bool {
        for _ in 0..100_000 {
            if state.pending_admission_waits_entered_for_test() > waits_before {
                return !runner.is_finished();
            }
            if runner.is_finished() {
                return false;
            }
            tokio::task::yield_now().await;
        }
        panic!("the runner neither kept its boundary nor returned");
    }

    fn spawn_runner_take(
        state: &TransientTurnContextStateHandle,
        run_id: &RunId,
        acceptance: crate::lifecycle::boundary_delivery::BoundaryDeliveryAcceptance,
    ) -> tokio::task::JoinHandle<
        Result<crate::lifecycle::boundary_delivery::TakenBoundaryDelivery, CoreBoundaryStageError>,
    > {
        let state = state.clone();
        let run_id = run_id.clone();
        tokio::spawn(async move {
            state
                .take_pending_at_exact_boundary(&run_id, acceptance)
                .await
        })
    }

    #[tokio::test]
    async fn boundary_stays_open_for_an_announced_delivery_until_it_registers() {
        let state = TransientTurnContextStateHandle::new();
        let admissions = PendingBoundaryAdmissions::new();
        state.bind_pending_boundary_admissions(admissions.clone());
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        // The runtime acknowledged a durable delivery whose preparation has
        // not reached the coordinator.
        let announced = admissions.announce();
        let runner = spawn_runner_take(&state, &run_id, BOTH);
        assert!(
            runner_keeps_the_boundary_for_an_announcement(&state, &runner, 0).await,
            "the boundary stays open while the acknowledged delivery has not registered"
        );

        let prepare_state = state.clone();
        let prepare_run_id = run_id.clone();
        let prepare = tokio::spawn(async move {
            prepare_state
                .prepare_active_turn_boundary(&prepare_run_id, durable_notice("acknowledged"))
                .await
        });
        let stage = prepare
            .await
            .expect("prepare task")
            .expect("the runner parks with the delivery it waited for")
            .into_stage_output(None);
        drop(announced);
        let witness = stage.delivery_witness().cloned().expect("durable witness");
        stage.commit().expect("publish durable appends");
        runner.await.expect("runner task").expect("runner consume");
        assert!(
            state.record_durable_apply(&witness),
            "the delivery the boundary waited for reached the runner"
        );
    }

    #[tokio::test]
    async fn boundary_closes_once_the_announcement_ends_without_a_registration() {
        let state = TransientTurnContextStateHandle::new();
        let admissions = PendingBoundaryAdmissions::new();
        state.bind_pending_boundary_admissions(admissions.clone());
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let announced = admissions.announce();
        let runner = spawn_runner_take(&state, &run_id, BOTH);
        assert!(
            runner_keeps_the_boundary_for_an_announcement(&state, &runner, 0).await,
            "the boundary stays open while the announcement stands"
        );
        // The delivery's work ended without a preparation (it took its
        // queued turn, or was recalled).
        drop(announced);
        let taken = tokio::time::timeout(std::time::Duration::from_secs(5), runner)
            .await
            .expect("the boundary closes once no announcement stands")
            .expect("runner task")
            .expect("runner consume");
        assert!(taken.request_only.is_empty());
        assert!(!state.has_registered_durable_for_test());
    }

    #[tokio::test(start_paused = true)]
    async fn boundary_wait_for_an_announced_delivery_outlasts_its_warnings() {
        let state = TransientTurnContextStateHandle::new();
        let admissions = PendingBoundaryAdmissions::new();
        state.bind_pending_boundary_admissions(admissions.clone());
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let announced = admissions.announce();
        let runner = spawn_runner_take(&state, &run_id, BOTH);
        // Far beyond the first warning and several repeats: the boundary is
        // reported as still open, and it stays open.
        tokio::time::sleep(
            PENDING_ADMISSION_WAIT_WARNS_AFTER + PENDING_ADMISSION_WAIT_WARNS_EVERY * 4,
        )
        .await;
        assert!(
            !runner.is_finished(),
            "no time limit closes a boundary on an acknowledged delivery"
        );
        drop(announced);
        tokio::time::timeout(std::time::Duration::from_secs(5), runner)
            .await
            .expect("the boundary closes once no announcement stands")
            .expect("runner task")
            .expect("runner consume");
    }

    #[tokio::test]
    async fn unbound_or_unannounced_boundary_closes_at_once() {
        // Unbound: no runtime announces to this coordinator.
        let unbound = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let _guard = unbound
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            unbound.take_pending_at_exact_boundary(&run_id, BOTH),
        )
        .await
        .expect("an unbound boundary never waits")
        .expect("runner consume");

        // Bound, with an announcement that ended before the boundary.
        let state = TransientTurnContextStateHandle::new();
        let admissions = PendingBoundaryAdmissions::new();
        state.bind_pending_boundary_admissions(admissions.clone());
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        drop(admissions.announce());
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            state.take_pending_at_exact_boundary(&run_id, BOTH),
        )
        .await
        .expect("a boundary with no announcement outstanding never waits")
        .expect("runner consume");
    }

    #[tokio::test]
    async fn announcement_in_another_cell_does_not_hold_the_boundary() {
        let state = TransientTurnContextStateHandle::new();
        let bound = PendingBoundaryAdmissions::new();
        state.bind_pending_boundary_admissions(bound);
        // Another registration's cell: its announcements are not this
        // actor's, and a later binding does not replace the first one.
        let other = PendingBoundaryAdmissions::new();
        state.bind_pending_boundary_admissions(other.clone());
        let _announced_elsewhere = other.announce();
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            state.take_pending_at_exact_boundary(&run_id, BOTH),
        )
        .await
        .expect("an announcement in another cell holds no boundary of this actor")
        .expect("runner consume");
        assert_eq!(state.pending_admission_waits_entered_for_test(), 0);
    }

    #[tokio::test]
    async fn request_only_boundary_does_not_wait_for_an_announced_delivery() {
        let state = TransientTurnContextStateHandle::new();
        let admissions = PendingBoundaryAdmissions::new();
        state.bind_pending_boundary_admissions(admissions.clone());
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let _announced = admissions.announce();
        // An extraction or noncommitting boundary takes no durable delivery,
        // so it has nothing to wait for.
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            state.take_pending_at_exact_boundary(&run_id, REQUEST_ONLY),
        )
        .await
        .expect("a request-only boundary never waits for a durable delivery")
        .expect("extraction boundary");
    }

    #[tokio::test]
    async fn registered_delivery_parks_the_runner_while_another_announcement_stands() {
        let state = TransientTurnContextStateHandle::new();
        let admissions = PendingBoundaryAdmissions::new();
        state.bind_pending_boundary_admissions(admissions.clone());
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let prepare_state = state.clone();
        let prepare_run_id = run_id.clone();
        let prepare = tokio::spawn(async move {
            prepare_state
                .prepare_active_turn_boundary(&prepare_run_id, durable_notice("holder"))
                .await
        });
        wait_for_open_durable_request(&state).await;
        // A later delivery was acknowledged and waits behind the registered
        // one: its announcement must not keep the runner from parking, or
        // the registered delivery could never be published.
        let _later = admissions.announce();
        let runner = spawn_runner_take(&state, &run_id, BOTH);
        let stage = tokio::time::timeout(std::time::Duration::from_secs(5), prepare)
            .await
            .expect("the runner parks with the registered delivery")
            .expect("prepare task")
            .expect("parked durable preparation")
            .into_stage_output(None);
        let witness = stage.delivery_witness().cloned().expect("durable witness");
        stage.commit().expect("publish durable appends");
        runner.await.expect("runner task").expect("runner consume");
        assert!(state.record_durable_apply(&witness));
    }

    /// The runner of `run_id` parks with one request-only delivery alone.
    /// Returns that delivery's unpublished authority and the runner's task.
    async fn park_on_request_only_alone(
        state: &TransientTurnContextStateHandle,
        run_id: &RunId,
        acceptance: crate::lifecycle::boundary_delivery::BoundaryDeliveryAcceptance,
    ) -> (
        crate::lifecycle::CoreBoundaryStageOutput,
        tokio::task::JoinHandle<
            Result<
                crate::lifecycle::boundary_delivery::TakenBoundaryDelivery,
                CoreBoundaryStageError,
            >,
        >,
    ) {
        let prepare_state = state.clone();
        let prepare_run_id = run_id.clone();
        let prepare = tokio::spawn(async move {
            prepare_state
                .prepare_active_turn_boundary(
                    &prepare_run_id,
                    request_only(vec![transient_context("context")]),
                )
                .await
        });
        wait_for_boundary_window(
            state,
            |lifecycle| {
                matches!(
                    &lifecycle.window,
                    TransientTurnContextBoundaryWindow::Open {
                        request_only: Some(_),
                        ..
                    }
                )
            },
            "request-only boundary registration",
        )
        .await;
        let runner = spawn_runner_take(state, run_id, acceptance);
        let stage = prepare
            .await
            .expect("prepare task")
            .expect("the runner parks with the request-only delivery")
            .into_stage_output(None);
        (stage, runner)
    }

    fn spawn_durable_prepare(
        state: &TransientTurnContextStateHandle,
        run_id: &RunId,
        detail: &'static str,
    ) -> tokio::task::JoinHandle<Result<PreparedTransientTurnContextBoundary, CoreBoundaryStageError>>
    {
        let state = state.clone();
        let run_id = run_id.clone();
        tokio::spawn(async move {
            state
                .prepare_active_turn_boundary(&run_id, durable_notice(detail))
                .await
        })
    }

    #[tokio::test]
    async fn durable_delivery_registered_during_a_request_only_park_joins_that_boundary() {
        let state = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let (context_stage, runner) = park_on_request_only_alone(&state, &run_id, BOTH).await;

        // The request's input is not fixed while the runner is parked, so a
        // durable delivery registered now is parked with it at once.
        let durable_stage = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            spawn_durable_prepare(&state, &run_id, "during the park"),
        )
        .await
        .expect("the delivery joins the boundary the runner is parked at")
        .expect("prepare task")
        .expect("parked durable preparation")
        .into_stage_output(None);
        assert!(
            !state.has_registered_durable_for_test(),
            "the delivery does not wait for the next boundary"
        );
        let witness = durable_stage
            .delivery_witness()
            .cloned()
            .expect("durable witness");

        // The park waits for every delivery it holds.
        context_stage.commit().expect("publish request context");
        let mut runner = runner;
        assert!(
            tokio::time::timeout(RUNNER_STAYS_AT_THE_BOUNDARY, &mut runner)
                .await
                .is_err(),
            "the park lasts until the durable delivery is published too"
        );
        durable_stage.commit().expect("publish durable appends");
        let taken = runner.await.expect("runner task").expect("runner consume");
        assert_eq!(taken.request_only.len(), 1);
        assert!(
            state.record_durable_apply(&witness),
            "the durable delivery reached the runner with the request-only context"
        );
    }

    #[tokio::test]
    async fn request_only_park_outlasts_its_publication_for_an_announced_durable_delivery() {
        let state = TransientTurnContextStateHandle::new();
        let admissions = PendingBoundaryAdmissions::new();
        state.bind_pending_boundary_admissions(admissions.clone());
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let (context_stage, runner) = park_on_request_only_alone(&state, &run_id, BOTH).await;

        // A durable delivery is acknowledged during the park; its
        // preparation has not reached the coordinator when the request-only
        // delivery is published.
        let announced = admissions.announce();
        context_stage.commit().expect("publish request context");
        assert!(
            runner_keeps_the_boundary_for_an_announcement(&state, &runner, 0).await,
            "the park does not end while the acknowledged delivery has not registered"
        );

        let durable_stage = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            spawn_durable_prepare(&state, &run_id, "announced during the park"),
        )
        .await
        .expect("the delivery joins the boundary the runner is parked at")
        .expect("prepare task")
        .expect("parked durable preparation")
        .into_stage_output(None);
        drop(announced);
        let witness = durable_stage
            .delivery_witness()
            .cloned()
            .expect("durable witness");
        durable_stage.commit().expect("publish durable appends");
        let taken = runner.await.expect("runner task").expect("runner consume");
        assert_eq!(taken.request_only.len(), 1);
        assert!(state.record_durable_apply(&witness));
    }

    #[tokio::test]
    async fn request_only_park_ends_once_the_announcement_ends_without_a_registration() {
        let state = TransientTurnContextStateHandle::new();
        let admissions = PendingBoundaryAdmissions::new();
        state.bind_pending_boundary_admissions(admissions.clone());
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let (context_stage, runner) = park_on_request_only_alone(&state, &run_id, BOTH).await;
        let announced = admissions.announce();
        context_stage.commit().expect("publish request context");
        assert!(
            runner_keeps_the_boundary_for_an_announcement(&state, &runner, 0).await,
            "the park does not end while the announcement stands"
        );
        // The delivery's work ended without a preparation.
        drop(announced);
        let taken = tokio::time::timeout(std::time::Duration::from_secs(5), runner)
            .await
            .expect("the park ends once no announcement stands")
            .expect("runner task")
            .expect("runner consume");
        assert_eq!(taken.request_only.len(), 1);
    }

    #[tokio::test]
    async fn extraction_park_takes_no_durable_delivery_and_waits_for_none() {
        let state = TransientTurnContextStateHandle::new();
        let admissions = PendingBoundaryAdmissions::new();
        state.bind_pending_boundary_admissions(admissions.clone());
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let (context_stage, runner) =
            park_on_request_only_alone(&state, &run_id, REQUEST_ONLY).await;

        // An extraction or noncommitting boundary writes no Session state:
        // a durable delivery registered during its park waits for the next
        // boundary, and an announcement does not keep the park.
        let _announced = admissions.announce();
        let durable = spawn_durable_prepare(&state, &run_id, "not at an extraction boundary");
        wait_for_next_boundary_durable(&state).await;
        context_stage.commit().expect("publish request context");
        let taken = tokio::time::timeout(std::time::Duration::from_secs(5), runner)
            .await
            .expect("an extraction park ends on its request-only delivery")
            .expect("runner task")
            .expect("runner consume");
        assert_eq!(taken.request_only.len(), 1);
        assert!(
            state.has_registered_durable_for_test(),
            "the durable delivery still waits for the next boundary"
        );
        durable.abort();
    }

    #[tokio::test]
    async fn park_with_a_durable_delivery_does_not_wait_for_an_announcement() {
        let state = TransientTurnContextStateHandle::new();
        let admissions = PendingBoundaryAdmissions::new();
        state.bind_pending_boundary_admissions(admissions.clone());
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let prepare = spawn_durable_prepare(&state, &run_id, "holder");
        wait_for_open_durable_request(&state).await;
        let runner = spawn_runner_take(&state, &run_id, BOTH);
        let stage = prepare
            .await
            .expect("prepare task")
            .expect("parked durable preparation")
            .into_stage_output(None);
        // A park that holds a durable delivery ends with that delivery's
        // resolution, published or not: a later announcement belongs to the
        // next boundary.
        let _later = admissions.announce();
        stage.abort().expect("abort durable appends");
        tokio::time::timeout(std::time::Duration::from_secs(5), runner)
            .await
            .expect("the park ends on its durable delivery's resolution")
            .expect("runner task")
            .expect("runner consume");
    }

    #[tokio::test]
    async fn request_only_acceptance_refuses_a_durable_delivery_before_parking() {
        let state = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let prepare_state = state.clone();
        let prepare_run_id = run_id.clone();
        let prepare = tokio::spawn(async move {
            prepare_state
                .prepare_active_turn_boundary(&prepare_run_id, durable_notice("extraction"))
                .await
        });
        wait_for_open_durable_request(&state).await;
        let taken = state
            .take_pending_at_exact_boundary(&run_id, REQUEST_ONLY)
            .await
            .expect("extraction boundary");
        assert!(taken.durable.is_empty());
        let error = prepare
            .await
            .expect("prepare task")
            .expect_err("extraction boundary refuses durable appends");
        assert!(error.is_unavailable());
    }

    #[tokio::test]
    async fn request_only_steer_is_not_displaced_by_a_waiting_durable_delivery() {
        let state = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let _guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        state
            .take_pending_at_exact_boundary(&run_id, BOTH)
            .await
            .expect("consume first boundary");
        let durable_state = state.clone();
        let durable_run_id = run_id.clone();
        let durable = tokio::spawn(async move {
            durable_state
                .prepare_active_turn_boundary(&durable_run_id, durable_notice("waits"))
                .await
        });
        wait_for_next_boundary_durable(&state).await;

        // While the model streams a request-only steer keeps today's rule: a
        // closed window is Unavailable (queued fallback), not a follow-up
        // caused by the waiting durable delivery.
        let closed = state
            .prepare_active_turn_boundary(&run_id, request_only(vec![transient_context("early")]))
            .await
            .expect_err("closed window");
        assert!(closed.is_unavailable());

        state
            .open_next_boundary(&run_id)
            .expect("open post-tool boundary");
        wait_for_open_durable_request(&state).await;
        let request_state = state.clone();
        let request_run_id = run_id.clone();
        let request = tokio::spawn(async move {
            request_state
                .prepare_active_turn_boundary(
                    &request_run_id,
                    request_only(vec![transient_context("peer steer")]),
                )
                .await
        });
        wait_for_transient_boundary_request(&state).await;
        let runner_state = state.clone();
        let runner_run_id = run_id.clone();
        let runner = tokio::spawn(async move {
            runner_state
                .take_pending_at_exact_boundary(&runner_run_id, BOTH)
                .await
        });
        let request = request
            .await
            .expect("request task")
            .expect("request-only preparation parks beside the durable one");
        let durable = durable
            .await
            .expect("durable task")
            .expect("durable preparation parks");
        request
            .into_stage_output(None)
            .commit()
            .expect("publish request-only context");
        assert!(
            !runner.is_finished(),
            "the runner waits for every registered preparation"
        );
        durable
            .into_stage_output(None)
            .commit()
            .expect("publish durable appends");
        let taken = runner.await.expect("runner task").expect("runner consume");
        assert_eq!(taken.request_only.len(), 1);
        assert_eq!(taken.durable.len(), 1);
    }

    #[tokio::test]
    async fn discarded_images_mark_only_the_applied_deliveries_they_lost() {
        let state = TransientTurnContextStateHandle::new();
        let run_id = RunId::new();
        let guard = state
            .begin_boundary_run(run_id.clone())
            .expect("open boundary");
        let mut witnesses = Vec::new();
        for detail in ["first", "second"] {
            let prepare_state = state.clone();
            let prepare_run_id = run_id.clone();
            let delivery = durable_notice(detail);
            let prepare = tokio::spawn(async move {
                prepare_state
                    .prepare_active_turn_boundary(&prepare_run_id, delivery)
                    .await
            });
            wait_for_open_durable_request(&state).await;
            let runner_state = state.clone();
            let runner_run_id = run_id.clone();
            let runner = tokio::spawn(async move {
                runner_state
                    .take_pending_at_exact_boundary(&runner_run_id, BOTH)
                    .await
            });
            prepare
                .await
                .expect("prepare task")
                .expect("parked")
                .into_stage_output(None)
                .commit()
                .expect("commit");
            let accepted = runner
                .await
                .expect("runner task")
                .expect("take")
                .durable
                .pop()
                .expect("durable");
            assert!(state.record_durable_apply(&accepted.witness));
            witnesses.push(accepted.witness);
            state.open_next_boundary(&run_id).expect("next boundary");
        }
        // A compaction rollback captured after the first apply.
        state.discard_durable_deliveries_applied_after(1);
        assert_eq!(
            witnesses[0].outcome(),
            crate::lifecycle::CoreBoundaryDeliveryOutcome::Applied
        );
        assert_eq!(
            witnesses[1].outcome(),
            crate::lifecycle::CoreBoundaryDeliveryOutcome::Discarded
        );
        drop(guard);
        // The owning service resyncs the uncommitted image of the run.
        state.discard_uncommitted_durable_deliveries(&RunId::new());
        assert_eq!(
            witnesses[0].outcome(),
            crate::lifecycle::CoreBoundaryDeliveryOutcome::Applied,
            "another run's discard never touches this run"
        );
        state.discard_uncommitted_durable_deliveries(&run_id);
        assert_eq!(
            witnesses[0].outcome(),
            crate::lifecycle::CoreBoundaryDeliveryOutcome::Discarded
        );
    }

    fn block_assistant_text(message: &BlockAssistantMessage) -> String {
        message
            .blocks
            .iter()
            .filter_map(|block| match block {
                AssistantBlock::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Reducer tests enter through the same proof shape as persistent
    /// ingestion: a metadata-only anchor is staged first, then a canonical
    /// blob-backed event is applied. Blob bytes are verified in
    /// PersistentSessionService tests; this helper tests only reducer ownership.
    fn append_staged_user_image(
        session: &mut Session,
        event: &RealtimeTranscriptEvent,
    ) -> RealtimeTranscriptApplyOutcome {
        let RealtimeTranscriptEvent::UserContentFinal {
            idempotency_key,
            item_id,
            previous_item_id,
            content_index,
            content,
        } = event
        else {
            panic!("test helper requires user content final")
        };
        let [ContentBlock::Image { media_type, data }] = content.as_slice() else {
            panic!("test helper requires exactly one image")
        };
        let media_type = crate::image_generation::MediaType::canonical_str(media_type);
        let blob_id = match data {
            crate::types::ImageData::Inline { data } => {
                crate::blob::content_blob_id(&media_type, data)
            }
            crate::types::ImageData::Blob { blob_id } => blob_id.clone(),
        };
        let pending = crate::PendingRealtimeUserContentBlob {
            idempotency_key: idempotency_key.clone(),
            item_id: item_id.clone(),
            previous_item_id: previous_item_id.clone(),
            content_index: *content_index,
            blob_id,
            media_type,
        };
        assert_eq!(
            session
                .stage_pending_realtime_user_content_blob(pending.clone())
                .expect("test pending anchor should stage"),
            crate::generated::session_document::RealtimeUserContentBlobStageDisposition::StageNew
        );
        session.append_realtime_transcript_event(pending.canonical_event())
    }

    fn runtime_notice_origin_wire(session_id: &crate::types::SessionId) -> serde_json::Value {
        serde_json::json!({
            "session_id": session_id,
            "run_id": crate::lifecycle::RunId::new(),
            "input_id": crate::lifecycle::InputId::new(),
            "append_ordinal": 3,
        })
    }

    #[test]
    fn durable_notice_origin_roundtrips_without_changing_content_digest() {
        let base = crate::types::SystemNoticeMessage::new(
            crate::types::SystemNoticeKind::Generic,
            "  exact\nnotice  ",
        );
        let mut wire = serde_json::to_value(&base).unwrap();
        let origin = runtime_notice_origin_wire(&crate::types::SessionId::new());
        wire["runtime_origin"] = origin.clone();
        let decoded: crate::types::SystemNoticeMessage = serde_json::from_value(wire).unwrap();
        let roundtrip = serde_json::to_value(&decoded).unwrap();
        assert_eq!(
            roundtrip["runtime_origin"], origin,
            "canonical notice preserves exact provenance"
        );
        assert_eq!(
            decoded.model_projection_text(),
            base.model_projection_text()
        );
        assert_eq!(
            transcript_messages_digest(&[Message::SystemNotice(base.clone())]).unwrap(),
            transcript_messages_digest(&[Message::SystemNotice(decoded)]).unwrap(),
            "construction provenance is not semantic content",
        );
        let legacy: crate::types::SystemNoticeMessage =
            serde_json::from_value(serde_json::to_value(base).unwrap()).unwrap();
        assert!(
            serde_json::to_value(legacy)
                .unwrap()
                .get("runtime_origin")
                .is_none()
        );
    }

    /// Known answer for the revision of a transcript that holds an incoming
    /// peer message notice. The literal is the revision of the transcript
    /// without correlation ids, computed before the fields existed (the
    /// canonical form a 0.9.3 reader computes), and the same transcript with
    /// a delivery id, an `in_reply_to` or both digests to it, so a reader
    /// that drops the fields computes the revision this version stores.
    #[test]
    fn peer_message_notice_revision_matches_the_known_answer_with_or_without_correlation_ids() {
        const REVISION_WITHOUT_DELIVERY_ID: &str =
            "sha256:30ab944fbe82dea6d5b0656daeb606271418d5ae97de750fef40f8f0f3ddfb94";
        let transcript =
            |delivery_id: Option<crate::interaction::InteractionId>,
             in_reply_to: Option<crate::interaction::InteractionId>| {
                vec![
                    Message::User(crate::types::UserMessage::text("hello".to_string())),
                    Message::SystemNotice(crate::types::SystemNoticeMessage::with_block(
                        crate::types::SystemNoticeKind::Comms,
                        Some("Peer message".to_string()),
                        crate::types::SystemNoticeBlock::Comms {
                            kind: crate::types::CommsNoticeKind::Message,
                            direction: crate::types::SystemNoticeDirection::Incoming,
                            peer: Some(crate::types::SystemNoticePeer {
                                id: crate::comms::PeerId::from_uuid(uuid::Uuid::from_u128(0x5eed)),
                                display_name: Some("sender".to_string()),
                            }),
                            sender_taint: None,
                            request_id: None,
                            intent: None,
                            status: None,
                            summary: Some("Peer message".to_string()),
                            payload: None,
                            content: vec![crate::types::ContentBlock::Text {
                                text: "please look at this".to_string(),
                            }],
                            delivery_id,
                            in_reply_to,
                        },
                    )),
                ]
            };
        let delivery_id = Some(crate::interaction::InteractionId(uuid::Uuid::from_u128(77)));
        let in_reply_to = Some(crate::interaction::InteractionId(uuid::Uuid::from_u128(78)));
        for (label, messages) in [
            ("without correlation ids", transcript(None, None)),
            ("with a delivery id", transcript(delivery_id, None)),
            ("with an in_reply_to", transcript(None, in_reply_to)),
            ("with both", transcript(delivery_id, in_reply_to)),
        ] {
            assert_eq!(
                transcript_messages_digest(&messages).unwrap(),
                REVISION_WITHOUT_DELIVERY_ID,
                "transcript digest {label}"
            );
            let mut session = Session::new();
            for message in messages.iter().cloned() {
                session.push(message);
            }
            assert_eq!(
                session.transcript_revision().unwrap(),
                REVISION_WITHOUT_DELIVERY_ID,
                "head revision {label}"
            );
            assert_eq!(
                canonical_transcript_prefix_identity(&messages).unwrap().0,
                REVISION_WITHOUT_DELIVERY_ID,
                "canonical prefix identity {label}"
            );
        }
    }

    #[test]
    fn generic_rewrite_cannot_copy_runtime_notice_origin() {
        let mut session = Session::new();
        let mut wire = serde_json::to_value(crate::types::SystemNoticeMessage::new(
            crate::types::SystemNoticeKind::Generic,
            "canonical notice",
        ))
        .unwrap();
        wire["runtime_origin"] = runtime_notice_origin_wire(session.id());
        let notice: crate::types::SystemNoticeMessage =
            serde_json::from_value(wire.clone()).unwrap();
        session.push(Message::SystemNotice(notice));
        wire["body"] = serde_json::json!("caller replacement");
        let replacement: crate::types::SystemNoticeMessage = serde_json::from_value(wire).unwrap();
        let revision = session.transcript_revision().unwrap();
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::SystemNotice(replacement)],
                TranscriptRewriteReason::new("edit notice"),
                None,
                Some(revision),
            )
            .expect("ordinary rewrite is permitted");
        let Message::SystemNotice(rewritten) = &session.messages()[0] else {
            panic!("rewritten notice");
        };
        assert_eq!(rewritten.body.as_deref(), Some("caller replacement"));
        assert!(
            serde_json::to_value(rewritten)
                .unwrap()
                .get("runtime_origin")
                .is_none(),
            "generic replacement cannot manufacture a runtime application"
        );
    }

    #[test]
    fn forked_runtime_notice_keeps_its_source_session_scope() {
        let mut session = Session::new();
        let mut wire = serde_json::to_value(crate::types::SystemNoticeMessage::new(
            crate::types::SystemNoticeKind::Generic,
            "parent notice",
        ))
        .unwrap();
        let origin = runtime_notice_origin_wire(session.id());
        wire["runtime_origin"] = origin.clone();
        session.push(Message::SystemNotice(serde_json::from_value(wire).unwrap()));

        let fork = session.fork();
        let Message::SystemNotice(notice) = &fork.messages()[0] else {
            panic!("fork retained the canonical parent notice");
        };
        let inherited = notice.runtime_origin.as_ref().expect("original provenance");
        assert_eq!(&inherited.session_id, session.id());
        assert_ne!(&inherited.session_id, fork.id());
        assert_eq!(serde_json::to_value(inherited).unwrap(), origin);
    }

    #[test]
    fn transcript_digest_is_content_addressed() {
        let base_time = crate::types::message_timestamp_now();
        let stamped = vec![
            Message::User(UserMessage::text("turn one".to_string())),
            Message::BlockAssistant(BlockAssistantMessage {
                blocks: vec![AssistantBlock::Text {
                    text: "answer one".to_string(),
                    meta: None,
                }],
                stop_reason: Some(StopReason::EndTurn),
                identity: crate::types::TranscriptMessageIdentity {
                    realtime_origin: None,
                    interaction_id: None,
                    run_id: Some(crate::lifecycle::RunId::new()),
                    objective_id: None,
                    turn_input: None,
                    requester: None,
                },
                created_at: base_time,
                assistant_message_id: None,
            }),
        ];
        let mut restamped = stamped.clone();
        for message in &mut restamped {
            match message {
                Message::User(user) => {
                    user.created_at = base_time + chrono::Duration::hours(2);
                }
                Message::BlockAssistant(assistant) => {
                    assistant.identity = crate::types::TranscriptMessageIdentity {
                        realtime_origin: None,
                        interaction_id: None,
                        run_id: Some(crate::lifecycle::RunId::new()),
                        objective_id: None,
                        turn_input: None,
                        requester: None,
                    };
                    assistant.created_at = base_time + chrono::Duration::hours(2);
                }
                _ => {}
            }
        }
        assert_eq!(
            transcript_messages_digest(&stamped).expect("digest"),
            transcript_messages_digest(&restamped).expect("digest"),
            "bookkeeping variance must not fork the transcript revision"
        );

        let mut content_changed = stamped.clone();
        if let Message::User(user) = &mut content_changed[0] {
            user.content = vec![ContentBlock::Text {
                text: "a different turn".to_string(),
            }];
        }
        assert_ne!(
            transcript_messages_digest(&stamped).expect("digest"),
            transcript_messages_digest(&content_changed).expect("digest"),
            "content changes must fork the transcript revision"
        );
    }

    #[test]
    fn public_generic_rewrite_api_rejects_typed_compaction_semantic() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("old context")));
        let error = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::typed_compaction_for_test(0, 1),
                vec![Message::User(UserMessage::compaction_summary("summary"))],
                TranscriptRewriteReason::new("anything"),
                None,
                None,
            )
            .unwrap_err();
        assert!(matches!(
            error,
            TranscriptEditError::InvalidTranscriptShape(_)
        ));
        assert_eq!(session.messages().len(), 1);
    }

    #[test]
    fn compaction_witness_authorizes_only_the_exact_validated_rebuild() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("old context one")));
        session.push(Message::User(UserMessage::text("old context two")));
        let validated = vec![Message::User(UserMessage::compaction_summary(
            "validated summary",
        ))];
        let authority = crate::agent::compact::ValidatedCompactionRewrite::for_test(
            session.messages(),
            &validated,
        )
        .unwrap();
        let error = session
            .replace_messages_for_compaction_internal(
                vec![Message::User(UserMessage::compaction_summary(
                    "substituted summary",
                ))],
                &authority,
            )
            .unwrap_err();
        assert!(matches!(
            error,
            TranscriptEditError::InvalidTranscriptShape(_)
        ));
        assert_eq!(session.messages().len(), 2);
    }

    /// Whole-span digest reuse pin: the commit seam may substitute the
    /// already-held whole-document digests ONLY when the selection is the
    /// entire transcript. A partial-span rewrite must keep recording genuine
    /// O(span) digests — flip the reuse condition to `start == 0` alone and
    /// this fails (the recorded span digest would wrongly be the whole
    /// transcript's).
    #[test]
    fn partial_span_rewrite_records_span_digests_not_whole_document_digests() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("m-0")));
        session.push(Message::User(UserMessage::text("m-1")));
        session.push(Message::User(UserMessage::text("m-2")));
        let original = session.messages().to_vec();
        let whole_before = session.transcript_content_digest().unwrap();
        let replacement = vec![Message::User(UserMessage::text("m-1-rewritten"))];
        let commit = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                replacement.clone(),
                TranscriptRewriteReason::new("unit-test"),
                Some("unit-test".to_string()),
                None,
            )
            .unwrap();
        assert_eq!(
            commit.original_span_digest,
            transcript_messages_digest(&original[1..2]).unwrap(),
            "partial-span original digest must cover exactly the selected span"
        );
        assert_ne!(commit.original_span_digest, whole_before);
        assert_eq!(
            commit.replacement_digest,
            transcript_messages_digest(&replacement).unwrap(),
            "partial-span replacement digest must cover exactly the replacement"
        );
        assert_ne!(commit.replacement_digest, commit.revision);
        // The graph the commit installed must survive the full validator —
        // in particular `validate_transcript_rewrite_record`'s span/prefix/
        // suffix relations over these exact digests.
        let state = session.transcript_history_state().unwrap().unwrap();
        validate_transcript_history_state(&state).unwrap();
    }

    /// A cosmetic synthetic-notice refresh may never rewrite bytes inside an
    /// audited endpoint. Refuse it atomically at the mechanical mutation seam
    /// instead of allowing a graph/live divergence that only the next save or
    /// rewrite discovers.
    ///
    /// The refusable shape is a notice that is BOTH strippable (at or beyond
    /// the committed durable-row boundary) and inside the audited prefix: a
    /// notice retained below the boundary changes no audited byte, which is
    /// the separate `..._appends_beside_audited_prefix_notice` case. Sessions
    /// reach this shape whenever the accumulator loses its committed witness
    /// while the graph stays: `preflight_durable_fork_blobs` resolves its
    /// in-place scan at index 0 and does exactly that.
    #[test]
    fn synthetic_notice_refresh_inside_audited_prefix_fails_before_mutation() {
        use crate::types::{SystemNoticeKind, SystemNoticeMessage};

        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("u-0")));
        session.push(Message::User(UserMessage::text("u-1")));
        // A synthetic refresh notice INSIDE the window later mutations retain.
        session
            .replace_synthetic_notices(
                SystemNoticeKind::McpPending,
                vec![Message::SystemNotice(SystemNoticeMessage::new(
                    SystemNoticeKind::McpPending,
                    "pending v1",
                ))],
            )
            .expect("initial notice install");
        // First audited rewrite creates the graph; its endpoint body retains
        // the notice at index 2.
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("u-0-rewritten"))],
                TranscriptRewriteReason::new("unit-test"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("first rewrite commits");
        // Ordinary append, then an attempted refresh that would move the
        // audited notice from inside the prefix to the tail.
        session.push(Message::User(UserMessage::text("u-2")));
        // Same accumulator effect as the fork-blob preflight scan: the
        // committed durable-row witness is dropped, so the audited notice is
        // strip-eligible again and the refusal is the only safe answer.
        let _ = session.messages.begin_in_place_scan();
        session.messages.finish_in_place_scan(Some(0));
        assert!(
            session.exact_message_row_prefix_at(3).is_none(),
            "the fixture must leave no committed boundary covering the notice"
        );
        let before = session.messages().to_vec();
        let error = session
            .replace_synthetic_notices(
                SystemNoticeKind::McpPending,
                vec![Message::SystemNotice(SystemNoticeMessage::new(
                    SystemNoticeKind::McpPending,
                    "pending v2",
                ))],
            )
            .expect_err("refresh must not rewrite an audited prefix");
        assert!(
            matches!(error, TranscriptEditError::InvalidTranscriptShape(_)),
            "expected the atomic audited-prefix refusal, got: {error:?}"
        );
        assert_eq!(session.messages(), before.as_slice());

        // Fail-closed means untouched and durable.
        let bytes = serde_json::to_vec(&session).expect("session serializes");
        let decoded: Session = serde_json::from_slice(&bytes)
            .expect("the failed rewrite must leave a graph every cold reader accepts");
        assert_eq!(decoded.messages().len(), session.messages().len());
    }

    /// The carried edge of the committed-boundary retention: a synthetic notice
    /// covered by BOTH the committed durable-row boundary and an audited
    /// endpoint must still refresh. It is retained in place and the replacement
    /// is appended, so the audited prefix keeps its exact bytes and the live
    /// rows stay an exact append over that endpoint. This shape used to fail
    /// typed and kill the turn: a resumed-and-compacted session (audited
    /// endpoint) whose MCP server is still connecting (non-empty replacement).
    #[test]
    fn synthetic_notice_refresh_appends_beside_audited_prefix_notice() {
        use crate::types::{SystemNoticeKind, SystemNoticeMessage};

        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("u-0")));
        session.push(Message::User(UserMessage::text("u-1")));
        session
            .replace_synthetic_notices(
                SystemNoticeKind::McpPending,
                vec![Message::SystemNotice(SystemNoticeMessage::new(
                    SystemNoticeKind::McpPending,
                    "pending v1",
                ))],
            )
            .expect("initial notice install");
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("u-0-rewritten"))],
                TranscriptRewriteReason::new("unit-test"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("rewrite commits with the notice inside its endpoint");
        session.push(Message::User(UserMessage::text("u-2")));

        let graph_before = session
            .validated_transcript_history_state()
            .expect("history validation")
            .expect("audited graph");
        let endpoint_before = graph_before
            .state()
            .final_endpoint_witness()
            .expect("audited endpoint")
            .clone();
        assert_eq!(endpoint_before.message_count(), 3);
        assert!(
            matches!(&session.messages()[2], Message::SystemNotice(_)),
            "the fixture notice must sit inside the audited prefix"
        );
        assert!(
            session.exact_message_row_prefix_at(3).is_some(),
            "the rewrite commit leaves a committed durable-row boundary at 3 rows"
        );

        // The empty-replacement flavour stays the retention no-op it already
        // was: nothing is strippable, nothing is appended.
        let before_refresh = session.messages().to_vec();
        session
            .replace_synthetic_notices(SystemNoticeKind::McpPending, Vec::new())
            .expect("empty refresh over an audited, committed notice");
        assert_eq!(session.messages(), before_refresh.as_slice());

        // The non-empty flavour: retained in place, replacement at the tail.
        let fresh = Message::SystemNotice(SystemNoticeMessage::new(
            SystemNoticeKind::McpPending,
            "pending v2",
        ));
        session
            .replace_synthetic_notices(SystemNoticeKind::McpPending, vec![fresh.clone()])
            .expect("audited-prefix refresh must complete instead of failing the turn");
        assert_eq!(session.messages().len(), 5);
        assert_eq!(&session.messages()[..4], before_refresh.as_slice());
        assert_eq!(&session.messages()[4], &fresh);

        // The audited prefix is byte-identical and still the live rows' base.
        let graph_after = session
            .validated_transcript_history_state()
            .expect("history validation")
            .expect("audited graph");
        assert!(
            graph_before.shares_exact_state_with(&graph_after),
            "retention must preserve the exact audited graph authority"
        );
        let endpoint_after = graph_after
            .state()
            .final_endpoint_witness()
            .expect("audited endpoint")
            .clone();
        assert_eq!(
            endpoint_after.message_count(),
            endpoint_before.message_count()
        );
        assert_eq!(endpoint_after.row_prefix(), endpoint_before.row_prefix());
        assert!(
            graph_after
                .state()
                .derive_live_row_lineage_after_final_semantic_replay(session.messages())
                .expect("live row lineage derivation")
                .is_some(),
            "live rows must remain an exact append over the audited endpoint"
        );
        assert_eq!(
            graph_after.state().commit_count(),
            1,
            "a mechanical refresh must not mint a rewrite commit"
        );
        assert!(
            session.exact_message_row_prefix_at(3).is_some(),
            "the committed boundary witness survives the tail append"
        );

        let bytes = serde_json::to_vec(&session).expect("session serializes");
        let decoded: Session = serde_json::from_slice(&bytes)
            .expect("every cold reader must accept the refreshed document");
        assert_eq!(decoded.messages().len(), 5);
    }

    /// Decode validates the graph internally but the save/rewrite boundary
    /// owns its audited-prefix relation to top-level live messages. A current
    /// envelope whose live rows diverge inside the graph-proved
    /// endpoint must fail at ingress. Historical exact parent splices remain
    /// materializable only when already encoded as imported graph edges;
    /// current top-level rows cannot manufacture that relationship around the
    /// graph.
    #[test]
    fn current_envelope_rejects_non_append_live_rows_at_ingress() {
        let mut session = Session::new();
        session.append_system_message("original system");
        session.push(Message::User(UserMessage::text("m-1")));
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![Message::User(UserMessage::text("m-1-rewritten"))],
                TranscriptRewriteReason::new("unit-test"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("seed rewrite commits");
        session.push(Message::User(UserMessage::text("m-2")));

        // Tamper only the first top-level row. The compact graph
        // remains internally valid, but the live vector is no longer its
        // exact endpoint plus an append-only suffix.
        let mut document = serde_json::to_value(&session).expect("session serializes");
        let divergent_message =
            serde_json::to_value(Message::System(SystemMessage::new("replacement system")))
                .expect("message serializes");
        let messages = document
            .get_mut("messages")
            .and_then(serde_json::Value::as_array_mut)
            .expect("messages array");
        messages[0] = divergent_message;
        let error = serde_json::from_value::<Session>(document)
            .expect_err("a current non-append live tail must fail closed at ingress");
        assert!(
            error
                .to_string()
                .contains("live transcript does not preserve the graph-proved audited endpoint"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn current_rewrite_refuses_non_append_parent_divergence() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("original row")));
        session.push(Message::User(UserMessage::text("question")));
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![Message::User(UserMessage::text("edited question"))],
                TranscriptRewriteReason::new("unit-test"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("seed audited endpoint");
        let generation_before = session
            .transcript_rewrite_generation()
            .expect("rewrite generation");

        let mut divergent = session.messages().to_vec();
        divergent[0] = Message::User(UserMessage::text("replacement row"));
        session.messages.replace(divergent);
        let current_prefix =
            crate::SessionMessageRowPrefixAccumulator::from_messages(session.messages())
                .expect("current row prefix");
        assert!(session.install_exact_message_row_prefix(current_prefix));

        let error = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![Message::User(UserMessage::text("edited again"))],
                TranscriptRewriteReason::new("unit-test"),
                Some("unit-test".to_string()),
                None,
            )
            .expect_err("current writer must not infer a non-append parent splice");
        assert!(
            matches!(error, TranscriptEditError::HistoryStateMalformed(ref message)
                if message.contains("not an exact audited append")),
            "unexpected error: {error}"
        );
        assert_eq!(
            session
                .transcript_rewrite_generation()
                .expect("rewrite generation"),
            generation_before,
            "failed current write must not append a graph edge"
        );
    }

    #[test]
    fn semantic_marker_prevents_new_generic_compaction_forgery_and_heals_prior_data() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("old context one")));
        session.push(Message::User(UserMessage::text("old context two")));
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 2 },
                vec![Message::User(UserMessage::compaction_summary("summary"))],
                TranscriptRewriteReason::new("compaction"),
                None,
                None,
            )
            .unwrap();
        let session: Session =
            serde_json::from_value(serde_json::to_value(&session).unwrap()).unwrap();
        let history = session.transcript_history_state().unwrap().unwrap();
        let current_commit = history.commit(0).expect("current rewrite commit");
        assert_eq!(
            current_commit.selection.semantic(),
            TranscriptRewriteSemantic::Edit,
            "new generic rewrites retain an explicit typed edit marker after roundtrip"
        );
        assert_eq!(current_commit.reason.kind, "compaction");

        let mut legacy_value =
            serde_json::to_value(rewrite_record_at(&history, 0)).expect("record wire");
        let legacy = legacy_value.as_object_mut().expect("record object");
        legacy.remove("digest_format");
        legacy.get_mut("commit").expect("legacy commit")["selection"] = serde_json::json!({
            "type": "message_range",
            "start": 0,
            "end": 2,
        });
        let legacy: TranscriptRewriteRecord =
            serde_json::from_value(legacy_value).expect("legacy record should heal");
        assert_eq!(
            legacy.commit.selection.semantic(),
            TranscriptRewriteSemantic::Compaction,
            "marker-absent prior data derives compaction from typed transcript evidence"
        );

        let mut ordinary = Session::new();
        ordinary.push(Message::User(UserMessage::text("ordinary old one")));
        ordinary.push(Message::User(UserMessage::text("ordinary old two")));
        ordinary
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 2 },
                vec![Message::User(UserMessage::text("ordinary replacement"))],
                TranscriptRewriteReason::new("compaction"),
                None,
                None,
            )
            .unwrap();
        let history = ordinary.transcript_history_state().unwrap().unwrap();
        assert_eq!(
            history
                .commit(0)
                .expect("ordinary rewrite commit")
                .selection
                .semantic(),
            TranscriptRewriteSemantic::Edit,
            "free-form reason must not upgrade an ordinary edit"
        );
    }

    /// Sealed-capability seam: the snapshot compaction returns the proof of
    /// exactly the graph value it installed into the metadata map.
    #[test]
    fn snapshot_compaction_returns_the_proof_of_the_installed_graph() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("seam proof before")));
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("seam proof after"))],
                TranscriptRewriteReason::new("edit"),
                None,
                None,
            )
            .unwrap();
        let document = serde_json::to_value(&session).unwrap();
        let mut metadata = serde_json::Map::new();
        metadata.insert(
            SESSION_TRANSCRIPT_HISTORY_STATE_KEY.to_string(),
            document["metadata"][SESSION_TRANSCRIPT_HISTORY_STATE_KEY].clone(),
        );
        let graph_wire = metadata[SESSION_TRANSCRIPT_HISTORY_STATE_KEY].clone();

        let sealed = compact_transcript_history_metadata_for_snapshot(&mut metadata)
            .expect("valid graph compacts")
            .expect("graph value present");
        assert_eq!(
            serde_json::to_value(sealed.as_ref()).unwrap(),
            graph_wire,
            "the returned proof must cover exactly the consumed graph value"
        );
        assert!(
            !metadata.contains_key(SESSION_TRANSCRIPT_HISTORY_STATE_KEY),
            "the transient wire graph must not remain beside the typed authority"
        );

        // No graph, no proof: the seam must not manufacture evidence.
        let mut empty = serde_json::Map::new();
        assert!(
            compact_transcript_history_metadata_for_snapshot(&mut empty)
                .expect("empty metadata compacts")
                .is_none()
        );
    }

    /// Decode threads the proven parse into the per-instance shared cache and
    /// removes the transient wire projection from ordinary metadata. The first
    /// consumer after a decode must not re-parse the graph value serialized
    /// from that exact state one statement earlier.
    #[test]
    fn decode_seeds_shared_transcript_graph_with_the_proven_parse() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("seed shared parse")));
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("seed shared parse two"))],
                TranscriptRewriteReason::new("edit"),
                None,
                None,
            )
            .unwrap();
        let document = serde_json::to_value(&session).unwrap();
        let serialized_graph = document["metadata"][SESSION_TRANSCRIPT_HISTORY_STATE_KEY].clone();

        let decoded: Session = serde_json::from_value(document).unwrap();
        let seeded = decoded
            .local_state
            .shared_state
            .get()
            .expect("decode must seed the shared graph parse");
        assert_eq!(
            serde_json::to_value(&*seeded).unwrap(),
            serialized_graph,
            "the seeded graph must be the value the wire carried"
        );
        assert!(
            !decoded
                .metadata
                .contains_key(SESSION_TRANSCRIPT_HISTORY_STATE_KEY),
            "the typed graph cache is the singular in-memory authority"
        );
        // The sealed accessor serves the seeded allocation, not a re-parse.
        let sealed = decoded
            .validated_transcript_history_state()
            .expect("validated read")
            .expect("graph present");
        assert!(
            std::sync::Arc::ptr_eq(&seeded, &sealed.shared()),
            "validated_transcript_history_state must serve the decode-seeded parse"
        );

        // A graph-free document must not seed anything.
        let bare: Session =
            serde_json::from_value(serde_json::to_value(Session::new()).unwrap()).unwrap();
        assert!(bare.local_state.shared_state.get().is_none());
    }

    /// A `ValidatedTranscriptHistory` is the evidence its consumers stopped
    /// re-deriving, so the one place that mints it must never hand one out for
    /// a graph this process has not actually verified. Metadata written through
    /// an unchecked seam clears the validation marker; the accessor owes that
    /// session a full verification, and a digest-inconsistent body must fail it.
    #[test]
    fn sealed_transcript_history_refuses_unverified_corrupt_graph() {
        let mut source = Session::new();
        source.push(Message::User(UserMessage::text("hello".to_string())));
        source
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("hello again".to_string()))],
                TranscriptRewriteReason::new("unit-test"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("consistent rewrite should commit");
        let mut source_document = serde_json::to_value(&source).expect("source serializes");
        source_document["metadata"][SESSION_TRANSCRIPT_HISTORY_STATE_KEY]["anchor"]["messages"]
            [0] = serde_json::to_value(Message::User(UserMessage::text("tampered".to_string())))
            .expect("tampered message");
        assert!(
            serde_json::from_value::<Session>(source_document).is_err(),
            "decode must not mint a proof for a digest-inconsistent transcript graph"
        );
    }

    /// The other half of the same contract: verification is what the accessor
    /// owes, not refusal. A consistent graph installed through the same
    /// unchecked seam seals, so downstream guards keep working without each
    /// re-running the whole-graph validator.
    #[test]
    fn sealed_transcript_history_verifies_and_seals_consistent_graph() {
        let mut source = Session::new();
        source.push(Message::User(UserMessage::text("hello".to_string())));
        let commit = source
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("hello again".to_string()))],
                TranscriptRewriteReason::new("unit-test"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("consistent rewrite should commit");
        let source_document = serde_json::to_value(&source).expect("source serializes");
        let session: Session =
            serde_json::from_value(source_document).expect("consistent graph decodes");
        let sealed = session
            .validated_transcript_history_state()
            .expect("a consistent graph must seal")
            .expect("history metadata is present");
        assert_eq!(sealed.state().head(), commit.revision);
    }

    /// K4 invariant: synthetic-notice refresh is ONE atomic transcript edit —
    /// after a refresh, at most the replacement notices of that kind exist
    /// (no stale notice survives beside a fresh one).
    #[test]
    fn replace_synthetic_notices_leaves_only_replacements_of_kind() {
        use crate::types::{SystemNoticeKind, SystemNoticeMessage};

        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("hello".to_string())));
        session.push(Message::SystemNotice(SystemNoticeMessage::new(
            SystemNoticeKind::McpPending,
            "stale one",
        )));
        session.push(Message::SystemNotice(SystemNoticeMessage::new(
            SystemNoticeKind::McpPending,
            "stale two",
        )));
        // A notice of another kind must be untouched.
        session.push(Message::SystemNotice(SystemNoticeMessage::new(
            SystemNoticeKind::BackgroundJob,
            "other-kind",
        )));

        session
            .replace_synthetic_notices(
                SystemNoticeKind::McpPending,
                vec![Message::SystemNotice(SystemNoticeMessage::new(
                    SystemNoticeKind::McpPending,
                    "fresh",
                ))],
            )
            .expect("notice refresh succeeds");

        let mcp_pending: Vec<&SystemNoticeMessage> = session
            .messages()
            .iter()
            .filter_map(|message| match message {
                Message::SystemNotice(notice) if notice.kind == SystemNoticeKind::McpPending => {
                    Some(notice)
                }
                _ => None,
            })
            .collect();
        assert_eq!(mcp_pending.len(), 1, "exactly one notice of the kind");
        assert_eq!(mcp_pending[0].body.as_deref(), Some("fresh"));
        assert!(
            session.messages().iter().any(|message| matches!(
                message,
                Message::SystemNotice(notice) if notice.kind == SystemNoticeKind::BackgroundJob
            )),
            "other-kind notices are untouched"
        );

        // Empty replacements = pure strip.
        session
            .replace_synthetic_notices(SystemNoticeKind::McpPending, Vec::new())
            .expect("pure strip succeeds");
        assert!(
            !session.messages().iter().any(|message| matches!(
                message,
                Message::SystemNotice(notice) if notice.kind == SystemNoticeKind::McpPending
            )),
            "empty replacement clears the kind"
        );
    }

    #[test]
    fn ordinary_appends_after_rewrite_leave_audited_graph_untouched() {
        let mut session = Session::new();
        for message in 0..133 {
            session.push(Message::User(UserMessage::text(format!(
                "seed message {message}"
            ))));
        }
        let parent = session.transcript_revision().expect("parent revision");
        let commit = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange {
                    start: 132,
                    end: 133,
                },
                vec![Message::User(UserMessage::text("edited question"))],
                TranscriptRewriteReason::new("unit-test-edit"),
                Some("unit-test".to_string()),
                Some(parent),
            )
            .expect("rewrite should commit");
        let graph_before = session
            .validated_transcript_history_state()
            .expect("history validation")
            .expect("rewrite graph");

        for turn in 0..762 {
            session.push(Message::User(UserMessage::text(format!("turn {turn}"))));
        }

        let graph_after = session
            .validated_transcript_history_state()
            .expect("history validation")
            .expect("rewrite graph");
        assert!(
            graph_before.shares_exact_state_with(&graph_after),
            "ordinary appends must preserve the exact audited graph authority"
        );
        let state = session
            .transcript_history_state()
            .expect("history state should decode")
            .expect("rewrite should create history state");
        assert_eq!(session.messages().len(), 895);
        assert_eq!(state.commit_count(), 1, "ordinary appends are not rewrites");
        let retained_bodies = state
            .materialize_revision_bodies()
            .expect("audited bodies should materialize");
        assert_eq!(
            retained_bodies.len(),
            2,
            "one real rewrite retains only its two audited endpoints"
        );
        assert_eq!(state.head(), commit.revision);
        assert_ne!(
            session.transcript_revision().expect("live revision"),
            state.head(),
            "the live append tail is Session authority, not a mechanical graph head"
        );
        let retained_message_entries = retained_bodies
            .iter()
            .map(|body| body.messages.len())
            .sum::<usize>();
        assert!(retained_message_entries <= 2 * session.messages().len());

        let live_bytes = serde_json::to_vec(session.messages())
            .expect("live transcript should serialize")
            .len();
        let snapshot_bytes = serde_json::to_vec(&session)
            .expect("session snapshot should serialize")
            .len();
        assert!(
            snapshot_bytes <= live_bytes.saturating_mul(5).saturating_add(64 * 1024),
            "snapshot must remain linear in the live transcript: {snapshot_bytes} bytes for {live_bytes} live bytes"
        );
    }

    #[test]
    fn repeated_synthetic_notice_refreshes_do_not_mint_rewrite_commits() {
        use crate::types::{SystemNoticeKind, SystemNoticeMessage};

        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("before".to_string())));
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("after".to_string()))],
                TranscriptRewriteReason::new("unit-test-edit"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("seed rewrite");
        let graph_before = session
            .validated_transcript_history_state()
            .expect("history validation")
            .expect("audited graph");

        for refresh in 0..64 {
            session
                .replace_synthetic_notices(
                    SystemNoticeKind::McpPending,
                    vec![Message::SystemNotice(SystemNoticeMessage::new(
                        SystemNoticeKind::McpPending,
                        format!("refresh {refresh}"),
                    ))],
                )
                .expect("mechanical refresh");
        }
        let graph_after = session
            .validated_transcript_history_state()
            .expect("history validation")
            .expect("audited graph");
        assert!(
            graph_before.shares_exact_state_with(&graph_after),
            "tail-only synthetic refreshes must preserve the exact audited graph authority"
        );

        let state = session
            .transcript_history_state()
            .expect("history state")
            .expect("seed rewrite history");
        assert_eq!(state.commit_count(), 1);
        assert_eq!(session.transcript_rewrite_generation().unwrap(), 1);
        assert_eq!(
            state
                .materialize_revision_bodies()
                .expect("audited bodies should materialize")
                .len(),
            2,
            "mechanical refreshes do not mint retained live-head bodies"
        );
    }

    #[test]
    fn snapshot_compaction_does_not_launder_corrupt_old_body() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("seed".to_string())));
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("rewritten".to_string()))],
                TranscriptRewriteReason::new("unit-test-edit"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("seed rewrite");
        let state = session
            .transcript_history_state()
            .expect("state")
            .expect("history");
        let mut state = serde_json::to_value(&state).expect("current history value");
        state["anchor"]["messages"][0] =
            serde_json::to_value(Message::User(UserMessage::text("tampered".to_string())))
                .expect("tampered message");
        session.set_metadata_unchecked_for_test(SESSION_TRANSCRIPT_HISTORY_STATE_KEY, state);

        assert!(
            serde_json::to_vec(&session).is_err(),
            "serialization must fail before pruning a corrupt old body"
        );
    }

    /// The compatibility floor is 0.8.10. Its current-digest graph could still
    /// carry full mechanical append bodies; the explicit one-time importer
    /// validates that exact released shape before canonicalizing to audited
    /// endpoints.
    #[test]
    fn released_0_8_10_mechanical_history_is_compacted_at_import_boundary() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("seed".to_string())));
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("rewritten".to_string()))],
                TranscriptRewriteReason::new("unit-test-edit"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("seed rewrite");
        let state = session
            .transcript_history_state()
            .expect("state")
            .expect("history");
        let mut revisions = state
            .materialize_revision_bodies()
            .expect("released audit bodies should materialize");
        let mut parent = state.head().to_string();
        for index in 0..8 {
            session.push(Message::User(UserMessage::text(format!(
                "0.8.10 ordinary append {index}"
            ))));
            let revision = transcript_messages_digest(session.messages()).expect("revision digest");
            revisions.push(TranscriptRevisionBody {
                revision: revision.clone(),
                parent_revision: Some(parent),
                messages: session.messages().to_vec(),
                created_at: SystemTime::now(),
            });
            parent = revision;
        }
        let released = released_0810_document(&session, parent, revisions);
        let released = serde_json::to_vec(&released).expect("released document bytes");
        let imported =
            import_released_0810_session(&released).expect("released document should import");
        assert_eq!(
            imported.receipt().evidence(),
            Released0810ImportEvidence::StoreAuthorizationRequired
        );
        let compact = imported
            .session()
            .transcript_history_state()
            .expect("imported history")
            .expect("imported graph");

        assert_eq!(
            compact
                .materialize_revision_bodies()
                .expect("compact bodies should materialize")
                .len(),
            2,
            "import boundary should retain only the two audited endpoints"
        );
        assert_eq!(
            compact.head(),
            compact.last_commit().expect("rewrite commit").revision
        );
        validate_transcript_history_state(&compact).expect("compacted history remains valid");
    }

    /// An external control append while a callback tool batch awaits its
    /// results is refused without touching the transcript, so the batch stays
    /// attached to its assistant tool-use tail; the running turn's own append
    /// path is not gated.
    #[test]
    fn control_append_is_refused_while_a_callback_batch_is_pending() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("question".to_string())));
        session.push(Message::BlockAssistant(BlockAssistantMessage::new(
            vec![AssistantBlock::ToolUse {
                id: "callback-1".to_string(),
                name: "host_tool".to_string(),
                args: serde_json::value::RawValue::from_string("{}".to_string())
                    .expect("valid tool args"),
                meta: None,
            }],
            StopReason::ToolUse,
        )));
        session
            .stage_pending_callback_tool_batch(PendingCallbackToolBatch {
                run_id: crate::lifecycle::RunId::new(),
                tool_use_order: vec!["callback-1".to_string()],
                pending_tool_use_ids: vec!["callback-1".to_string()],
                callback_settlement_failures: BTreeMap::new(),
                completed_results: Vec::new(),
                session_effects: Vec::new(),
                async_ops: Vec::new(),
                deferred_failure: None,
            })
            .expect("stage callback batch");
        let messages_before = session.messages().len();

        let refused = session.append_system_message_control_idempotent(
            "Detached job finished",
            Some("detached_job:job-1".to_string()),
            Some("job:job-1:1:origin".to_string()),
            crate::types::message_timestamp_now(),
        );
        assert_eq!(refused, Err(SystemMessageAppendError::CallbackBatchPending));
        assert_eq!(session.messages().len(), messages_before);
        assert!(
            session
                .pending_callback_tool_batch()
                .expect("batch still valid")
                .is_some(),
            "the pending batch stays attached to its tool-use tail"
        );

        let mut idle = Session::new();
        assert_eq!(
            idle.append_system_message_control_idempotent(
                "Detached job finished",
                None,
                Some("job:job-1:1:origin".to_string()),
                crate::types::message_timestamp_now(),
            ),
            Ok(crate::service::AppendSystemContextStatus::Applied)
        );
    }

    #[test]
    fn released_0_8_10_lost_raw_json_spelling_is_authorized_then_rebound_once() {
        let opaque = r#"{"z":1,"a":{"y":2,"x":3}}"#;
        let canonical_opaque = r#"{"a":{"x":3,"y":2},"z":1}"#;
        let mut session = Session::new();
        session.append_system_message("system".to_string());
        session.push(Message::User(UserMessage::text("question".to_string())));
        session.push(Message::BlockAssistant(BlockAssistantMessage::new(
            vec![AssistantBlock::ToolUse {
                id: "tool-1".to_string(),
                name: "opaque".to_string(),
                args: serde_json::value::RawValue::from_string(opaque.to_string())
                    .expect("valid tool args"),
                meta: None,
            }],
            StopReason::ToolUse,
        )));
        session.push(Message::tool_results(vec![
            crate::types::ToolResult::with_blocks(
                "tool-1".to_string(),
                vec![ContentBlock::Structured {
                    data: serde_json::value::RawValue::from_string(opaque.to_string())
                        .expect("valid structured result"),
                }],
                false,
            ),
        ]));
        session.push(Message::User(UserMessage::text("tail".to_string())));
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 2, end: 3 },
                vec![Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::ToolUse {
                        id: "tool-1".to_string(),
                        name: "opaque-revised".to_string(),
                        args: serde_json::value::RawValue::from_string(opaque.to_string())
                            .expect("valid revised tool args"),
                        meta: None,
                    }],
                    StopReason::ToolUse,
                ))],
                TranscriptRewriteReason::new("released-rich-content"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("seed current rewrite");

        let state = session
            .transcript_history_state()
            .expect("current state")
            .expect("current graph");
        let revisions = state
            .materialize_revision_bodies()
            .expect("released bodies materialize");
        let released_ids = revisions
            .iter()
            .map(|body| {
                (
                    body.revision.clone(),
                    released_0810_transcript_messages_digest_with_raw_spelling(
                        &body.messages,
                        canonical_opaque,
                        opaque,
                    ),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        assert!(
            released_ids
                .iter()
                .any(|(current, released)| current != released),
            "fixture must reproduce a real pre-buffer format-2 identity mismatch"
        );
        let released_span_ids = (0..state.commit_count())
            .map(|index| {
                let record = rewrite_record_at(&state, index);
                let (start, end) = record.commit.selection.bounds();
                let removed = end - start;
                let retained = record.commit.messages_before - removed;
                let replacement_len = record.commit.messages_after - retained;
                (
                    released_0810_transcript_messages_digest_with_raw_spelling(
                        &record.parent_body.messages[start..end],
                        canonical_opaque,
                        opaque,
                    ),
                    released_0810_transcript_messages_digest_with_raw_spelling(
                        &record.revision_body.messages[start..start + replacement_len],
                        canonical_opaque,
                        opaque,
                    ),
                )
            })
            .collect::<Vec<_>>();
        for (index, (released_original, released_replacement)) in
            released_span_ids.iter().enumerate()
        {
            let record = rewrite_record_at(&state, index);
            assert_ne!(
                released_original, &record.commit.original_span_digest,
                "fixture must reproduce a real pre-buffer format-2 original-span mismatch"
            );
            assert_ne!(
                released_replacement, &record.commit.replacement_digest,
                "fixture must reproduce a real pre-buffer format-2 replacement-span mismatch"
            );
        }
        let mut released = released_0810_document(&session, state.head().to_string(), revisions);
        let history = released["metadata"][SESSION_TRANSCRIPT_HISTORY_STATE_KEY]
            .as_object_mut()
            .expect("released history object");
        let revisions = history["revisions"]
            .as_array_mut()
            .expect("released revision vector");
        for body in revisions {
            body["revision"] = serde_json::Value::String(
                released_ids
                    .get(body["revision"].as_str().expect("body revision"))
                    .expect("body remap")
                    .clone(),
            );
            if let Some(parent) = body["parent_revision"].as_str() {
                body["parent_revision"] = serde_json::Value::String(
                    released_ids.get(parent).expect("parent remap").clone(),
                );
            }
        }
        history["head"] = serde_json::Value::String(
            released_ids
                .get(history["head"].as_str().expect("released head"))
                .expect("head remap")
                .clone(),
        );
        for (index, commit) in history["commits"]
            .as_array_mut()
            .expect("released commits")
            .iter_mut()
            .enumerate()
        {
            commit["parent_revision"] = serde_json::Value::String(
                released_ids
                    .get(commit["parent_revision"].as_str().expect("commit parent"))
                    .expect("commit parent remap")
                    .clone(),
            );
            commit["revision"] = serde_json::Value::String(
                released_ids
                    .get(commit["revision"].as_str().expect("commit revision"))
                    .expect("commit revision remap")
                    .clone(),
            );
            commit["original_span_digest"] =
                serde_json::Value::String(released_span_ids[index].0.clone());
            commit["replacement_digest"] =
                serde_json::Value::String(released_span_ids[index].1.clone());
        }

        let mut inconsistent = released.clone();
        inconsistent["metadata"][SESSION_TRANSCRIPT_HISTORY_STATE_KEY]["commits"][0]["messages_before"] =
            serde_json::json!(999);
        let inconsistent = serde_json::to_vec(&inconsistent).expect("inconsistent released bytes");
        assert!(
            import_released_0810_session(&inconsistent).is_err(),
            "source authorization must not launder contradictory commit/body topology"
        );

        let released = serde_json::to_vec(&released).expect("released bytes");
        let imported = import_released_0810_session(&released)
            .expect("store-authorized 0.8.10 lost-spelling graph imports");
        assert_eq!(
            imported.receipt().evidence(),
            Released0810ImportEvidence::StoreAuthorizationRequired
        );
        let imported_state = imported
            .session()
            .transcript_history_state()
            .expect("imported state")
            .expect("imported graph");
        assert_eq!(
            imported_state.digest_format(),
            transcript_history::graph::TRANSCRIPT_DIGEST_FORMAT_CURRENT
        );
        for body in imported_state
            .materialize_revision_bodies()
            .expect("current bodies materialize")
        {
            assert_eq!(
                body.revision,
                transcript_messages_digest(&body.messages).expect("current body digest"),
                "every released format-2 label must be replaced by current identity"
            );
        }
        let current = serde_json::to_vec(imported.session()).expect("current session serializes");
        let restored: Session =
            serde_json::from_slice(&current).expect("current session round-trips");
        assert_eq!(
            restored.transcript_revision().expect("restored revision"),
            imported
                .session()
                .transcript_revision()
                .expect("imported revision")
        );
    }

    #[test]
    fn released_0_8_10_collapsed_raw_json_rewrite_is_squashed_and_tail_rebased() {
        let canonical_raw = r#"{"a":2,"z":1}"#;
        let released_raw = r#"{"z":1,"a":2}"#;
        let tool_message = |name: &str, raw: &str| {
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![AssistantBlock::ToolUse {
                    id: "tool-1".to_string(),
                    name: name.to_string(),
                    args: serde_json::value::RawValue::from_string(raw.to_string())
                        .expect("valid tool args"),
                    meta: None,
                }],
                StopReason::ToolUse,
            ))
        };

        let parent_messages = vec![tool_message("opaque", released_raw)];
        let collapsed_messages = vec![tool_message("opaque", canonical_raw)];
        let final_messages = vec![tool_message("opaque-revised", released_raw)];
        let old_parent = released_0810_transcript_messages_digest_with_raw_spelling(
            &parent_messages,
            canonical_raw,
            released_raw,
        );
        let old_collapsed = released_0810_transcript_messages_digest_with_raw_spelling(
            &collapsed_messages,
            canonical_raw,
            canonical_raw,
        );
        let old_final = released_0810_transcript_messages_digest_with_raw_spelling(
            &final_messages,
            canonical_raw,
            released_raw,
        );
        assert_ne!(old_parent, old_collapsed);
        assert_eq!(
            transcript_messages_digest(&parent_messages).expect("current parent digest"),
            transcript_messages_digest(&collapsed_messages).expect("current collapsed digest"),
            "only released RawValue spelling may distinguish the squashed endpoints"
        );

        let body = |revision: String, parent_revision: Option<String>, messages: Vec<Message>| {
            TranscriptRevisionBody {
                revision,
                parent_revision,
                messages,
                created_at: SystemTime::UNIX_EPOCH,
            }
        };
        let parent_body = body(old_parent.clone(), None, parent_messages.clone());
        let collapsed_body = body(
            old_collapsed.clone(),
            Some(old_parent.clone()),
            collapsed_messages.clone(),
        );
        let final_body = body(
            old_final.clone(),
            Some(old_collapsed.clone()),
            final_messages.clone(),
        );
        let commit = |parent_revision: String,
                      revision: String,
                      original_span_digest: String,
                      replacement_digest: String| TranscriptRewriteCommit {
            rewrite_generation: 0,
            parent_revision,
            revision,
            selection: TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
            original_span_digest,
            replacement_digest,
            messages_before: 1,
            messages_after: 1,
            reason: TranscriptRewriteReason::new("released-rich-content"),
            actor: Some("unit-test".to_string()),
            committed_at: SystemTime::UNIX_EPOCH,
        };
        let collapsed_commit = commit(
            old_parent,
            old_collapsed.clone(),
            released_0810_transcript_messages_digest_with_raw_spelling(
                &parent_messages,
                canonical_raw,
                released_raw,
            ),
            released_0810_transcript_messages_digest_with_raw_spelling(
                &collapsed_messages,
                canonical_raw,
                canonical_raw,
            ),
        );
        let final_commit = commit(
            old_collapsed.clone(),
            old_final.clone(),
            released_0810_transcript_messages_digest_with_raw_spelling(
                &collapsed_messages,
                canonical_raw,
                canonical_raw,
            ),
            released_0810_transcript_messages_digest_with_raw_spelling(
                &final_messages,
                canonical_raw,
                released_raw,
            ),
        );

        let mut session = Session::new();
        session.push(final_messages[0].clone());
        let mut released = serde_json::to_value(&session).expect("released session serializes");
        released["version"] = serde_json::json!(2);
        released["metadata"][SESSION_TRANSCRIPT_HISTORY_STATE_KEY] = serde_json::json!({
            "head": old_final,
            "commits": [collapsed_commit, final_commit],
            "revisions": [parent_body, collapsed_body, final_body],
            "digest_format": TRANSCRIPT_DIGEST_FORMAT_RELEASED_0810,
        });

        for invalid_format in [None, Some(1), Some(3)] {
            let mut invalid = released.clone();
            match invalid_format {
                Some(format) => {
                    invalid["metadata"][SESSION_TRANSCRIPT_HISTORY_STATE_KEY]["digest_format"] =
                        serde_json::json!(format);
                }
                None => {
                    invalid["metadata"][SESSION_TRANSCRIPT_HISTORY_STATE_KEY]
                        .as_object_mut()
                        .expect("history object")
                        .remove("digest_format");
                }
            }
            assert!(
                import_released_0810_session(
                    &serde_json::to_vec(&invalid).expect("invalid released bytes")
                )
                .is_err(),
                "released history digest format {invalid_format:?} must fail closed"
            );
        }

        let mut retired_stamp = released.clone();
        retired_stamp["metadata"]["session_checkpoint_stamp_v1"] =
            serde_json::json!("untrusted-retired-metadata");
        let retired_stamp_import = import_released_0810_session(
            &serde_json::to_vec(&retired_stamp).expect("released fixture with retired stamp"),
        )
        .expect("retired checkpoint metadata does not claim physical authority");
        assert_eq!(
            retired_stamp_import.receipt().evidence(),
            Released0810ImportEvidence::StoreAuthorizationRequired
        );
        assert!(
            !retired_stamp_import
                .session()
                .metadata()
                .contains_key("session_checkpoint_stamp_v1")
        );

        let mut all_collapsed = released.clone();
        all_collapsed["messages"] =
            serde_json::to_value(&collapsed_messages).expect("collapsed live messages");
        all_collapsed["metadata"][SESSION_TRANSCRIPT_HISTORY_STATE_KEY]["head"] =
            serde_json::Value::String(old_collapsed);
        all_collapsed["metadata"][SESSION_TRANSCRIPT_HISTORY_STATE_KEY]["commits"]
            .as_array_mut()
            .expect("released commits")
            .truncate(1);
        all_collapsed["metadata"][SESSION_TRANSCRIPT_HISTORY_STATE_KEY]["revisions"]
            .as_array_mut()
            .expect("released bodies")
            .truncate(2);
        let all_collapsed = import_released_0810_session(
            &serde_json::to_vec(&all_collapsed).expect("all-collapsed fixture"),
        )
        .expect("fully collapsed released graph imports");
        assert!(
            all_collapsed
                .session()
                .transcript_history_state()
                .expect("current history query")
                .is_none(),
            "a graph containing only semantic no-ops disappears at migration"
        );

        let imported = import_released_0810_session(
            &serde_json::to_vec(&released).expect("released collapse fixture"),
        )
        .expect("source-proven collapsed rewrite imports");
        let state = imported
            .session()
            .transcript_history_state()
            .expect("current graph decodes")
            .expect("retained tail keeps one graph");
        assert_eq!(state.commit_count(), 1);
        assert_eq!(
            state.commit(0).expect("retained tail").rewrite_generation,
            1,
            "collapsed occurrences do not consume current generations"
        );
        assert_eq!(
            state
                .materialize_revision_bodies()
                .expect("current bodies materialize")
                .len(),
            2,
            "collapsed body identity is deduplicated"
        );
        assert_eq!(
            state.commit(0).expect("retained tail").parent_revision,
            transcript_messages_digest(&parent_messages).expect("current parent digest")
        );
        assert_eq!(
            state.head(),
            transcript_messages_digest(&final_messages).expect("current final digest")
        );
    }

    #[test]
    fn transcript_history_rejects_stale_branch_after_digest_recurrence() {
        let mut restored = Session::new();
        restored.push(Message::User(UserMessage::text("A".to_string())));
        restored
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("B".to_string()))],
                TranscriptRewriteReason::new("to-b"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("A to B");
        let mut stale_branch = restored.clone();
        restored
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("A".to_string()))],
                TranscriptRewriteReason::new("restore-a"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("B back to A");
        stale_branch
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("C".to_string()))],
                TranscriptRewriteReason::new("stale-b-to-c"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("stale B to C is locally valid");

        let stale_state = stale_branch
            .transcript_history_state()
            .expect("stale state")
            .expect("stale history");
        let restored_state = restored
            .transcript_history_state()
            .expect("restored state")
            .expect("restored history");
        let mut records = (0..restored_state.commit_count())
            .map(|index| rewrite_record_at(&restored_state, index))
            .collect::<Vec<_>>();
        let mut stale_record = rewrite_record_at(&stale_state, 1);
        stale_record.commit.rewrite_generation = 3;
        records.push(stale_record);

        assert!(
            TranscriptHistoryState::from_rewrite_records(records).is_err(),
            "an old B<-A body edge cannot authorize stale B->C after B->A restored A"
        );
    }

    #[test]
    fn zero_generation_0_8_10_cycle_normalizes_from_proved_vector_order() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("A".to_string())));
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("B".to_string()))],
                TranscriptRewriteReason::new("to-b"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("A to B");
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("A".to_string()))],
                TranscriptRewriteReason::new("restore-a"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("B back to A");

        let current = session
            .transcript_history_state()
            .expect("current history decodes")
            .expect("current history exists");
        let released = released_0810_document(
            &session,
            current.head().to_string(),
            current
                .materialize_revision_bodies()
                .expect("released bodies should materialize"),
        );
        let released = serde_json::to_vec(&released).expect("released document bytes");
        let imported =
            import_released_0810_session(&released).expect("0.8.10 cyclic graph remains supported");
        assert_eq!(
            imported.receipt().evidence(),
            Released0810ImportEvidence::StoreAuthorizationRequired
        );
        let state = imported
            .session()
            .transcript_history_state()
            .expect("history decodes")
            .expect("history exists");
        assert_eq!(
            state
                .commits()
                .map(|commit| commit.rewrite_generation)
                .collect::<Vec<_>>(),
            vec![1, 2],
            "content recurrence must not rotate or refuse the proved commit-vector order"
        );
        validate_transcript_history_state(&state).expect("normalized cycle remains valid");
    }

    #[test]
    fn transcript_history_rejects_cyclic_edge_base() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("P".to_string())));
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("Q".to_string()))],
                TranscriptRewriteReason::new("valid"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("valid seed rewrite");
        let state = session
            .transcript_history_state()
            .expect("state")
            .expect("history");
        let mut state = serde_json::to_value(&state).expect("current history value");
        let child_revision = state["edges"][0]["commit"]["revision"]
            .as_str()
            .expect("edge child revision")
            .to_string();
        state["edges"][0]["base_revision"] = serde_json::Value::String(child_revision);
        session.set_metadata_unchecked_for_test(SESSION_TRANSCRIPT_HISTORY_STATE_KEY, state);

        assert!(
            serde_json::to_vec(&session).is_err(),
            "a cyclic compact-edge base must fail instead of looping"
        );
    }

    #[test]
    fn live_append_can_recur_to_an_audited_digest_without_moving_audited_head() {
        let a = Message::User(UserMessage::text("A".to_string()));
        let b = Message::User(UserMessage::text("B".to_string()));
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("X".to_string())));
        let first = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![a.clone(), b.clone()],
                TranscriptRewriteReason::new("to-a-b"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("X to [A,B]");
        let h_parent = session
            .transcript_revision_body(&first.revision)
            .expect("H body")
            .expect("H retained")
            .parent_revision;
        let second = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 2 },
                vec![a],
                TranscriptRewriteReason::new("to-a"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("[A,B] to [A]");

        session.push(b);

        let state = session
            .transcript_history_state()
            .expect("state")
            .expect("history");
        assert_eq!(
            state.head(),
            second.revision,
            "graph head remains the latest audited endpoint"
        );
        assert_eq!(session.transcript_revision().unwrap(), first.revision);
        let recurred_body = state
            .materialize_revision(&first.revision)
            .expect("recurred H body");
        assert_eq!(
            recurred_body.parent_revision, h_parent,
            "reusing an audited digest must not rewrite its occurrence metadata"
        );
        validate_transcript_history_state(&state).expect("audited graph remains valid");
    }

    /// K4 invariant (fail-closed): an invalid replacement is rejected with a
    /// typed fault BEFORE any strip happens — the transcript is unchanged, so
    /// a fault can never strand a half-refreshed notice state.
    #[test]
    fn replace_synthetic_notices_rejects_mismatched_kind_without_mutation() {
        use crate::types::{SystemNoticeKind, SystemNoticeMessage};

        let mut session = Session::new();
        session.push(Message::SystemNotice(SystemNoticeMessage::new(
            SystemNoticeKind::McpPending,
            "stale",
        )));
        let before = session.messages().to_vec();

        let err = session
            .replace_synthetic_notices(
                SystemNoticeKind::McpPending,
                vec![Message::User(UserMessage::text("not a notice".to_string()))],
            )
            .expect_err("mismatched replacement must fail typed");
        assert!(
            matches!(err, TranscriptEditError::InvalidTranscriptShape(_)),
            "expected InvalidTranscriptShape, got {err:?}"
        );
        assert_eq!(
            session.messages(),
            before.as_slice(),
            "fault must leave the transcript unchanged (no partial strip)"
        );
    }

    #[test]
    fn replace_synthetic_notices_rejects_malformed_history_atomically() {
        use crate::types::{SystemNoticeKind, SystemNoticeMessage};

        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("before".to_string())));
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("after".to_string()))],
                TranscriptRewriteReason::new("unit-test-edit"),
                Some("unit-test".to_string()),
                None,
            )
            .expect("seed rewrite");
        session.push(Message::SystemNotice(SystemNoticeMessage::new(
            SystemNoticeKind::McpPending,
            "stale",
        )));
        let state = session
            .transcript_history_state()
            .expect("state")
            .expect("history");
        let mut state = serde_json::to_value(&state).expect("current history value");
        state["anchor"]["messages"][0] =
            serde_json::to_value(Message::User(UserMessage::text("tampered".to_string())))
                .expect("tampered message");
        session.set_metadata_unchecked_for_test(SESSION_TRANSCRIPT_HISTORY_STATE_KEY, state);
        let before_messages = session.messages.clone();
        let before_metadata = session.metadata.clone();
        let before_updated_at = session.updated_at;

        assert!(
            session
                .replace_synthetic_notices(SystemNoticeKind::McpPending, Vec::new())
                .is_err()
        );
        assert_eq!(session.messages(), before_messages.as_slice());
        assert_eq!(session.metadata, before_metadata);
        assert_eq!(session.updated_at, before_updated_at);
    }

    #[test]
    fn replace_synthetic_notices_rejects_durable_notice_kinds() {
        use crate::types::SystemNoticeKind;

        let mut session = Session::new();
        let before = session.messages().to_vec();
        assert!(
            session
                .replace_synthetic_notices(SystemNoticeKind::Comms, Vec::new())
                .is_err()
        );
        assert_eq!(session.messages(), before);
    }

    #[test]
    fn replace_synthetic_notices_preserves_persisted_mcp_pending_notice() {
        use crate::types::{SystemNoticeBlock, SystemNoticeKind, SystemNoticeMessage};

        let mut session = Session::new();
        session.push(Message::SystemNotice(SystemNoticeMessage::with_block(
            SystemNoticeKind::McpPending,
            Some("persisted pending fact".to_string()),
            SystemNoticeBlock::Mcp {
                server_id: Some("server".to_string()),
                operation: None,
                phase: None,
                lifecycle_bit: crate::event::ToolConfigLifecycleBit::Settled(true),
                detail: None,
                confinement_refusal: None,
                pending_sources: Vec::new(),
            },
        )));
        let before = session.messages().to_vec();

        session
            .replace_synthetic_notices(SystemNoticeKind::McpPending, Vec::new())
            .expect("synthetic refresh must coexist with a durable notice of the same kind");
        assert_eq!(session.messages(), before);
    }

    #[test]
    fn replace_synthetic_notices_replaces_projection_beside_persisted_mcp_fact() {
        use crate::types::{SystemNoticeBlock, SystemNoticeKind, SystemNoticeMessage};

        let durable = Message::SystemNotice(SystemNoticeMessage::with_block(
            SystemNoticeKind::McpPending,
            Some("persisted pending fact".to_string()),
            SystemNoticeBlock::Mcp {
                server_id: Some("server".to_string()),
                operation: None,
                phase: None,
                lifecycle_bit: crate::event::ToolConfigLifecycleBit::Settled(true),
                detail: None,
                confinement_refusal: None,
                pending_sources: Vec::new(),
            },
        ));
        let stale = Message::SystemNotice(SystemNoticeMessage::new(
            SystemNoticeKind::McpPending,
            "stale synthetic projection",
        ));
        let fresh = Message::SystemNotice(SystemNoticeMessage::new(
            SystemNoticeKind::McpPending,
            "fresh synthetic projection",
        ));
        let mut session = Session::new();
        session.push(durable.clone());
        session.push(stale);

        session
            .replace_synthetic_notices(SystemNoticeKind::McpPending, vec![fresh.clone()])
            .expect("synthetic refresh beside durable fact");

        assert_eq!(session.messages(), &[durable, fresh]);
    }

    #[test]
    fn replace_synthetic_notices_retains_notices_inside_committed_row_boundary() {
        use crate::types::{SystemNoticeKind, SystemNoticeMessage};

        let stale = Message::SystemNotice(SystemNoticeMessage::new(
            SystemNoticeKind::McpPending,
            "stale inside boundary",
        ));
        let fresh = Message::SystemNotice(SystemNoticeMessage::new(
            SystemNoticeKind::McpPending,
            "fresh projection",
        ));

        // With a store-witnessed committed boundary covering the notice, the
        // refresh retains it and appends only the replacement.
        let mut committed = Session::new();
        committed.push(Message::User(UserMessage::text("before".to_string())));
        committed.push(stale.clone());
        committed.push(Message::User(UserMessage::text("after".to_string())));
        let boundary =
            crate::SessionMessageRowPrefixAccumulator::from_messages(committed.messages())
                .expect("boundary prefix");
        assert!(committed.install_exact_message_row_prefix(boundary));
        committed
            .replace_synthetic_notices(SystemNoticeKind::McpPending, Vec::new())
            .expect("empty refresh over a committed notice");
        assert_eq!(
            committed.messages().len(),
            3,
            "empty refresh retains the committed notice untouched"
        );
        assert!(
            committed.exact_message_row_prefix_at(3).is_some(),
            "the committed boundary witness survives the retention no-op"
        );
        committed
            .replace_synthetic_notices(SystemNoticeKind::McpPending, vec![fresh.clone()])
            .expect("refresh with replacement");
        assert_eq!(committed.messages().len(), 4);
        assert_eq!(&committed.messages()[1], &stale);
        assert_eq!(&committed.messages()[3], &fresh);
        assert!(
            committed.exact_message_row_prefix_at(3).is_some(),
            "the committed boundary witness survives the tail append"
        );

        // Commit the tail notice too, then re-state the same fact: canonical
        // duplicate appends are suppressed, and clearing is a no-op.
        let extended =
            crate::SessionMessageRowPrefixAccumulator::from_messages(committed.messages())
                .expect("extended boundary prefix");
        assert!(committed.install_exact_message_row_prefix(extended));
        committed
            .replace_synthetic_notices(
                SystemNoticeKind::McpPending,
                vec![Message::SystemNotice(SystemNoticeMessage::new(
                    SystemNoticeKind::McpPending,
                    "fresh projection",
                ))],
            )
            .expect("re-stated fact over a fully committed transcript");
        assert_eq!(
            committed.messages().len(),
            4,
            "a canonical duplicate of the retained fact must not append"
        );
        committed
            .replace_synthetic_notices(SystemNoticeKind::McpPending, Vec::new())
            .expect("clearing refresh over fully committed notices");
        assert_eq!(committed.messages().len(), 4);
        committed
            .replace_synthetic_notices(
                SystemNoticeKind::McpPending,
                vec![Message::SystemNotice(SystemNoticeMessage::new(
                    SystemNoticeKind::McpPending,
                    "changed fact",
                ))],
            )
            .expect("changed fact over a fully committed transcript");
        assert_eq!(
            committed.messages().len(),
            5,
            "a genuinely new fact still appends at the tail"
        );

        // Without a committed boundary witness the strip keeps today's shape.
        let mut plain = Session::new();
        plain.push(Message::User(UserMessage::text("before".to_string())));
        plain.push(stale);
        plain.push(Message::User(UserMessage::text("after".to_string())));
        plain
            .replace_synthetic_notices(SystemNoticeKind::McpPending, vec![fresh.clone()])
            .expect("refresh without a committed boundary witness");
        assert_eq!(plain.messages().len(), 3);
        assert!(
            !matches!(&plain.messages()[1], Message::SystemNotice(_)),
            "without a committed witness the stale notice is stripped"
        );
        assert_eq!(&plain.messages()[2], &fresh);
    }

    #[test]
    fn realtime_origin_records_every_provider_item_of_the_committed_assistant_group() {
        let mut session = Session::new();
        let channel = crate::LiveChannelId::new("voice-channel");
        let user = session.append_realtime_transcript_event_for_channel(
            RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "item_user".to_string(),
                previous_item_id: None,
                content_index: 0,
                text: "tell me a story".to_string(),
            },
            channel.clone(),
        );
        assert_eq!(user.materialized_messages.len(), 1);
        // One response, two provider items: the speech was re-keyed into a
        // second item mid-response (the barge-in shape).
        for (item_id, previous, delta) in [
            ("item_a", "item_user", "Once upon"),
            ("item_a", "item_user", " a time"),
            ("item_b", "item_a", ", the end."),
        ] {
            session.append_realtime_transcript_event_for_channel(
                RealtimeTranscriptEvent::AssistantTextDelta {
                    response_id: "resp_story".to_string(),
                    delta_id: format!("evt_{item_id}_{}", delta.len()),
                    item_id: item_id.to_string(),
                    previous_item_id: Some(previous.to_string()),
                    content_index: 0,
                    delta: delta.to_string(),
                },
                channel.clone(),
            );
        }
        let committed = session.append_realtime_transcript_event_for_channel(
            RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "resp_story".to_string(),
                stop_reason: StopReason::EndTurn,
                usage: test_turn_usage(Usage::default()),
            },
            channel,
        );
        assert!(!committed.is_inert());
        assert_eq!(session.messages().len(), 2);

        let Message::User(user) = &session.messages()[0] else {
            panic!("user row")
        };
        let user_origin = user.identity.realtime_origin.as_ref().expect("user origin");
        assert_eq!(user_origin.provider_item_id(), Some("item_user"));
        assert_eq!(user_origin.provider_item_ids(), ["item_user".to_string()]);

        let Message::BlockAssistant(assistant) = &session.messages()[1] else {
            panic!("assistant row")
        };
        let origin = assistant
            .identity
            .realtime_origin
            .as_ref()
            .expect("assistant origin");
        assert_eq!(
            origin.provider_item_ids(),
            ["item_a".to_string(), "item_b".to_string()],
            "both items of the group are attributable to this row"
        );
        assert_eq!(origin.provider_item_id(), Some("item_a"));
        let json = serde_json::to_value(origin).expect("origin json");
        assert_eq!(
            json["provider_item_ids"],
            serde_json::json!(["item_a", "item_b"])
        );
        let restored: crate::types::RealtimeMessageOrigin =
            serde_json::from_value(serde_json::json!({
                "session_id": json["session_id"],
                "channel_id": json["channel_id"],
                "canonical_row_sequence": json["canonical_row_sequence"],
            }))
            .expect("origins committed before the field existed still load");
        assert!(restored.provider_item_ids().is_empty());
    }

    #[test]
    fn live_playback_settled_start_replay_never_reoccupies_the_slot() {
        let channel = crate::LiveChannelId::new("live");
        let interaction = crate::InteractionId::new();
        let start = |session: &mut Session| {
            session.admit_live_assistant_playback_target(&channel, interaction, "a", "item-a", 0)
        };
        let settled = crate::LiveAssistantPlaybackSettlement {
            evidence: crate::LiveAssistantPlaybackEvidence::Unmeasured,
            authoritative_final: None,
            completion: None,
        };
        let close = RealtimeTranscriptEvent::AssistantPlaybackTerminalSettled {
            channel_id: channel.to_string(),
            interaction_id: interaction,
            response_id: "a".into(),
            item_id: "item-a".into(),
            content_index: 0,
            settlement: Box::new(settled.clone()),
        };
        let mut session = Session::new();
        let target = start(&mut session).unwrap();
        session
            .try_append_realtime_transcript_event(close.clone())
            .unwrap();
        let mut wire = serde_json::to_value(&session).unwrap();
        let restored: Session = serde_json::from_value(wire.clone()).unwrap();
        // An earlier writer might have saved the duplicate admission.
        wire["metadata"][SESSION_REALTIME_TRANSCRIPT_STATE_KEY]["assistant_playback_target"] =
            serde_json::to_value(&target).unwrap();
        let legacy: Session = serde_json::from_value(wire).unwrap();
        for mut current in [session, restored, legacy] {
            assert!(current.active_live_assistant_playback_target().is_none());
            let prefix = current.realtime_component_event_prefix().unwrap();
            assert!(matches!(
                start(&mut current),
                Err(crate::error::AgentError::ConfigError(_))
            ));
            assert_eq!(current.realtime_component_event_prefix().unwrap(), prefix);
            assert!(current.active_live_assistant_playback_target().is_none());
            current
                .try_append_realtime_transcript_event(close.clone())
                .unwrap();
            assert!(current.active_live_assistant_playback_target().is_none());
            let next = current
                .admit_live_assistant_playback_target(&channel, interaction, "b", "item-b", 0)
                .unwrap();
            assert!(matches!(
                start(&mut current),
                Err(crate::error::AgentError::ConfigError(_))
            ));
            current
                .try_append_realtime_transcript_event(close.clone())
                .unwrap();
            assert_eq!(current.active_live_assistant_playback_target(), Some(next));
            assert_eq!(
                current.live_assistant_playback_settlement(&channel, interaction, "a", "item-a", 0),
                Some(settled.clone())
            );
            assert!(current.messages().is_empty());
        }
    }

    #[test]
    fn live_playback_duplicate_start_in_verified_sidecar_keeps_settlement_terminal() {
        let channel = crate::LiveChannelId::new("live");
        let interaction = crate::InteractionId::new();
        let start = RealtimeTranscriptEvent::AssistantPlaybackTargetAdmitted {
            channel_id: channel.to_string(),
            interaction_id: interaction,
            response_id: "a".into(),
            item_id: "item-a".into(),
            content_index: 0,
        };
        let close = RealtimeTranscriptEvent::AssistantPlaybackTerminalSettled {
            channel_id: channel.to_string(),
            interaction_id: interaction,
            response_id: "a".into(),
            item_id: "item-a".into(),
            content_index: 0,
            settlement: Box::new(crate::LiveAssistantPlaybackSettlement {
                evidence: crate::LiveAssistantPlaybackEvidence::Unmeasured,
                authoritative_final: None,
                completion: None,
            }),
        };
        let mut session = Session::new();
        let resolved = RealtimeTranscriptEvent::AssistantPlaybackTargetResolved {
            channel_id: channel.to_string(),
            interaction_id: interaction,
            response_id: "a".into(),
            item_id: "item-a".into(),
            content_index: 0,
        };
        for event in [
            start.clone(),
            close.clone(),
            start.clone(),
            close,
            start,
            resolved,
        ] {
            session.try_append_realtime_transcript_event(event).unwrap();
            if session
                .live_assistant_playback_settlement(&channel, interaction, "a", "item-a", 0)
                .is_some()
            {
                assert!(session.active_live_assistant_playback_target().is_none());
            }
        }
        assert!(session.active_live_assistant_playback_target().is_none());
        let suffix = session
            .prepare_realtime_component_event_suffix()
            .unwrap()
            .unwrap();
        let rows = suffix
            .events()
            .iter()
            .enumerate()
            .map(|(offset, event)| {
                crate::StoredComponentEventRow::new(offset as u64, event.bytes().to_vec())
            })
            .collect();
        let verified =
            crate::VerifiedComponentEventSequence::verify_full(suffix.successor().clone(), rows)
                .unwrap();
        session
            .install_verified_realtime_component_sequence(&verified)
            .unwrap();
        assert!(session.active_live_assistant_playback_target().is_none());
        assert!(
            session
                .live_assistant_playback_settlement(&channel, interaction, "a", "item-a", 0)
                .is_some()
        );
    }

    #[test]
    fn live_playback_conflicts_preserve_target_and_realtime_prefix() {
        let mut session = Session::new();
        let channel = crate::LiveChannelId::new("first");
        let other = crate::LiveChannelId::new("second");
        let interaction = crate::InteractionId::new();
        let next = crate::InteractionId::new();
        let target = session
            .admit_live_assistant_playback_target(&channel, interaction, "response", "item", 0)
            .unwrap();
        let before = serde_json::to_value(&session).unwrap();
        let prefix = session.realtime_component_event_prefix().unwrap();
        assert_eq!(
            session
                .admit_live_assistant_playback_target(&channel, interaction, "response", "item", 0)
                .unwrap(),
            target
        );
        assert!(matches!(
            session.admit_live_assistant_playback_target(&channel, next, "response", "item", 0),
            Err(crate::error::AgentError::ConfigError(_))
        ));
        assert!(matches!(
            session.admit_live_assistant_playback_target_with_context_observation(
                &other,
                next,
                "next",
                "next-item",
                0,
                Some(crate::LiveContextObservationId::new(
                    "captured",
                    other.clone()
                )),
            ),
            Err(crate::error::AgentError::ConfigError(_))
        ));
        assert!(matches!(
            session.observe_live_assistant_playback_terminal(
                &channel,
                next,
                "response",
                "item",
                0,
                crate::LiveAssistantPlaybackEvidence::Unmeasured,
                StopReason::Cancelled,
                test_turn_usage(Usage::default()),
            ),
            Err(crate::error::AgentError::ConfigError(_))
        ));
        assert!(matches!(
            session.resolve_live_assistant_playback_target(
                &other,
                interaction,
                "response",
                "item",
                0
            ),
            Err(crate::error::AgentError::ConfigError(_))
        ));
        assert_eq!(
            session.active_live_assistant_playback_target(),
            Some(target)
        );
        assert_eq!(session.realtime_component_event_prefix().unwrap(), prefix);
        assert_eq!(serde_json::to_value(&session).unwrap(), before);
        session
            .resolve_live_assistant_playback_target(&channel, interaction, "response", "item", 0)
            .unwrap();
        assert!(session.active_live_assistant_playback_target().is_none());
        let next_target = session
            .admit_live_assistant_playback_target(&other, next, "next", "next-item", 0)
            .unwrap();
        assert!(next_target.context_observation_id().is_none());
    }

    #[test]
    fn live_realtime_rejection_rolls_back_channel_and_context() {
        let mut session = Session::new();
        let channel = crate::LiveChannelId::new("live");
        session
            .try_append_realtime_transcript_event(
                RealtimeTranscriptEvent::AssistantTranscriptDelta {
                    response_id: "response".into(),
                    delta_id: "delta".into(),
                    item_id: "item".into(),
                    previous_item_id: None,
                    content_index: 0,
                    delta: "spoken".into(),
                },
            )
            .unwrap();
        let before = serde_json::to_value(&session).unwrap();
        let prefix = session.realtime_component_event_prefix().unwrap();
        let observation = crate::LiveContextObservationId::new("captured", channel.clone());
        // Valid evidence, but no active target. Generated authority refuses
        // the snapshot after tentative item origin and context stamping.
        let snapshot = RealtimeTranscriptEvent::AssistantPlaybackSnapshotCommitted {
            channel_id: channel.to_string(),
            interaction_id: crate::InteractionId::new(),
            response_id: "response".into(),
            item_id: "item".into(),
            content_index: 0,
            text: "spoken".into(),
            evidence: crate::LiveAssistantPlaybackEvidence::CallerConfirmedSnapshot(
                "spoken".into(),
            ),
        }
        .with_context_observation(Some(observation.clone()));
        assert!(matches!(
            session.try_append_realtime_transcript_event_for_channel(snapshot, channel.clone()),
            Err(crate::error::AgentError::ConfigError(_))
        ));
        let malformed = RealtimeTranscriptEvent::UserContentFinal {
            idempotency_key: "bad-image".into(),
            item_id: "image".into(),
            previous_item_id: None,
            content_index: 0,
            content: Vec::new(),
        }
        .with_context_observation(Some(observation));
        let rejected = session
            .try_append_realtime_transcript_event_for_channel(malformed, channel)
            .unwrap();
        assert!(matches!(
            rejected.user_content,
            Some(crate::RealtimeUserContentApplyOutcome::RejectedInvalidIdentity { .. })
        ));
        assert_eq!(session.realtime_component_event_prefix().unwrap(), prefix);
        assert_eq!(serde_json::to_value(&session).unwrap(), before);
    }

    #[test]
    fn live_playback_corrupt_persisted_target_still_fails_restore() {
        let mut session = Session::new();
        session
            .admit_live_assistant_playback_target(
                &crate::LiveChannelId::new("live"),
                crate::InteractionId::new(),
                "response",
                "item",
                0,
            )
            .unwrap();
        let mut wire = serde_json::to_value(&session).unwrap();
        let restored = serde_json::from_value::<Session>(wire.clone()).unwrap();
        assert_eq!(
            restored.active_live_assistant_playback_target(),
            session.active_live_assistant_playback_target()
        );
        wire["metadata"][SESSION_REALTIME_TRANSCRIPT_STATE_KEY]["assistant_playback_target"]["item_id"] =
            serde_json::json!("");
        assert!(serde_json::from_value::<Session>(wire).is_err());
    }

    #[test]
    fn deferred_realtime_user_keeps_its_origin_across_other_channel_release_and_restore() {
        for releasing_channel in [None, Some(crate::LiveChannelId::new("release-channel"))] {
            let mut session = Session::new();
            let original_channel = crate::LiveChannelId::new("original-channel");
            let held = session.append_realtime_transcript_event_for_channel(
                RealtimeTranscriptEvent::UserTranscriptFinal {
                    item_id: "waiting-user".to_string(),
                    previous_item_id: Some("predecessor".to_string()),
                    content_index: 0,
                    text: "original spoken user".to_string(),
                },
                original_channel.clone(),
            );
            assert!(held.materialized_messages.is_empty());
            let mut restored: Session =
                serde_json::from_slice(&serde_json::to_vec(&session).unwrap()).unwrap();
            let event = RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "predecessor".to_string(),
                previous_item_id: None,
                content_index: 0,
                text: "unblocking user".to_string(),
            };
            match releasing_channel.clone() {
                Some(channel) => {
                    restored.append_realtime_transcript_event_for_channel(event, channel);
                }
                None => {
                    restored.append_realtime_transcript_event(event);
                }
            }
            assert_eq!(restored.messages().len(), 2);
            let Message::User(first) = &restored.messages()[0] else {
                panic!("first user")
            };
            let Message::User(second) = &restored.messages()[1] else {
                panic!("second user")
            };
            assert!(second.identity.realtime_origin.as_ref().unwrap().matches(
                restored.id(),
                &original_channel,
                2
            ));
            match releasing_channel {
                Some(channel) => assert!(first.identity.realtime_origin.as_ref().unwrap().matches(
                    restored.id(),
                    &channel,
                    1
                )),
                None => assert!(first.identity.realtime_origin.is_none()),
            }
        }
    }

    #[test]
    fn realtime_row_origin_roundtrips_but_cannot_authorize_rewrite_or_fork() {
        let mut session = Session::new();
        let channel = crate::LiveChannelId::new("origin-channel");
        session.append_realtime_transcript_event_for_channel(
            RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "origin-item".to_string(),
                previous_item_id: None,
                content_index: 0,
                text: "actually spoken".to_string(),
            },
            channel.clone(),
        );
        let Message::User(user) = &session.messages()[0] else {
            panic!("user row")
        };
        let origin = user
            .identity
            .realtime_origin
            .as_ref()
            .expect("materializer provenance");
        assert!(origin.matches(session.id(), &channel, 1));
        assert!(!origin.matches(session.id(), &crate::LiveChannelId::new("replacement"), 1));
        assert!(!origin.matches(session.id(), &channel, 2));
        let fork = session.fork();
        assert!(!origin.matches(fork.id(), &channel, 1));
        let decoded: Message =
            serde_json::from_slice(&serde_json::to_vec(&session.messages()[0]).unwrap()).unwrap();
        let Message::User(decoded) = decoded else {
            panic!("decoded user")
        };
        assert_eq!(decoded.identity.realtime_origin.as_ref(), Some(origin));
        let mut changed = session.messages()[0].clone();
        let Message::User(changed_user) = &mut changed else {
            panic!("changed user")
        };
        changed_user.content = crate::ContentBlock::text_vec("caller-edited text".to_string());
        let revision = session.transcript_revision().unwrap();
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![changed],
                TranscriptRewriteReason::new("ordinary edit"),
                None,
                Some(revision),
            )
            .expect("rewrite through canonical owner");
        let Message::User(rewritten) = &session.messages()[0] else {
            panic!("rewritten user")
        };
        assert!(
            rewritten.identity.realtime_origin.is_none(),
            "a caller cannot retain already-present authority while rewriting content"
        );
    }

    #[test]
    fn transcript_rewrite_preserves_full_assistant_block_trace() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text(
            "run the trace".to_string(),
        )));
        session.push(Message::BlockAssistant(BlockAssistantMessage::new(
            vec![AssistantBlock::Text {
                text: "original assistant trace".to_string(),
                meta: None,
            }],
            StopReason::EndTurn,
        )));

        let parent_revision = session.transcript_revision().expect("parent revision");
        let replacement = vec![
            Message::BlockAssistant(BlockAssistantMessage::new(
                vec![
                    AssistantBlock::Text {
                        text: "compacted assistant trace".to_string(),
                        meta: None,
                    },
                    AssistantBlock::ToolUse {
                        id: "toolu_trace".to_string(),
                        name: "trace_probe".to_string(),
                        args: serde_json::value::RawValue::from_string(
                            r#"{"path":"N-3"}"#.to_string(),
                        )
                        .expect("valid tool args"),
                        meta: None,
                    },
                ],
                StopReason::ToolUse,
            )),
            Message::tool_results(vec![ToolResult::new(
                "toolu_trace".to_string(),
                "trace complete".to_string(),
                false,
            )]),
        ];

        let commit = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                replacement,
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                Some(parent_revision.clone()),
            )
            .expect("rewrite should commit");

        assert_eq!(commit.parent_revision, parent_revision);
        let current = session
            .transcript_revision_messages(&commit.revision)
            .expect("history state should decode")
            .expect("current revision should be retained");
        let Message::BlockAssistant(assistant) = &current[1] else {
            panic!("replacement should remain a block assistant message");
        };
        assert!(assistant.blocks.iter().any(|block| matches!(
            block,
            AssistantBlock::ToolUse { name, args, .. }
                if name == "trace_probe" && args.get().contains("\"N-3\"")
        )));

        let parent = session
            .transcript_revision_messages(&parent_revision)
            .expect("history state should decode")
            .expect("parent revision should remain retained");
        assert!(matches!(
            &parent[1],
            Message::BlockAssistant(assistant)
                if block_assistant_text(assistant).contains("original assistant trace")
        ));
    }

    #[test]
    fn transcript_rewrite_rejects_trailing_block_assistant_tool_call() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("question".to_string())));
        session.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "plain answer".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: crate::types::message_timestamp_now(),
            assistant_message_id: None,
        }));
        let parent_revision = session.transcript_revision().expect("parent revision");

        let err = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::ToolUse {
                        id: "toolu_1".to_string(),
                        name: "lookup".to_string(),
                        args: serde_json::value::RawValue::from_string("{}".to_string())
                            .expect("valid args"),
                        meta: None,
                    }],
                    StopReason::ToolUse,
                ))],
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                Some(parent_revision),
            )
            .expect_err("rewrite should reject trailing unresolved block-assistant tool call");
        assert!(matches!(
            err,
            TranscriptEditError::InvalidTranscriptShape(_)
        ));
    }

    #[test]
    fn transcript_rewrite_rejects_no_op_self_edge() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text(
            "keep this exact transcript".to_string(),
        )));
        session.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "unchanged".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: crate::types::message_timestamp_now(),
            assistant_message_id: None,
        }));

        let parent_revision = session.transcript_revision().expect("parent revision");
        let err = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![session.messages()[1].clone()],
                TranscriptRewriteReason::new("retry"),
                Some("unit-test".to_string()),
                Some(parent_revision.clone()),
            )
            .expect_err("same-content rewrite should not emit a self-edge commit");

        assert!(matches!(
            err,
            TranscriptEditError::NoOpRewrite { revision } if revision == parent_revision
        ));
        assert!(
            session
                .transcript_history_state()
                .expect("history state should decode")
                .is_none()
        );
    }

    #[test]
    fn transcript_rewrite_run_boundary_guard_accepts_rewrite_then_append() {
        let mut original = Session::new();
        original.push(Message::User(UserMessage::text("question".to_string())));
        original.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "verbose answer".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: crate::types::message_timestamp_now(),
            assistant_message_id: None,
        }));

        let parent_revision = original.transcript_revision().expect("parent revision");
        let mut incoming = original.clone();
        incoming
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::Text {
                        text: "compact answer".to_string(),
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: crate::types::TranscriptMessageIdentity::default(),
                    created_at: crate::types::message_timestamp_now(),
                    assistant_message_id: None,
                })],
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                Some(parent_revision),
            )
            .expect("rewrite should commit");
        incoming.push(Message::User(UserMessage::text("follow-up".to_string())));
        incoming.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "follow-up answer".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: crate::types::message_timestamp_now(),
            assistant_message_id: None,
        }));

        crate::session_store::run_boundary_snapshot_save_guard(&incoming, Some(&original))
            .expect("rewrite plus appended turn should be a valid run-boundary commit");
    }

    #[test]
    fn transcript_rewrite_rejects_orphaned_tool_results() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("use a tool".to_string())));
        session.push(Message::BlockAssistant(BlockAssistantMessage::new(
            vec![AssistantBlock::ToolUse {
                id: "toolu_1".to_string(),
                name: "lookup".to_string(),
                args: serde_json::value::RawValue::from_string("{}".to_string())
                    .expect("valid args"),
                meta: None,
            }],
            StopReason::ToolUse,
        )));
        session.push(Message::tool_results(vec![ToolResult::new(
            "toolu_1".to_string(),
            "done".to_string(),
            false,
        )]));
        let parent_revision = session.transcript_revision().expect("parent revision");

        let err = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::Text {
                        text: "no tool after all".to_string(),
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: crate::types::TranscriptMessageIdentity::default(),
                    created_at: crate::types::message_timestamp_now(),
                    assistant_message_id: None,
                })],
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                Some(parent_revision),
            )
            .expect_err("rewrite should reject stranded tool results");
        assert!(matches!(
            err,
            TranscriptEditError::InvalidTranscriptShape(_)
        ));
    }

    #[test]
    fn transcript_rewrite_rejects_trailing_assistant_tool_call() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("question".to_string())));
        session.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "plain answer".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: crate::types::message_timestamp_now(),
            assistant_message_id: None,
        }));
        let parent_revision = session.transcript_revision().expect("parent revision");

        let err = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::ToolUse {
                        id: "toolu_1".to_string(),
                        name: "lookup".to_string(),
                        args: serde_json::value::RawValue::from_string("{}".to_string())
                            .expect("valid args"),
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::ToolUse),
                    identity: crate::types::TranscriptMessageIdentity::default(),
                    created_at: crate::types::message_timestamp_now(),
                    assistant_message_id: None,
                })],
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                Some(parent_revision),
            )
            .expect_err("rewrite should reject trailing unresolved tool call");
        assert!(matches!(
            err,
            TranscriptEditError::InvalidTranscriptShape(_)
        ));
    }

    #[test]
    fn transcript_rewrite_rejects_duplicate_tool_results() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("use a tool".to_string())));
        session.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "plain answer".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: crate::types::message_timestamp_now(),
            assistant_message_id: None,
        }));
        let parent_revision = session.transcript_revision().expect("parent revision");

        let err = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![
                    Message::BlockAssistant(BlockAssistantMessage::new(
                        vec![AssistantBlock::ToolUse {
                            id: "toolu_1".to_string(),
                            name: "lookup".to_string(),
                            args: serde_json::value::RawValue::from_string("{}".to_string())
                                .expect("valid args"),
                            meta: None,
                        }],
                        StopReason::ToolUse,
                    )),
                    Message::tool_results(vec![
                        ToolResult::new("toolu_1".to_string(), "one".to_string(), false),
                        ToolResult::new("toolu_1".to_string(), "two".to_string(), false),
                    ]),
                ],
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                Some(parent_revision),
            )
            .expect_err("rewrite should reject duplicate tool results");
        assert!(matches!(
            err,
            TranscriptEditError::InvalidTranscriptShape(_)
        ));
    }

    #[test]
    fn transcript_rewrite_record_rejects_prefix_or_suffix_tampering() {
        let mut session = Session::new();
        session.push(Message::System(SystemMessage::new("keep prefix")));
        session.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "verbose answer".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: crate::types::message_timestamp_now(),
            assistant_message_id: None,
        }));
        session.push(Message::User(UserMessage::text("keep suffix".to_string())));

        let parent_revision = session.transcript_revision().expect("parent revision");
        let commit = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::Text {
                        text: "compact answer".to_string(),
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: crate::types::TranscriptMessageIdentity::default(),
                    created_at: crate::types::message_timestamp_now(),
                    assistant_message_id: None,
                })],
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                Some(parent_revision),
            )
            .expect("rewrite should commit");
        let state = session
            .transcript_history_state()
            .expect("history state should decode")
            .expect("history state should exist");
        let record = rewrite_record_at(&state, 0);
        let parent_body = record.parent_body;
        let revision_body = record.revision_body;

        let mut forged_body = revision_body;
        forged_body.messages[0] = Message::System(SystemMessage::new("tampered prefix"));
        forged_body.revision =
            transcript_messages_digest(&forged_body.messages).expect("forged digest");
        let mut forged_commit = commit;
        forged_commit.revision = forged_body.revision.clone();
        let err = TranscriptRewriteRecord::new(forged_commit, parent_body, forged_body)
            .expect_err("record validation must reject changes outside selected span");
        assert!(
            err.to_string().contains("before the selected span"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn transcript_rewrite_replay_allows_normal_turn_revisions_between_rewrites() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("first".to_string())));
        session.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "verbose first answer".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: crate::types::message_timestamp_now(),
            assistant_message_id: None,
        }));

        let first_parent = session.transcript_revision().expect("first parent");
        let first_commit = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::Text {
                        text: "compact first answer".to_string(),
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: crate::types::TranscriptMessageIdentity::default(),
                    created_at: crate::types::message_timestamp_now(),
                    assistant_message_id: None,
                })],
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                Some(first_parent),
            )
            .expect("first rewrite");

        session.push(Message::User(UserMessage::text("normal turn".to_string())));
        session.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "verbose second answer".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: crate::types::message_timestamp_now(),
            assistant_message_id: None,
        }));
        let bridge_parent = session
            .transcript_revision()
            .expect("normal turn should advance transcript head");
        assert_ne!(bridge_parent, first_commit.revision);
        validate_transcript_history_state(
            &session
                .transcript_history_state()
                .expect("history state should decode")
                .expect("history state should exist"),
        )
        .expect("normal turn head may legitimately differ from last rewrite commit");

        let second_commit = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 3, end: 4 },
                vec![Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::Text {
                        text: "compact second answer".to_string(),
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: crate::types::TranscriptMessageIdentity::default(),
                    created_at: crate::types::message_timestamp_now(),
                    assistant_message_id: None,
                })],
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                Some(bridge_parent.clone()),
            )
            .expect("second rewrite");

        let state = session
            .transcript_history_state()
            .expect("history state should decode")
            .expect("history state should exist");
        let records =
            (0..state.commit_count()).map(|edge_index| rewrite_record_at(&state, edge_index));

        let replayed = TranscriptHistoryState::from_rewrite_records(records)
            .expect("rewrite replay should accept normal-turn bridge revisions")
            .expect("rewrite records should exist");
        assert_eq!(replayed.head(), second_commit.revision);
        assert!(replayed.contains_revision(&bridge_parent));
    }

    #[test]
    fn transcript_rewrite_replay_rejects_branched_rewrite_records() {
        let mut base = Session::new();
        base.push(Message::User(UserMessage::text("question".to_string())));
        base.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "verbose answer".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: crate::types::message_timestamp_now(),
            assistant_message_id: None,
        }));
        let parent = base.transcript_revision().expect("parent revision");

        let mut first = base.clone();
        first
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::Text {
                        text: "first compact answer".to_string(),
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: crate::types::TranscriptMessageIdentity::default(),
                    created_at: crate::types::message_timestamp_now(),
                    assistant_message_id: None,
                })],
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                Some(parent.clone()),
            )
            .expect("first rewrite");
        let first_state = first
            .transcript_history_state()
            .expect("first state decodes")
            .expect("first state exists");

        let mut second = base;
        second
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::Text {
                        text: "second compact answer".to_string(),
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: crate::types::TranscriptMessageIdentity::default(),
                    created_at: crate::types::message_timestamp_now(),
                    assistant_message_id: None,
                })],
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                Some(parent),
            )
            .expect("second rewrite");
        let second_state = second
            .transcript_history_state()
            .expect("second state decodes")
            .expect("second state exists");

        let err = TranscriptHistoryState::from_rewrite_records(vec![
            rewrite_record_at(&first_state, 0),
            rewrite_record_at(&second_state, 0),
        ])
        .expect_err("branched rewrite records must not replay as a linear source history");
        assert!(
            err.to_string()
                .contains("not expected contiguous generation"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn internal_message_rewrites_refresh_transcript_history_head() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("question".to_string())));
        session.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "verbose answer".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: crate::types::message_timestamp_now(),
            assistant_message_id: None,
        }));

        let parent = session.transcript_revision().expect("parent revision");
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::Text {
                        text: "compact answer".to_string(),
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: crate::types::TranscriptMessageIdentity::default(),
                    created_at: crate::types::message_timestamp_now(),
                    assistant_message_id: None,
                })],
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                Some(parent),
            )
            .expect("rewrite should commit");

        session.push(Message::User(UserMessage::text(
            "notice-bearing turn".to_string(),
        )));
        let retained = session
            .messages()
            .iter()
            .filter(|message| {
                !matches!(
                    message,
                    Message::User(user)
                        if user.content.iter().any(|block| matches!(
                            block,
                            ContentBlock::Text { text } if text.contains("notice-bearing")
                        ))
                )
            })
            .cloned()
            .collect();
        session
            .replace_messages_internal(
                retained,
                TranscriptRewriteReason::new("synthetic_notice_cleanup"),
            )
            .expect("retain should commit internal rewrite");
        let retained_digest =
            transcript_messages_digest(session.messages()).expect("retained digest");
        assert_eq!(
            session.transcript_revision().expect("retained head"),
            retained_digest
        );

        session
            .replace_messages_internal(
                vec![
                    Message::User(UserMessage::text("compacted question".to_string())),
                    Message::BlockAssistant(BlockAssistantMessage {
                        blocks: vec![AssistantBlock::Text {
                            text: "compacted answer".to_string(),
                            meta: None,
                        }],
                        stop_reason: Some(StopReason::EndTurn),
                        identity: crate::types::TranscriptMessageIdentity::default(),
                        created_at: crate::types::message_timestamp_now(),
                        assistant_message_id: None,
                    }),
                ],
                TranscriptRewriteReason::new("compaction"),
            )
            .expect("replace should commit internal rewrite");
        let replaced_digest =
            transcript_messages_digest(session.messages()).expect("replaced digest");
        assert_eq!(
            session.transcript_revision().expect("replaced head"),
            replaced_digest
        );
        let state = session
            .transcript_history_state()
            .expect("history state should decode")
            .expect("history state should exist");
        assert!(state.contains_revision(&replaced_digest));
        validate_transcript_history_state(&state).expect("history state remains valid");
    }

    #[test]
    fn append_system_message_preserves_exact_prefix_without_rewriting_history() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("question".to_string())));
        session.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "verbose answer".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: crate::types::message_timestamp_now(),
            assistant_message_id: None,
        }));

        let parent = session.transcript_revision().expect("parent revision");
        let rewrite = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::Text {
                        text: "compact answer".to_string(),
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: crate::types::TranscriptMessageIdentity::default(),
                    created_at: crate::types::message_timestamp_now(),
                    assistant_message_id: None,
                })],
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                Some(parent),
            )
            .expect("rewrite should commit");
        let graph_before = session
            .validated_transcript_history_state()
            .expect("history validation")
            .expect("audited graph");
        let messages_before = session.messages().to_vec();

        session.append_system_message("durable system prompt".to_string());

        assert_eq!(
            &session.messages()[..messages_before.len()],
            messages_before.as_slice(),
            "setting a System prompt must preserve every existing message as an exact prefix"
        );
        assert!(matches!(
            session.messages().last(),
            Some(Message::System(system)) if system.content == "durable system prompt"
        ));
        let head = session
            .transcript_revision()
            .expect("live system prompt digest");
        assert_ne!(head, rewrite.revision);
        assert_eq!(
            head,
            transcript_messages_digest(session.messages()).expect("current digest")
        );
        let graph_after = session
            .validated_transcript_history_state()
            .expect("history validation")
            .expect("audited graph");
        assert!(
            graph_before.shares_exact_state_with(&graph_after),
            "mechanical prompt mutation must preserve the exact audited graph authority"
        );
        assert!(
            session
                .transcript_revision_messages(&head)
                .expect("history state should decode")
                .is_none(),
            "live message digests are not retained graph revisions"
        );
        let state = session
            .transcript_history_state()
            .expect("history state should decode")
            .expect("history state should exist");
        assert_eq!(state.head(), rewrite.revision);
        validate_transcript_history_state(&state).expect("audited graph remains valid");
    }

    #[test]
    fn apply_transcript_history_state_uses_latest_commit_time_for_restored_head() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("question".to_string())));
        session.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "verbose answer".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: crate::types::message_timestamp_now(),
            assistant_message_id: None,
        }));
        let original_messages = session.messages().to_vec();
        let parent = session.transcript_revision().expect("parent revision");
        let compact = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::Text {
                        text: "compact answer".to_string(),
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: crate::types::TranscriptMessageIdentity::default(),
                    created_at: crate::types::message_timestamp_now(),
                    assistant_message_id: None,
                })],
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                Some(parent.clone()),
            )
            .expect("rewrite should commit");

        let restore = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange {
                    start: 0,
                    end: session.messages().len(),
                },
                original_messages.clone(),
                TranscriptRewriteReason::new("restore"),
                Some("unit-test".to_string()),
                Some(compact.revision),
            )
            .expect("restore should commit");
        assert_eq!(restore.revision, parent);

        let state = session
            .transcript_history_state()
            .expect("history state should decode")
            .expect("history state should exist");
        let restored_body_created_at = state
            .materialize_revision(&restore.revision)
            .expect("restored body should be retained")
            .created_at;
        assert_eq!(
            restored_body_created_at, restore.committed_at,
            "restoring a repeated revision selects its latest occurrence timestamp"
        );

        let mut replayed = Session::new();
        replayed
            .apply_transcript_history_state(state)
            .expect("replay should materialize restored head");
        assert_eq!(
            serde_json::to_value(replayed.messages()).expect("replayed serializes"),
            serde_json::to_value(&original_messages).expect("original serializes")
        );
        assert_eq!(replayed.updated_at(), restore.committed_at);
    }

    #[test]
    fn validated_bridge_parent_materialization_preserves_its_selected_head() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("question".to_string())));
        session.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "verbose answer".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: crate::types::message_timestamp_now(),
            assistant_message_id: None,
        }));

        let first_parent = session.transcript_revision().expect("first parent");
        let _first = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::Text {
                        text: "compact answer".to_string(),
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: crate::types::TranscriptMessageIdentity::default(),
                    created_at: crate::types::message_timestamp_now(),
                    assistant_message_id: None,
                })],
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                Some(first_parent),
            )
            .expect("first rewrite should commit");

        session.push(Message::User(UserMessage::text("follow up".to_string())));
        session.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "verbose follow-up".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: crate::types::message_timestamp_now(),
            assistant_message_id: None,
        }));
        let bridge_messages = session.messages().to_vec();
        let bridge_revision = session.transcript_revision().expect("bridge revision");

        let second = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 3, end: 4 },
                vec![Message::BlockAssistant(BlockAssistantMessage {
                    blocks: vec![AssistantBlock::Text {
                        text: "compact follow-up".to_string(),
                        meta: None,
                    }],
                    stop_reason: Some(StopReason::EndTurn),
                    identity: crate::types::TranscriptMessageIdentity::default(),
                    created_at: crate::types::message_timestamp_now(),
                    assistant_message_id: None,
                })],
                TranscriptRewriteReason::new("compaction"),
                Some("unit-test".to_string()),
                Some(bridge_revision.clone()),
            )
            .expect("second rewrite should commit");
        assert_ne!(second.revision, bridge_revision);

        let full = session
            .transcript_history_state()
            .expect("history state should decode")
            .expect("history state should exist");
        assert_eq!(full.head(), second.revision);
        let bridge_body = ValidatedTranscriptHistory::seal_owned(full)
            .expect("full graph should seal")
            .materialize_rewrite_parent(&second)
            .expect("the exact rewrite occurrence must materialize its bridge parent");
        assert_eq!(
            bridge_body.revision, bridge_revision,
            "explicit parent materialization must preserve the selected bridge revision"
        );
        assert_eq!(
            serde_json::to_value(&bridge_body.messages).expect("projection serializes"),
            serde_json::to_value(&bridge_messages).expect("bridge serializes")
        );
    }

    #[test]
    fn exact_rewrite_occurrence_projection_orders_digest_recurrence() {
        let message_a = Message::User(UserMessage::text("A".to_string()));
        let message_b = Message::User(UserMessage::text("B".to_string()));
        let mut session = Session::new();
        session.push(message_a.clone());
        let revision_a = session.transcript_revision().expect("A revision");

        let first_b = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![message_b.clone()],
                TranscriptRewriteReason::new("A-to-B"),
                Some("unit-test".to_string()),
                Some(revision_a.clone()),
            )
            .expect("first B occurrence should commit");
        let back_to_a = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![message_a.clone()],
                TranscriptRewriteReason::new("B-to-A"),
                Some("unit-test".to_string()),
                Some(first_b.revision.clone()),
            )
            .expect("second A occurrence should commit");
        let second_b = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![message_b.clone()],
                TranscriptRewriteReason::new("A-to-B-again"),
                Some("unit-test".to_string()),
                Some(back_to_a.revision.clone()),
            )
            .expect("second B occurrence should commit");

        assert_eq!(back_to_a.revision, revision_a);
        assert_eq!(second_b.revision, first_b.revision);
        let graph = session
            .transcript_history_state()
            .expect("history state should decode")
            .expect("history state should exist");
        let sealed =
            ValidatedTranscriptHistory::seal_owned(graph).expect("recurrence graph should seal");

        for (generation, commit, parent_message, revision_message) in [
            (1_u64, &first_b, &message_a, &message_b),
            (2_u64, &back_to_a, &message_b, &message_a),
            (3_u64, &second_b, &message_a, &message_b),
        ] {
            assert_eq!(commit.rewrite_generation, generation);

            let before = sealed
                .materialize_rewrite_parent(commit)
                .expect("exact parent occurrence should materialize");
            assert_eq!(before.messages, std::slice::from_ref(parent_message));

            let mut after = Session::new();
            after
                .apply_validated_transcript_history_state(
                    sealed
                        .project_at_rewrite_commit(commit)
                        .expect("exact rewrite occurrence should project"),
                )
                .expect("exact rewrite occurrence should materialize");
            assert_eq!(after.messages(), std::slice::from_ref(revision_message));
            let after_graph = after
                .transcript_history_state()
                .expect("rewrite graph should decode")
                .expect("rewrite graph should exist");
            assert_eq!(
                after_graph.commit_count(),
                usize::try_from(generation).expect("test generation fits usize")
            );
            assert_eq!(
                after_graph.last_commit(),
                Some(commit),
                "the projection must end at this occurrence, not a later equal digest"
            );
        }

        let latest_b = sealed
            .project_at_revision(&first_b.revision)
            .expect("content lookup should remain available");
        assert_eq!(
            latest_b.commit_count(),
            3,
            "digest-only lookup intentionally selects the latest matching occurrence"
        );
    }

    #[test]
    fn proved_rewrite_parent_projection_preserves_appends_and_prior_graph() {
        let message_a = Message::User(UserMessage::text("A".to_string()));
        let message_b = Message::User(UserMessage::text("B".to_string()));
        let message_c = Message::User(UserMessage::text("C".to_string()));
        let message_d = Message::User(UserMessage::text("D".to_string()));
        let message_e = Message::User(UserMessage::text("E".to_string()));
        let mut session = Session::new();
        session.push(message_a);
        session.push(message_b.clone());
        let first_parent = session.messages().to_vec();
        let first_parent_revision = session
            .transcript_revision()
            .expect("first parent revision");
        let first = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![message_c.clone()],
                TranscriptRewriteReason::new("first rewrite"),
                Some("unit-test".to_string()),
                Some(first_parent_revision),
            )
            .expect("first rewrite should commit");

        session.push(message_d.clone());
        let second_parent = session.messages().to_vec();
        let second_parent_revision = session
            .transcript_revision()
            .expect("second parent revision");
        let second = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![message_e],
                TranscriptRewriteReason::new("second rewrite"),
                Some("unit-test".to_string()),
                Some(second_parent_revision),
            )
            .expect("second rewrite should commit");
        let sealed = session
            .validated_transcript_history_state()
            .expect("history should validate")
            .expect("rewritten session should carry history");

        let projected_first_parent = session
            .with_validated_transcript_rewrite_parent_projection(&sealed, &first)
            .expect("first parent should project");
        assert_eq!(projected_first_parent.messages(), first_parent);
        assert_eq!(
            projected_first_parent
                .transcript_rewrite_generation()
                .expect("first parent generation"),
            0
        );
        assert_eq!(
            projected_first_parent
                .transcript_revision()
                .expect("first projected parent revision"),
            first.parent_revision
        );

        let projected_second_parent = session
            .with_validated_transcript_rewrite_parent_projection(&sealed, &second)
            .expect("second parent should project");
        assert_eq!(projected_second_parent.messages(), second_parent);
        assert_eq!(
            projected_second_parent
                .transcript_rewrite_generation()
                .expect("second parent generation"),
            1
        );
        assert_eq!(
            projected_second_parent
                .transcript_revision()
                .expect("second projected parent revision"),
            second.parent_revision
        );
        let preceding_graph = projected_second_parent
            .validated_transcript_history_state()
            .expect("preceding graph should validate")
            .expect("second parent should retain the first occurrence");
        assert_eq!(preceding_graph.commit_count(), 1);
        assert_eq!(preceding_graph.last_commit(), Some(&first));
        assert_eq!(
            projected_second_parent.messages(),
            &[message_c, message_b, message_d]
        );
    }

    #[test]
    fn test_session_new() {
        let session = Session::new();
        assert_eq!(session.version(), SESSION_VERSION);
        assert!(session.messages().is_empty());
        assert!(session.created_at() <= session.updated_at());
    }

    #[test]
    fn only_the_original_allocation_or_one_of_its_clones_can_claim_the_id() {
        let session = Session::new();
        let alias = session.clone();
        let id = session.id().clone();
        let wire = serde_json::to_vec(&session).expect("encode the unclaimed seed");
        let restored: Session = serde_json::from_slice(&wire).expect("read the seed");
        assert!(restored.fresh_allocation().is_none());
        assert!(Session::with_id(id.clone()).fresh_allocation().is_none());
        assert!(session.fork().fresh_allocation().is_none());
        assert!(session.fork_at(0).fresh_allocation().is_none());
        let original = session.fresh_allocation().expect("original allocation");
        assert!(!original.claim_for(&SessionId::new()));
        assert!(
            alias
                .fresh_allocation()
                .expect("same allocation")
                .claim_for(&id)
        );
        assert!(!original.claim_for(&id));
        assert_eq!(
            serde_json::to_vec(&session).expect("encode after claim"),
            wire
        );
    }

    #[test]
    fn llm_identity_model_override_switches_to_catalog_provider() {
        let registry = crate::ModelRegistry::from_config(
            &crate::Config::default(),
            *crate::model_profile::test_catalog::TEST_CATALOG,
        )
        .unwrap();
        let current = SessionLlmIdentity {
            model: "test-anthropic-default".to_string(),
            provider: Provider::Anthropic,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: Some(crate::AuthBindingRef {
                realm: crate::RealmId::parse("tenant_a").unwrap(),
                binding: crate::BindingId::parse("anthropic_default").unwrap(),
                profile: None,
                origin: crate::BindingOrigin::Configured,
            }),
        };

        let resolved = resolve_session_llm_identity_override(
            &current,
            &registry,
            SessionLlmIdentityOverride {
                model: Some("test-openai-default"),
                provider: None,
                self_hosted_server_id: None,
                provider_params: None,
                auth_binding: None,
                reasoning_effort: None,
            },
        )
        .unwrap();

        assert_eq!(resolved.model, "test-openai-default");
        assert_eq!(resolved.provider, Provider::OpenAI);
        assert!(
            resolved.auth_binding.is_none(),
            "provider switches must not inherit a binding from the previous provider"
        );
    }

    #[test]
    fn llm_identity_model_override_keeps_uncatalogued_model_on_current_provider() {
        let registry = crate::ModelRegistry::from_config(
            &crate::Config::default(),
            *crate::model_profile::test_catalog::TEST_CATALOG,
        )
        .unwrap();
        let current = SessionLlmIdentity {
            model: "custom-model".to_string(),
            provider: Provider::Anthropic,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        };

        let resolved = resolve_session_llm_identity_override(
            &current,
            &registry,
            SessionLlmIdentityOverride {
                model: Some("uncatalogued-custom-model"),
                provider: None,
                self_hosted_server_id: None,
                provider_params: None,
                auth_binding: None,
                reasoning_effort: None,
            },
        )
        .unwrap();

        assert_eq!(resolved.model, "uncatalogued-custom-model");
        assert_eq!(resolved.provider, Provider::Anthropic);
    }

    fn self_hosted_registry_with_shared_remote_model() -> crate::ModelRegistry {
        use crate::config::{
            SelfHostedApiStyle, SelfHostedModelConfig, SelfHostedServerConfig, SelfHostedTransport,
        };
        use crate::model_profile::catalog::ModelTier;

        let mut config = crate::Config::default();
        for server_id in ["local-a", "local-b"] {
            config.self_hosted.servers.insert(
                server_id.to_string(),
                SelfHostedServerConfig {
                    transport: SelfHostedTransport::OpenAiCompatible,
                    base_url: format!("http://{server_id}.test"),
                    api_style: SelfHostedApiStyle::Responses,
                },
            );
            config.self_hosted.models.insert(
                format!("shared-local-{server_id}"),
                SelfHostedModelConfig {
                    server: server_id.to_string(),
                    remote_model: "shared-local-model".to_string(),
                    display_name: "Shared local model".to_string(),
                    family: "shared-local".to_string(),
                    tier: ModelTier::Supported,
                    ..Default::default()
                },
            );
        }
        config.self_hosted.default_model = Some("shared-local-local-a".to_string());
        crate::ModelRegistry::from_config(
            &config,
            *crate::model_profile::test_catalog::TEST_CATALOG,
        )
        .expect("shared local registry")
    }

    #[test]
    fn llm_identity_override_preserves_exact_self_hosted_server_route() {
        let registry = self_hosted_registry_with_shared_remote_model();
        let current = SessionLlmIdentity {
            model: "shared-local-local-a".to_string(),
            provider: Provider::SelfHosted,
            self_hosted_server_id: Some("local-a".to_string()),
            provider_params: None,
            auth_binding: None,
        };

        let resolved = resolve_session_llm_identity_override(
            &current,
            &registry,
            SessionLlmIdentityOverride {
                model: Some("shared-local-local-b"),
                provider: Some(Provider::SelfHosted),
                self_hosted_server_id: Some("local-b"),
                provider_params: None,
                auth_binding: None,
                reasoning_effort: None,
            },
        )
        .expect("exact configured local route should resolve");

        assert_eq!(resolved.model, "shared-local-local-b");
        assert_eq!(resolved.provider, Provider::SelfHosted);
        assert_eq!(resolved.self_hosted_server_id.as_deref(), Some("local-b"));
    }

    #[test]
    fn llm_identity_override_rejects_self_hosted_server_model_mismatch() {
        let registry = self_hosted_registry_with_shared_remote_model();
        let current = SessionLlmIdentity {
            model: "shared-local-local-a".to_string(),
            provider: Provider::SelfHosted,
            self_hosted_server_id: Some("local-a".to_string()),
            provider_params: None,
            auth_binding: None,
        };

        let error = resolve_session_llm_identity_override(
            &current,
            &registry,
            SessionLlmIdentityOverride {
                model: Some("shared-local-local-b"),
                provider: Some(Provider::SelfHosted),
                self_hosted_server_id: Some("local-a"),
                provider_params: None,
                auth_binding: None,
                reasoning_effort: None,
            },
        )
        .expect_err("server id must match the requested model alias route");

        assert!(matches!(
            error,
            SessionLlmIdentityOverrideError::SelfHostedServerMismatch {
                requested,
                configured,
                ..
            } if requested == "local-a" && configured == "local-b"
        ));
    }

    #[test]
    fn realtime_transcript_append_is_idempotent_by_provider_item_and_delta_id() {
        let mut session = Session::new();

        let user = RealtimeTranscriptEvent::UserTranscriptFinal {
            item_id: "item_user".to_string(),
            previous_item_id: None,
            content_index: 0,
            text: "hello".to_string(),
        };
        assert!(
            !session
                .append_realtime_transcript_event(user.clone())
                .is_inert()
        );
        assert!(session.append_realtime_transcript_event(user).is_inert());

        let delta = RealtimeTranscriptEvent::AssistantTextDelta {
            response_id: "resp_assistant".to_string(),
            delta_id: "evt_delta_1".to_string(),
            item_id: "item_assistant".to_string(),
            previous_item_id: Some("item_user".to_string()),
            content_index: 0,
            delta: "hi".to_string(),
        };
        assert!(
            session
                .append_realtime_transcript_event(delta.clone())
                .is_inert()
        );
        assert!(session.append_realtime_transcript_event(delta).is_inert());

        let terminal = RealtimeTranscriptEvent::AssistantTurnCompleted {
            response_id: "resp_assistant".to_string(),
            stop_reason: StopReason::EndTurn,
            usage: test_turn_usage(Usage::default()),
        };
        assert!(
            !session
                .append_realtime_transcript_event(terminal.clone())
                .is_inert()
        );
        assert!(
            session
                .append_realtime_transcript_event(terminal)
                .is_inert()
        );

        assert_eq!(session.messages().len(), 2);
        assert!(matches!(
            &session.messages()[0],
            Message::User(user) if user.text_content() == "hello"
        ));
        assert!(matches!(
            &session.messages()[1],
            Message::BlockAssistant(assistant) if block_assistant_text(assistant) == "hi"
        ));
    }

    #[test]
    fn realtime_legacy_inline_activation_is_failure_atomic_and_preserves_whole_blob() {
        let mut malformed = Session::new();
        malformed.set_metadata_unchecked_for_test(
            SESSION_REALTIME_TRANSCRIPT_STATE_KEY,
            serde_json::json!("not-a-realtime-state"),
        );
        let pristine_prefix = malformed
            .realtime_component_event_prefix()
            .expect("pristine realtime prefix");
        assert!(matches!(
            malformed.activate_realtime_component_sidecar(),
            Err(RealtimeTranscriptSidecarError::Serialization(_))
        ));
        assert_eq!(
            malformed
                .metadata()
                .get(SESSION_REALTIME_TRANSCRIPT_STATE_KEY),
            Some(&serde_json::json!("not-a-realtime-state")),
            "failed activation must leave the exact legacy value in place"
        );
        assert_eq!(
            malformed
                .realtime_component_event_prefix()
                .expect("unchanged realtime prefix"),
            pristine_prefix,
            "failed activation must not advance component authority"
        );

        let mut session = Session::new();
        let state = SessionRealtimeTranscriptState::default();
        let inline = serde_json::to_value(&state).expect("inline projection");
        session
            .set_metadata_unchecked_for_test(SESSION_REALTIME_TRANSCRIPT_STATE_KEY, inline.clone());
        session
            .activate_realtime_component_sidecar()
            .expect("supported inline activation");
        assert!(
            !session
                .metadata()
                .contains_key(SESSION_REALTIME_TRANSCRIPT_STATE_KEY),
            "successful activation removes raw shadow authority"
        );
        let suffix = session
            .prepare_realtime_component_event_suffix()
            .expect("prepare activation suffix")
            .expect("SnapshotV1 suffix");
        assert_eq!(suffix.events().len(), 1);
        assert!(matches!(
            suffix.events()[0]
                .decode_payload::<crate::RealtimeTranscriptSidecarRecord>(
                    crate::REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V1
                )
                .expect("decode activation record"),
            crate::RealtimeTranscriptSidecarRecord::SnapshotV1 { .. }
        ));

        let whole_blob =
            serde_json::to_value(&session).expect("WholeBlob projection after activation");
        assert_eq!(
            whole_blob
                .get("metadata")
                .and_then(serde_json::Value::as_object)
                .and_then(|metadata| metadata.get(SESSION_REALTIME_TRANSCRIPT_STATE_KEY)),
            Some(&inline),
            "activation changes storage authority, not the WholeBlob projection"
        );
    }

    /// A native session that took a live image and then compacted writes a
    /// rewrite snapshot whose rebuilt image item keys its fingerprint by
    /// content index. Its whole realtime component sequence, replayed from
    /// the start as a cold load replays it, installs, and the live image's
    /// identity survives.
    #[test]
    fn a_compacted_session_with_a_live_image_replays_its_realtime_component() {
        let mut session = Session::new();
        session.append_system_message("system prompt");
        session.push(Message::User(UserMessage::text("question 0")));
        session.push(Message::User(UserMessage::text("question 1")));
        let image = RealtimeTranscriptEvent::UserContentFinal {
            idempotency_key: "image-request-1".to_string(),
            item_id: "item_image".to_string(),
            previous_item_id: None,
            content_index: 0,
            content: vec![ContentBlock::Image {
                media_type: "image/png".to_string(),
                data: crate::types::ImageData::Inline {
                    data: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB".to_string(),
                },
            }],
        };
        assert!(!append_staged_user_image(&mut session, &image).is_inert());
        session.push(Message::User(UserMessage::text("and then")));
        let live = session.messages().to_vec();
        assert_eq!(live.len(), 5);
        let identities = session.realtime_user_content_identities();
        assert_eq!(identities.len(), 1);

        // The compaction keeps the image row, so the rebuilt projection keeps
        // the image's identity.
        session
            .stage_validated_compaction_for_test(
                vec![
                    live[0].clone(),
                    Message::User(UserMessage::compaction_summary(
                        "[Compaction summary] two questions",
                    )),
                    live[3].clone(),
                    live[4].clone(),
                ],
                12,
            )
            .expect("the compaction commits");
        assert_eq!(session.realtime_user_content_identities(), identities);

        let suffix = session
            .prepare_realtime_component_event_suffix()
            .expect("prepare the component events")
            .expect("the session has component events");
        let rows = suffix
            .events()
            .iter()
            .enumerate()
            .map(|(offset, event)| {
                crate::StoredComponentEventRow::new(offset as u64, event.bytes().to_vec())
            })
            .collect();
        let verified =
            crate::VerifiedComponentEventSequence::verify_full(suffix.successor().clone(), rows)
                .expect("verify the full sequence");
        let mut cold = session.clone();
        cold.install_verified_realtime_component_sequence(&verified)
            .expect("the component sequence replays");
        assert_eq!(cold.realtime_user_content_identities(), identities);
    }

    #[test]
    fn realtime_user_image_materializes_once_and_unblocks_causal_assistant() {
        let mut session = Session::new();
        let image_data = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB".to_string();
        let image = RealtimeTranscriptEvent::UserContentFinal {
            idempotency_key: "image-request-1".to_string(),
            item_id: "item_image".to_string(),
            previous_item_id: None,
            content_index: 0,
            content: vec![ContentBlock::Image {
                media_type: "image/png".to_string(),
                data: crate::types::ImageData::Inline {
                    data: image_data.clone(),
                },
            }],
        };

        assert!(
            !append_staged_user_image(&mut session, &image).is_inert(),
            "first image final must materialize canonical user content"
        );
        let replay = session
            .preflight_realtime_user_content_event(&image)
            .expect("exact retry should preflight as committed");
        assert!(matches!(
            replay,
            crate::RealtimeUserContentApplyOutcome::AlreadyCommitted(_)
        ));

        assert!(
            !session
                .metadata()
                .contains_key(SESSION_REALTIME_TRANSCRIPT_STATE_KEY),
            "ordinary operation must keep the full realtime projection out of raw metadata"
        );
        let whole_blob =
            serde_json::to_value(&session).expect("WholeBlob projection should serialize");
        let staged_state = whole_blob
            .get("metadata")
            .and_then(serde_json::Value::as_object)
            .and_then(|metadata| metadata.get(SESSION_REALTIME_TRANSCRIPT_STATE_KEY))
            .expect("WholeBlob compatibility projection must include realtime state");
        assert!(
            !staged_state.to_string().contains(&image_data),
            "materialized image bytes must not remain duplicated in transcript metadata"
        );

        assert!(
            session
                .append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTextDelta {
                    response_id: "resp_image".to_string(),
                    delta_id: "delta_image".to_string(),
                    item_id: "item_assistant".to_string(),
                    previous_item_id: Some("item_image".to_string()),
                    content_index: 0,
                    delta: "I see red.".to_string(),
                })
                .is_inert()
        );
        assert!(
            !session
                .append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTurnCompleted {
                    response_id: "resp_image".to_string(),
                    stop_reason: StopReason::EndTurn,
                    usage: test_turn_usage(Usage::default()),
                },)
                .is_inert(),
            "materialized image predecessor must unblock the assistant response"
        );

        assert_eq!(session.messages().len(), 2);
        assert!(matches!(
            &session.messages()[0],
            Message::User(user)
                if matches!(
                    user.content.as_slice(),
                    [ContentBlock::Image {
                        media_type,
                        data: crate::types::ImageData::Blob { blob_id },
                    }] if media_type == "image/png"
                        && blob_id == &crate::blob::content_blob_id("image/png", &image_data)
                )
        ));
        assert!(matches!(
            &session.messages()[1],
            Message::BlockAssistant(assistant) if block_assistant_text(assistant) == "I see red."
        ));
    }

    #[test]
    fn realtime_user_image_identity_is_durable_canonical_and_conflict_safe() {
        let mut session = Session::new();
        let data = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB".to_string();
        let initial = RealtimeTranscriptEvent::UserContentFinal {
            idempotency_key: "stable-image-key".to_string(),
            item_id: "canonical-image-item".to_string(),
            previous_item_id: None,
            content_index: 0,
            content: vec![ContentBlock::Image {
                media_type: " image/PNG; charset=binary ".to_string(),
                data: crate::types::ImageData::Inline { data: data.clone() },
            }],
        };
        let committed = append_staged_user_image(&mut session, &initial);
        let Some(crate::RealtimeUserContentApplyOutcome::Committed(identity)) =
            committed.user_content
        else {
            panic!("first image must commit its durable identity");
        };
        assert_eq!(identity.item_id, "canonical-image-item");
        assert_eq!(identity.media_type, "image/png");

        let encoded = serde_json::to_string(&session).expect("session should serialize");
        let restored: Session =
            serde_json::from_str(&encoded).expect("committed identity should restore");

        let replay_event = RealtimeTranscriptEvent::UserContentFinal {
            idempotency_key: "stable-image-key".to_string(),
            item_id: "ignored-retry-item".to_string(),
            previous_item_id: None,
            content_index: 0,
            content: vec![ContentBlock::Image {
                media_type: "image/png".to_string(),
                data: crate::types::ImageData::Inline { data: data.clone() },
            }],
        };
        let replay = restored
            .preflight_realtime_user_content_event(&replay_event)
            .expect("exact retry should preflight");
        assert!(matches!(
            replay,
            crate::RealtimeUserContentApplyOutcome::AlreadyCommitted(
                crate::RealtimeUserContentIdentity { ref item_id, .. }
            ) if item_id == "canonical-image-item"
        ));

        let conflict = restored
            .preflight_realtime_user_content_event(&RealtimeTranscriptEvent::UserContentFinal {
                idempotency_key: "stable-image-key".to_string(),
                item_id: "conflicting-item".to_string(),
                previous_item_id: None,
                content_index: 0,
                content: vec![ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: crate::types::ImageData::Inline {
                        data: "different-payload".to_string(),
                    },
                }],
            })
            .expect("conflicting retry should preflight");
        assert!(matches!(
            conflict,
            crate::RealtimeUserContentApplyOutcome::RejectedConflict { .. }
        ));

        let item_collision = restored
            .preflight_realtime_user_content_event(&RealtimeTranscriptEvent::UserContentFinal {
                idempotency_key: "another-key".to_string(),
                item_id: "canonical-image-item".to_string(),
                previous_item_id: None,
                content_index: 0,
                content: vec![ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: crate::types::ImageData::Inline { data },
                }],
            })
            .expect("item collision should preflight");
        assert!(matches!(
            item_collision,
            crate::RealtimeUserContentApplyOutcome::RejectedConflict { .. }
        ));
        assert_eq!(restored.messages().len(), 1);
        serde_json::to_string(&restored).expect("rejections must not corrupt durable state");
    }

    #[test]
    fn realtime_user_image_reducer_never_receipts_without_pending_blob_proof() {
        for data in [
            crate::types::ImageData::Inline {
                data: "iVBORw0KGgo=".to_string(),
            },
            crate::types::ImageData::Blob {
                blob_id: crate::blob::content_blob_id("image/png", "iVBORw0KGgo="),
            },
        ] {
            let mut session = Session::new();
            let outcome = session.append_realtime_transcript_event(
                RealtimeTranscriptEvent::UserContentFinal {
                    idempotency_key: "unstaged-image-key".to_string(),
                    item_id: "unstaged-image-item".to_string(),
                    previous_item_id: None,
                    content_index: 0,
                    content: vec![ContentBlock::Image {
                        media_type: "image/png".to_string(),
                        data,
                    }],
                },
            );
            assert!(matches!(
                outcome.user_content,
                Some(crate::RealtimeUserContentApplyOutcome::RejectedInvalidIdentity { .. })
            ));
            assert!(session.messages().is_empty());
            assert!(session.realtime_user_content_identities().is_empty());
        }
    }

    #[test]
    fn realtime_user_image_pending_slot_is_generated_bounded_and_recovery_typed() {
        use crate::generated::session_document::{
            RealtimeUserContentBlobRecoveryDisposition, RealtimeUserContentBlobStageDisposition,
        };
        let mut session = Session::new();
        let pending = crate::PendingRealtimeUserContentBlob {
            idempotency_key: "pending-key-a".to_string(),
            item_id: "pending-item-a".to_string(),
            previous_item_id: None,
            content_index: 0,
            blob_id: crate::blob::content_blob_id("image/png", "iVBORw0KGgo="),
            media_type: "image/png".to_string(),
        };
        let different = crate::PendingRealtimeUserContentBlob {
            idempotency_key: "pending-key-b".to_string(),
            item_id: "pending-item-b".to_string(),
            previous_item_id: None,
            content_index: 0,
            blob_id: crate::blob::content_blob_id("image/png", "iVBORw0KGgoB"),
            media_type: "image/png".to_string(),
        };
        assert_eq!(
            session
                .stage_pending_realtime_user_content_blob(pending.clone())
                .expect("empty slot stages"),
            RealtimeUserContentBlobStageDisposition::StageNew
        );
        assert_eq!(
            session
                .stage_pending_realtime_user_content_blob(pending.clone())
                .expect("exact stage retry is idempotent"),
            RealtimeUserContentBlobStageDisposition::ReuseExact
        );
        assert_eq!(
            session
                .stage_pending_realtime_user_content_blob(different.clone())
                .expect("occupied decision is typed"),
            RealtimeUserContentBlobStageDisposition::RejectOccupied
        );
        assert_eq!(
            session.pending_realtime_user_content_blob(),
            Some(pending.clone())
        );
        assert_eq!(
            session
                .resolve_pending_realtime_user_content_blob_recovery(Some(&pending), false)
                .expect("exact recovery decision"),
            RealtimeUserContentBlobRecoveryDisposition::RetryExact
        );
        assert_eq!(
            session
                .resolve_pending_realtime_user_content_blob_recovery(Some(&different), true)
                .expect("verified older recovery decision"),
            RealtimeUserContentBlobRecoveryDisposition::CommitVerifiedBeforeCurrent
        );
        assert_eq!(
            session
                .resolve_pending_realtime_user_content_blob_recovery(Some(&different), false)
                .expect("invalid older recovery decision"),
            RealtimeUserContentBlobRecoveryDisposition::ClearInvalidBeforeCurrent
        );
        session
            .clear_invalid_pending_realtime_user_content_blob(Some(&different))
            .expect("generated clear-invalid disposition authorizes clear");
        assert!(session.pending_realtime_user_content_blob().is_none());
    }

    #[test]
    fn transcript_rewrite_tombstones_removed_image_key_and_accepts_new_key() {
        let mut session = Session::new();
        let data = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB".to_string();
        let original = RealtimeTranscriptEvent::UserContentFinal {
            idempotency_key: "removed-image-key".to_string(),
            item_id: "removed-image-item".to_string(),
            previous_item_id: None,
            content_index: 0,
            content: vec![ContentBlock::Image {
                media_type: "image/png".to_string(),
                data: crate::types::ImageData::Inline { data: data.clone() },
            }],
        };
        assert!(matches!(
            append_staged_user_image(&mut session, &original).user_content,
            Some(crate::RealtimeUserContentApplyOutcome::Committed(_))
        ));

        let parent = session.transcript_revision().expect("parent revision");
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("image removed"))],
                TranscriptRewriteReason::new("remove-image"),
                None,
                Some(parent),
            )
            .expect("rewrite should tombstone removed image identity");

        assert!(session.realtime_user_content_identities().is_empty());
        assert_eq!(
            session.realtime_user_content_tombstones(),
            vec![crate::RealtimeUserContentTombstone {
                idempotency_key: "removed-image-key".to_string(),
            }]
        );
        assert!(matches!(
            session.preflight_realtime_user_content_event(&original),
            Some(crate::RealtimeUserContentApplyOutcome::RejectedConflict { .. })
        ));
        assert!(matches!(
            session
                .append_realtime_transcript_event(original)
                .user_content,
            Some(crate::RealtimeUserContentApplyOutcome::RejectedConflict { .. })
        ));
        assert_eq!(
            session.messages().len(),
            1,
            "stale retry emits no receipt content"
        );

        let new_image = RealtimeTranscriptEvent::UserContentFinal {
            idempotency_key: "new-image-key".to_string(),
            item_id: "new-image-item".to_string(),
            previous_item_id: None,
            content_index: 0,
            content: vec![ContentBlock::Image {
                media_type: "image/png".to_string(),
                data: crate::types::ImageData::Inline { data },
            }],
        };
        assert!(matches!(
            append_staged_user_image(&mut session, &new_image).user_content,
            Some(crate::RealtimeUserContentApplyOutcome::Committed(_))
        ));
        assert_eq!(session.messages().len(), 2);

        let restored: Session = serde_json::from_str(
            &serde_json::to_string(&session).expect("serialize rewritten session"),
        )
        .expect("cold restore rewritten session");
        assert_eq!(restored.realtime_user_content_identities().len(), 1);
        assert_eq!(restored.realtime_user_content_tombstones().len(), 1);
    }

    #[test]
    fn transcript_rewrite_retains_only_canonical_image_occurrence_for_exact_replay() {
        let mut session = Session::new();
        let data = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB".to_string();
        let original = RealtimeTranscriptEvent::UserContentFinal {
            idempotency_key: "retained-image-key".to_string(),
            item_id: "retained-image-item".to_string(),
            previous_item_id: None,
            content_index: 0,
            content: vec![ContentBlock::Image {
                media_type: "image/png".to_string(),
                data: crate::types::ImageData::Inline { data },
            }],
        };
        assert!(matches!(
            append_staged_user_image(&mut session, &original).user_content,
            Some(crate::RealtimeUserContentApplyOutcome::Committed(_))
        ));
        let retained_message = session.messages()[0].clone();
        let parent = session.transcript_revision().expect("parent revision");
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![
                    retained_message,
                    Message::User(UserMessage::text("new canonical neighbor")),
                ],
                TranscriptRewriteReason::new("retain-image"),
                None,
                Some(parent),
            )
            .expect("rewrite retaining exact inline image should reconcile");

        assert!(session.realtime_user_content_tombstones().is_empty());
        let replay = session
            .preflight_realtime_user_content_event(&original)
            .expect("retained image should preflight as exact replay");
        assert!(matches!(
            replay,
            crate::RealtimeUserContentApplyOutcome::AlreadyCommitted(_)
        ));
        assert_eq!(session.messages().len(), 2);
    }

    #[test]
    fn transcript_rewrite_rejects_atomically_while_image_blob_anchor_is_pending() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("before rewrite")));
        let pending = crate::PendingRealtimeUserContentBlob {
            idempotency_key: "pending-rewrite-key".to_string(),
            item_id: "pending-rewrite-item".to_string(),
            previous_item_id: None,
            content_index: 0,
            blob_id: crate::blob::content_blob_id("image/png", "pending-bytes"),
            media_type: "image/png".to_string(),
        };
        session
            .stage_pending_realtime_user_content_blob(pending.clone())
            .expect("stage durable pending anchor");
        let parent = session.transcript_revision().expect("parent revision");
        let error = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("after rewrite"))],
                TranscriptRewriteReason::new("blocked-pending-image"),
                None,
                Some(parent),
            )
            .expect_err("rewrite must not cross an unresolved image anchor");
        assert!(
            error
                .to_string()
                .contains("history_rewrite_pending_user_content_blob")
        );
        assert!(matches!(
            &session.messages()[0],
            Message::User(user) if user.text_content() == "before rewrite"
        ));
        assert_eq!(session.pending_realtime_user_content_blob(), Some(pending));
    }

    #[test]
    fn realtime_user_image_rejects_noncanonical_blob_and_multiblock_shape() {
        let mut session = Session::new();
        for (key, content) in [
            (
                "invalid-blob",
                vec![ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: crate::types::ImageData::Blob {
                        blob_id: crate::BlobId::new("sha256:not-a-digest"),
                    },
                }],
            ),
            (
                "multi-block",
                vec![
                    ContentBlock::Image {
                        media_type: "image/png".to_string(),
                        data: crate::types::ImageData::Inline {
                            data: "payload".to_string(),
                        },
                    },
                    ContentBlock::Text {
                        text: "smuggled".to_string(),
                    },
                ],
            ),
        ] {
            let outcome = session.append_realtime_transcript_event(
                RealtimeTranscriptEvent::UserContentFinal {
                    idempotency_key: key.to_string(),
                    item_id: format!("item-{key}"),
                    previous_item_id: None,
                    content_index: 0,
                    content,
                },
            );
            assert!(matches!(
                outcome.user_content,
                Some(crate::RealtimeUserContentApplyOutcome::RejectedInvalidIdentity { .. })
            ));
        }
        assert!(session.messages().is_empty());
        let encoded = serde_json::to_string(&session).expect("session should serialize");
        serde_json::from_str::<Session>(&encoded).expect("rejections must leave restorable state");
    }

    #[test]
    fn realtime_restore_rejects_malformed_causal_graphs_and_accepts_waiting_dag() {
        fn restore(
            items: serde_json::Value,
            first_seen_order: Vec<&str>,
        ) -> Result<
            crate::realtime_transcript_revision::SessionRealtimeTranscriptState,
            crate::realtime_transcript_revision::RealtimeTranscriptShellError,
        > {
            let state = serde_json::from_value(serde_json::json!({
                "items": items,
                "first_seen_order": first_seen_order,
            }))
            .expect("test state shape should deserialize");
            crate::realtime_transcript_revision::restore_realtime_transcript_state(state)
        }

        assert!(
            restore(
                serde_json::json!({
                    "child": { "role": "user", "previous_item_id": "missing" }
                }),
                vec!["child"],
            )
            .is_ok(),
            "an unmaterialized out-of-order item must survive cold restore until its predecessor arrives"
        );
        assert!(
            restore(
                serde_json::json!({
                    "child": {
                        "role": "user",
                        "previous_item_id": "missing",
                        "ready": true,
                        "materialized": true
                    }
                }),
                vec!["child"],
            )
            .is_err(),
            "a materialized item cannot reference a missing predecessor"
        );
        assert!(
            restore(
                serde_json::json!({
                    "self": { "role": "user", "previous_item_id": "self" }
                }),
                vec!["self"],
            )
            .is_err(),
            "self edge must fail cold restore"
        );
        assert!(
            restore(
                serde_json::json!({
                    "a": { "role": "user", "previous_item_id": "b" },
                    "b": { "role": "user", "previous_item_id": "a" }
                }),
                vec!["a", "b"],
            )
            .is_err(),
            "cycle must fail cold restore"
        );
        assert!(
            restore(
                serde_json::json!({
                    "root": { "role": "user" },
                    "materialized_child": {
                        "role": "user",
                        "previous_item_id": "root",
                        "ready": true,
                        "materialized": true
                    }
                }),
                vec!["root", "materialized_child"],
            )
            .is_err(),
            "materialized child cannot have unmaterialized ancestry"
        );
        assert!(
            restore(
                serde_json::json!({
                    "root": { "role": "user" },
                    "waiting_child": { "role": "user", "previous_item_id": "root" }
                }),
                vec!["waiting_child", "root"],
            )
            .is_ok(),
            "valid acyclic waiting graph should restore even when first-seen order is child-first"
        );
    }

    #[test]
    fn realtime_restore_handles_long_waiting_chain_with_bounded_graph_walk() {
        const ITEM_COUNT: usize = 4_096;
        let mut items = serde_json::Map::new();
        let mut order = Vec::with_capacity(ITEM_COUNT);
        for index in 0..ITEM_COUNT {
            let item_id = format!("item-{index:04}");
            let value = if index == 0 {
                serde_json::json!({ "role": "user" })
            } else {
                serde_json::json!({
                    "role": "user",
                    "previous_item_id": format!("item-{:04}", index - 1),
                })
            };
            order.push(item_id.clone());
            items.insert(item_id, value);
        }
        let state = serde_json::from_value(serde_json::json!({
            "items": items,
            "first_seen_order": order,
        }))
        .expect("long-chain fixture should deserialize");
        crate::realtime_transcript_revision::restore_realtime_transcript_state(state)
            .expect("long valid waiting DAG should restore in one bounded graph walk");
    }

    /// R5-7: `AssistantTranscriptFinalText` injects authoritative final text
    /// into the staged item. Verifies the override semantics: a partial
    /// delta is replaced, not concatenated, and the item promotes to the
    /// Spoken lane so flush emits `AssistantBlock::Transcript`.
    #[test]
    fn realtime_transcript_final_text_overrides_partial_delta_and_promotes_to_spoken_lane() {
        let mut session = Session::new();

        // Partial delta accumulates "incom" — simulating delta loss before
        // the final arrives.
        assert!(
            session
                .append_realtime_transcript_event(
                    RealtimeTranscriptEvent::AssistantTranscriptDelta {
                        response_id: "resp_a".to_string(),
                        delta_id: "evt_1".to_string(),
                        item_id: "item_a".to_string(),
                        previous_item_id: None,
                        content_index: 0,
                        delta: "incom".to_string(),
                    }
                )
                .is_inert()
        );

        // Authoritative final text overrides the staged content.
        assert!(
            session
                .append_realtime_transcript_event(
                    RealtimeTranscriptEvent::AssistantTranscriptFinalText {
                        response_id: "resp_a".to_string(),
                        item_id: "item_a".to_string(),
                        content_index: 0,
                        text: "complete answer".to_string(),
                    }
                )
                .is_inert()
        );

        // Turn completion drives the flush.
        let outcome = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "resp_a".to_string(),
                stop_reason: StopReason::EndTurn,
                usage: test_turn_usage(Usage::default()),
            },
        );
        assert!(!outcome.is_inert());

        // Verify the materialized block has the final's authoritative text
        // (not the partial "incom") and the Spoken lane.
        assert_eq!(session.messages().len(), 1);
        match &session.messages()[0] {
            Message::BlockAssistant(assistant) => {
                let mut found_transcript = false;
                for block in &assistant.blocks {
                    if let AssistantBlock::Transcript { text, .. } = block {
                        assert_eq!(text, "complete answer");
                        found_transcript = true;
                    }
                }
                assert!(
                    found_transcript,
                    "AssistantTranscriptFinalText must promote to the Spoken lane and \
                     materialize as AssistantBlock::Transcript"
                );
            }
            other => unreachable!("expected BlockAssistant, got {other:?}"),
        }
    }

    /// R5-7: `AssistantTranscriptFinalText` works for final-only providers
    /// where no prior delta has staged an item.
    #[test]
    fn realtime_transcript_final_text_creates_item_when_no_delta_staged() {
        let mut session = Session::new();

        assert!(
            session
                .append_realtime_transcript_event(
                    RealtimeTranscriptEvent::AssistantTranscriptFinalText {
                        response_id: "resp_a".to_string(),
                        item_id: "item_a".to_string(),
                        content_index: 0,
                        text: "spoken-final-only".to_string(),
                    }
                )
                .is_inert()
        );

        let outcome = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "resp_a".to_string(),
                stop_reason: StopReason::EndTurn,
                usage: test_turn_usage(Usage::default()),
            },
        );
        assert!(!outcome.is_inert());

        assert_eq!(session.messages().len(), 1);
        match &session.messages()[0] {
            Message::BlockAssistant(assistant) => {
                let has_transcript = assistant.blocks.iter().any(|b| {
                    matches!(b, AssistantBlock::Transcript { text, .. } if text == "spoken-final-only")
                });
                assert!(
                    has_transcript,
                    "final-only provider path must materialize as Transcript on the Spoken lane"
                );
            }
            other => unreachable!("expected BlockAssistant, got {other:?}"),
        }
    }

    #[test]
    fn realtime_transcript_append_orders_causally_equivalent_out_of_order_items() {
        let mut session = Session::new();

        assert!(
            session
                .append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTextDelta {
                    response_id: "resp_assistant".to_string(),
                    delta_id: "evt_delta_1".to_string(),
                    item_id: "item_assistant".to_string(),
                    previous_item_id: Some("item_user".to_string()),
                    content_index: 0,
                    delta: "answer".to_string(),
                })
                .is_inert()
        );
        assert!(
            session
                .append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTurnCompleted {
                    response_id: "resp_assistant".to_string(),
                    stop_reason: StopReason::EndTurn,
                    usage: test_turn_usage(Usage::default()),
                })
                .is_inert()
        );

        let outcome = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "item_user".to_string(),
                previous_item_id: None,
                content_index: 0,
                text: "question".to_string(),
            },
        );

        assert_eq!(outcome.materialized_messages.len(), 2);
        assert_eq!(session.messages().len(), 2);
        assert!(matches!(
            &session.messages()[0],
            Message::User(user) if user.text_content() == "question"
        ));
        assert!(matches!(
            &session.messages()[1],
            Message::BlockAssistant(assistant) if block_assistant_text(assistant) == "answer"
        ));
    }

    #[test]
    fn realtime_transcript_replay_of_seen_provider_items_is_inert() {
        let mut session = Session::new();
        let events = vec![
            RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "item_user".to_string(),
                previous_item_id: None,
                content_index: 0,
                text: "hello".to_string(),
            },
            RealtimeTranscriptEvent::AssistantTextDelta {
                response_id: "resp_assistant".to_string(),
                delta_id: "evt_delta_1".to_string(),
                item_id: "item_assistant".to_string(),
                previous_item_id: Some("item_user".to_string()),
                content_index: 0,
                delta: "world".to_string(),
            },
            RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "resp_assistant".to_string(),
                stop_reason: StopReason::EndTurn,
                usage: test_turn_usage(Usage::default()),
            },
        ];

        for event in events.iter().cloned() {
            let _ = session.append_realtime_transcript_event(event);
        }
        let first_messages = serde_json::to_value(session.messages()).unwrap();

        for event in events {
            assert!(session.append_realtime_transcript_event(event).is_inert());
        }

        assert_eq!(
            serde_json::to_value(session.messages()).unwrap(),
            first_messages
        );
    }

    #[test]
    fn realtime_transcript_user_final_replay_cannot_erase_existing_segment() {
        let mut session = Session::new();

        let user = RealtimeTranscriptEvent::UserTranscriptFinal {
            item_id: "item_user".to_string(),
            previous_item_id: None,
            content_index: 0,
            text: "remember amber lantern".to_string(),
        };
        assert!(
            !session
                .append_realtime_transcript_event(user.clone())
                .is_inert()
        );
        let first_messages = serde_json::to_value(session.messages()).unwrap();

        assert!(
            session
                .append_realtime_transcript_event(RealtimeTranscriptEvent::UserTranscriptFinal {
                    item_id: "item_user".to_string(),
                    previous_item_id: None,
                    content_index: 0,
                    text: String::new(),
                })
                .is_inert()
        );
        assert!(session.append_realtime_transcript_event(user).is_inert());
        assert_eq!(
            serde_json::to_value(session.messages()).unwrap(),
            first_messages
        );
    }

    #[test]
    fn realtime_transcript_empty_user_final_can_be_filled_by_later_nonempty_replay() {
        let mut session = Session::new();

        assert!(
            session
                .append_realtime_transcript_event(RealtimeTranscriptEvent::UserTranscriptFinal {
                    item_id: "item_user".to_string(),
                    previous_item_id: None,
                    content_index: 0,
                    text: String::new(),
                })
                .is_inert()
        );
        assert!(session.messages().is_empty());

        let outcome = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "item_user".to_string(),
                previous_item_id: None,
                content_index: 0,
                text: "remember amber lantern".to_string(),
            },
        );
        assert_eq!(outcome.materialized_messages.len(), 1);
        assert_eq!(session.messages().len(), 1);
        assert!(matches!(
            &session.messages()[0],
            Message::User(user) if user.text_content() == "remember amber lantern"
        ));
    }

    #[test]
    fn realtime_transcript_skipped_provider_items_preserve_causal_order_without_content() {
        let mut session = Session::new();

        let assistant_delta = RealtimeTranscriptEvent::AssistantTextDelta {
            response_id: "resp_assistant".to_string(),
            delta_id: "evt_delta_1".to_string(),
            item_id: "item_assistant".to_string(),
            previous_item_id: Some("item_tool".to_string()),
            content_index: 0,
            delta: "done".to_string(),
        };
        assert!(
            session
                .append_realtime_transcript_event(assistant_delta.clone())
                .is_inert()
        );
        let assistant_complete = RealtimeTranscriptEvent::AssistantTurnCompleted {
            response_id: "resp_assistant".to_string(),
            stop_reason: StopReason::EndTurn,
            usage: test_turn_usage(Usage::default()),
        };
        assert!(
            session
                .append_realtime_transcript_event(assistant_complete.clone())
                .is_inert()
        );

        let skipped = RealtimeTranscriptEvent::ItemSkipped {
            item_id: "item_tool".to_string(),
            previous_item_id: Some("item_user".to_string()),
        };
        assert!(
            session
                .append_realtime_transcript_event(skipped.clone())
                .is_inert(),
            "a skipped provider item must not append transcript content"
        );
        assert!(session.messages().is_empty());

        let outcome = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "item_user".to_string(),
                previous_item_id: None,
                content_index: 0,
                text: "please use the tool".to_string(),
            },
        );
        assert_eq!(outcome.materialized_messages.len(), 2);
        assert_eq!(session.messages().len(), 2);
        assert!(matches!(
            &session.messages()[0],
            Message::User(user) if user.text_content() == "please use the tool"
        ));
        assert!(matches!(
            &session.messages()[1],
            Message::BlockAssistant(assistant) if block_assistant_text(assistant) == "done"
        ));

        let first_messages = serde_json::to_value(session.messages()).unwrap();
        assert!(session.append_realtime_transcript_event(skipped).is_inert());
        assert!(
            session
                .append_realtime_transcript_event(assistant_delta)
                .is_inert()
        );
        assert!(
            session
                .append_realtime_transcript_event(assistant_complete)
                .is_inert()
        );
        assert_eq!(
            serde_json::to_value(session.messages()).unwrap(),
            first_messages
        );
    }

    #[test]
    fn realtime_transcript_interrupted_assistant_item_unblocks_later_provider_items() {
        // R5-5 (Round-5): the staged assistant content is a Display-lane item
        // (`AssistantTextDelta`). Under the new lane-aware barge-in contract,
        // the Display lane survives interruption and materializes. The User
        // "Stop." item, gated on the chained Display item being materialized,
        // also unblocks. Round-4's "must stay non-canonical" assertion was
        // wrong — that contract was lane-blind.
        let mut session = Session::new();

        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "item_repeat".to_string(),
                previous_item_id: None,
                content_index: 0,
                text: "repeat until stop".to_string(),
            },
        );
        assert!(
            session
                .append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTextDelta {
                    response_id: "resp_loop".to_string(),
                    delta_id: "evt_loop_1".to_string(),
                    item_id: "item_loop".to_string(),
                    previous_item_id: Some("item_repeat".to_string()),
                    content_index: 0,
                    delta: "Looping now".to_string(),
                })
                .is_inert()
        );
        assert!(
            session
                .append_realtime_transcript_event(RealtimeTranscriptEvent::UserTranscriptFinal {
                    item_id: "item_stop".to_string(),
                    previous_item_id: Some("item_loop".to_string()),
                    content_index: 0,
                    text: "Stop.".to_string(),
                })
                .is_inert(),
            "the stop turn waits until the interrupted assistant provider item is resolved"
        );

        let outcome = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnInterrupted {
                response_id: "resp_loop".to_string(),
            },
        );

        // R5-5: materializer commits 2 messages (the retained Display item +
        // the unblocked "Stop." User message).
        assert_eq!(outcome.materialized_messages.len(), 2);
        // Canonical history: User-repeat, BlockAssistant(Display "Looping now"), User-Stop.
        assert_eq!(session.messages().len(), 3);
        assert!(matches!(
            &session.messages()[0],
            Message::User(user) if user.text_content() == "repeat until stop"
        ));
        match &session.messages()[1] {
            Message::BlockAssistant(assistant) => {
                let text = block_assistant_text(assistant);
                assert_eq!(text, "Looping now");
            }
            other => unreachable!(
                "Display lane assistant item must be retained on Interrupted, got {other:?}"
            ),
        }
        assert!(matches!(
            &session.messages()[2],
            Message::User(user) if user.text_content() == "Stop."
        ));
    }

    #[test]
    fn realtime_transcript_late_interrupted_assistant_delta_stays_noncanonical() {
        let mut session = Session::new();

        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "item_repeat".to_string(),
                previous_item_id: None,
                content_index: 0,
                text: "repeat until stop".to_string(),
            },
        );
        assert!(
            session
                .append_realtime_transcript_event(RealtimeTranscriptEvent::ItemObserved {
                    item_id: "item_loop".to_string(),
                    previous_item_id: Some("item_repeat".to_string()),
                    role: RealtimeTranscriptRole::Assistant,
                    response_id: None,
                })
                .is_inert(),
            "provider can observe an assistant item before the adapter learns its response id"
        );
        assert!(
            session
                .append_realtime_transcript_event(
                    RealtimeTranscriptEvent::AssistantTurnInterrupted {
                        response_id: "resp_loop".to_string(),
                    }
                )
                .is_inert(),
            "an interruption can arrive before delayed transcript deltas for the response"
        );
        assert!(
            session
                .append_realtime_transcript_event(RealtimeTranscriptEvent::UserTranscriptFinal {
                    item_id: "item_stop".to_string(),
                    previous_item_id: Some("item_loop".to_string()),
                    content_index: 0,
                    text: "Stop.".to_string(),
                })
                .is_inert(),
            "the stop turn waits for the provider's interrupted assistant item anchor"
        );

        let late_delta_outcome =
            session.append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTextDelta {
                response_id: "resp_loop".to_string(),
                delta_id: "evt_loop_late".to_string(),
                item_id: "item_loop".to_string(),
                previous_item_id: Some("item_repeat".to_string()),
                content_index: 0,
                delta: "Looping now".to_string(),
            });
        assert_eq!(late_delta_outcome.materialized_messages.len(), 1);
        assert!(matches!(
            &session.messages()[1],
            Message::User(user) if user.text_content() == "Stop."
        ));
        assert!(
            session
                .append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTurnCompleted {
                    response_id: "resp_loop".to_string(),
                    stop_reason: StopReason::EndTurn,
                    usage: test_turn_usage(Usage::default()),
                })
                .is_inert(),
            "late completion for an interrupted response must not resurrect its deltas"
        );
        assert!(
            session
                .messages()
                .iter()
                .filter_map(|message| match message {
                    Message::BlockAssistant(assistant) => Some(block_assistant_text(assistant)),
                    _ => None,
                })
                .all(|text| !text.contains("Looping now")),
            "late interrupted assistant text must remain non-canonical"
        );
    }

    #[test]
    fn realtime_transcript_completion_only_finalizes_matching_response() {
        let mut session = Session::new();

        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "item_user".to_string(),
                previous_item_id: None,
                content_index: 0,
                text: "question".to_string(),
            },
        );
        assert!(
            session
                .append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTextDelta {
                    response_id: "resp_a".to_string(),
                    delta_id: "evt_a".to_string(),
                    item_id: "item_a".to_string(),
                    previous_item_id: Some("item_user".to_string()),
                    content_index: 0,
                    delta: "answer a".to_string(),
                })
                .is_inert()
        );

        assert!(
            session
                .append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTurnCompleted {
                    response_id: "resp_b".to_string(),
                    stop_reason: StopReason::EndTurn,
                    usage: test_turn_usage(Usage::default()),
                })
                .is_inert(),
            "a completion for another response must not finalize buffered assistant text"
        );
        assert_eq!(session.messages().len(), 1);

        let outcome = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "resp_a".to_string(),
                stop_reason: StopReason::EndTurn,
                usage: test_turn_usage(Usage::default()),
            },
        );
        assert_eq!(outcome.materialized_messages.len(), 1);
        assert_eq!(session.messages().len(), 2);
        assert!(matches!(
            &session.messages()[1],
            Message::BlockAssistant(assistant) if block_assistant_text(assistant) == "answer a"
        ));
    }

    #[test]
    fn realtime_transcript_completion_before_later_delta_is_response_scoped() {
        let mut session = Session::new();

        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "item_user".to_string(),
                previous_item_id: None,
                content_index: 0,
                text: "question".to_string(),
            },
        );
        assert!(
            session
                .append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTurnCompleted {
                    response_id: "resp_a".to_string(),
                    stop_reason: StopReason::EndTurn,
                    usage: test_turn_usage(Usage::default()),
                })
                .is_inert()
        );
        assert!(
            session
                .append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTextDelta {
                    response_id: "resp_b".to_string(),
                    delta_id: "evt_b".to_string(),
                    item_id: "item_b".to_string(),
                    previous_item_id: Some("item_user".to_string()),
                    content_index: 0,
                    delta: "wrong response".to_string(),
                })
                .is_inert(),
            "a later delta for another response must not be finalized by resp_a's pending completion"
        );

        let outcome =
            session.append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTextDelta {
                response_id: "resp_a".to_string(),
                delta_id: "evt_a".to_string(),
                item_id: "item_a".to_string(),
                previous_item_id: Some("item_user".to_string()),
                content_index: 0,
                delta: "right response".to_string(),
            });

        assert_eq!(outcome.materialized_messages.len(), 1);
        assert_eq!(session.messages().len(), 2);
        assert!(matches!(
            &session.messages()[1],
            Message::BlockAssistant(assistant) if block_assistant_text(assistant) == "right response"
        ));
    }

    #[test]
    fn realtime_transcript_late_duplicate_completion_cannot_finalize_unrelated_response() {
        let mut session = Session::new();

        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "item_user".to_string(),
                previous_item_id: None,
                content_index: 0,
                text: "question".to_string(),
            },
        );
        let _ =
            session.append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTextDelta {
                response_id: "resp_a".to_string(),
                delta_id: "evt_a".to_string(),
                item_id: "item_a".to_string(),
                previous_item_id: Some("item_user".to_string()),
                content_index: 0,
                delta: "first".to_string(),
            });
        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "resp_a".to_string(),
                stop_reason: StopReason::EndTurn,
                usage: test_turn_usage(Usage::default()),
            },
        );
        assert_eq!(session.messages().len(), 2);

        assert!(
            session
                .append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTextDelta {
                    response_id: "resp_b".to_string(),
                    delta_id: "evt_b".to_string(),
                    item_id: "item_b".to_string(),
                    previous_item_id: Some("item_a".to_string()),
                    content_index: 0,
                    delta: "second".to_string(),
                })
                .is_inert()
        );
        assert!(
            session
                .append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTurnCompleted {
                    response_id: "resp_a".to_string(),
                    stop_reason: StopReason::EndTurn,
                    usage: test_turn_usage(Usage::default()),
                })
                .is_inert(),
            "a duplicate late terminal for resp_a must not finalize resp_b"
        );
        assert_eq!(session.messages().len(), 2);

        let outcome = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "resp_b".to_string(),
                stop_reason: StopReason::EndTurn,
                usage: test_turn_usage(Usage::default()),
            },
        );
        assert_eq!(outcome.materialized_messages.len(), 1);
        assert_eq!(session.messages().len(), 3);
    }

    #[test]
    fn realtime_transcript_interruption_discards_only_matching_response() {
        // R5-5: cross-response isolation invariant — Interrupted on resp_a
        // does NOT touch resp_b's staged content. Both responses use
        // `AssistantTextDelta` (Display lane); under R5-5 resp_a's Display
        // item is RETAINED at Interrupted time and resp_b's continues
        // unaffected, materializing on its later TurnCompleted.
        let mut session = Session::new();

        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "item_user".to_string(),
                previous_item_id: None,
                content_index: 0,
                text: "question".to_string(),
            },
        );
        let _ =
            session.append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTextDelta {
                response_id: "resp_a".to_string(),
                delta_id: "evt_a".to_string(),
                item_id: "item_a".to_string(),
                previous_item_id: Some("item_user".to_string()),
                content_index: 0,
                delta: "interrupted display".to_string(),
            });
        let _ =
            session.append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTextDelta {
                response_id: "resp_b".to_string(),
                delta_id: "evt_b".to_string(),
                item_id: "item_b".to_string(),
                previous_item_id: Some("item_user".to_string()),
                content_index: 0,
                delta: "keep me".to_string(),
            });

        // R5-5: Interrupted commits the resp_a Display item; resp_b
        // remains untouched.
        let interrupt_outcome = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnInterrupted {
                response_id: "resp_a".to_string(),
            },
        );
        assert_eq!(
            interrupt_outcome.materialized_messages.len(),
            1,
            "resp_a's Display item commits on Interrupted"
        );

        let outcome = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "resp_b".to_string(),
                stop_reason: StopReason::EndTurn,
                usage: test_turn_usage(Usage::default()),
            },
        );
        assert_eq!(
            outcome.materialized_messages.len(),
            1,
            "resp_b commits on its TurnCompleted, untouched by resp_a's Interrupted"
        );

        // 1 user + 2 assistant messages.
        assert_eq!(session.messages().len(), 3);
        assert!(matches!(
            &session.messages()[1],
            Message::BlockAssistant(assistant) if block_assistant_text(assistant) == "interrupted display"
        ));
        assert!(matches!(
            &session.messages()[2],
            Message::BlockAssistant(assistant) if block_assistant_text(assistant) == "keep me"
        ));
    }

    // Performance tests for Arc-based CoW

    #[test]
    fn test_fork_shares_arc_no_clone() {
        let mut session = Session::new();
        for i in 0..100 {
            session.push(Message::User(UserMessage::text(format!("Message {i}"))));
        }

        // Fork should share the same Arc, not clone messages
        let forked = session.fork();

        // Both should point to the same underlying data (Arc refcount > 1)
        assert!(Arc::ptr_eq(session.messages.arc(), forked.messages.arc()));
        assert_eq!(forked.messages().len(), 100);
    }

    #[test]
    fn test_fork_at_shares_arc_prefix() {
        let mut session = Session::new();
        for i in 0..100 {
            session.push(Message::User(UserMessage::text(format!("Message {i}"))));
        }

        // Fork at 50 should create new Arc with copied prefix
        let forked = session.fork_at(50);
        assert_eq!(forked.messages().len(), 50);

        // Original should be unchanged
        assert_eq!(session.messages().len(), 100);
    }

    #[test]
    fn test_fork_at_resets_transcript_history_state_for_branch_identity() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text(
            "summarize this".to_string(),
        )));
        session.push(Message::BlockAssistant(BlockAssistantMessage::new(
            vec![AssistantBlock::Text {
                text: "long assistant trace".to_string(),
                meta: None,
            }],
            StopReason::EndTurn,
        )));
        let parent_revision = session.transcript_revision().expect("parent revision");
        session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::Text {
                        text: "compact trace".to_string(),
                        meta: None,
                    }],
                    StopReason::EndTurn,
                ))],
                TranscriptRewriteReason::new("compaction"),
                Some("test".to_string()),
                Some(parent_revision),
            )
            .expect("rewrite should commit");

        let source_head = session.transcript_revision().expect("source head");
        let mut forked = session.fork_at(1);
        assert_ne!(forked.id(), session.id());
        assert!(
            !forked
                .metadata()
                .contains_key(SESSION_TRANSCRIPT_HISTORY_STATE_KEY)
        );
        assert_eq!(
            forked.transcript_revision().expect("fork head"),
            transcript_messages_digest(forked.messages()).expect("fork digest")
        );
        assert!(
            forked
                .transcript_revision_messages(&source_head)
                .expect("fork history lookup")
                .is_none()
        );

        let fork_parent = forked.transcript_revision().expect("fork parent");
        let commit = forked
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text(
                    "branch prompt".to_string(),
                ))],
                TranscriptRewriteReason::new("branch_edit"),
                Some("test".to_string()),
                Some(fork_parent.clone()),
            )
            .expect("fork rewrite should use fork-local parent");
        assert_eq!(commit.parent_revision, fork_parent);
    }

    #[test]
    fn test_push_cow_behavior() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("First".to_string())));

        // Fork shares the Arc
        let forked = session.fork();
        assert!(Arc::ptr_eq(session.messages.arc(), forked.messages.arc()));

        // Push on original triggers CoW - original gets new Arc
        session.push(Message::User(UserMessage::text("Second".to_string())));

        // Now they should have different Arcs
        assert!(!Arc::ptr_eq(session.messages.arc(), forked.messages.arc()));
        assert_eq!(session.messages().len(), 2);
        assert_eq!(forked.messages().len(), 1);
    }

    // Performance tests for lazy timestamp updates

    #[test]
    fn test_push_batch_single_timestamp() {
        let mut session = Session::new();
        let initial_updated = session.updated_at();

        // Use push_batch to add multiple messages without repeated syscalls
        session.push_batch(vec![
            Message::User(UserMessage::text("First".to_string())),
            Message::User(UserMessage::text("Second".to_string())),
            Message::User(UserMessage::text("Third".to_string())),
        ]);

        assert_eq!(session.messages().len(), 3);
        // Timestamp should have been updated once
        assert!(session.updated_at() >= initial_updated);
    }

    #[test]
    fn test_touch_updates_timestamp() {
        let mut session = Session::new();
        let initial = session.updated_at();

        std::thread::sleep(std::time::Duration::from_millis(10));

        // Explicit touch to update timestamp
        session.touch();

        assert!(session.updated_at() > initial);
    }

    #[test]
    fn test_session_push() {
        let mut session = Session::new();
        let initial_updated = session.updated_at();

        // Small delay to ensure time changes
        std::thread::sleep(std::time::Duration::from_millis(10));

        session.push(Message::User(UserMessage::text("Hello".to_string())));

        assert_eq!(session.messages().len(), 1);
        assert!(session.updated_at() > initial_updated);
    }

    /// Regression (downstream fork_off): a fork inherited the source's lifetime
    /// usage, so the child's first turn reported the source's whole history
    /// (1.76e9 input tokens for a one-word reply). A fork starts at zero.
    #[test]
    fn fork_does_not_inherit_the_source_lifetime_usage() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("Hello".to_string())));
        session.record_turn_usage(&test_turn_usage(Usage {
            input_tokens: 1_762_988_458,
            output_tokens: 1_863_286,
            ..Usage::default()
        }));
        assert_eq!(session.total_usage().input_tokens, 1_762_988_458);

        assert_eq!(session.fork_at(1).total_usage(), Usage::default());
        assert_eq!(session.fork().total_usage(), Usage::default());
        assert_eq!(
            session
                .fork_at_complete_boundary(1)
                .expect("complete boundary")
                .total_usage(),
            Usage::default()
        );
        assert_eq!(
            session.total_usage().input_tokens,
            1_762_988_458,
            "forking must not change the source's own usage"
        );
    }

    #[test]
    fn test_session_fork() {
        let mut session = Session::new();
        session.push(Message::System(SystemMessage::new("System prompt")));
        session.push(Message::User(UserMessage::text("Hello".to_string())));
        session.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "Hi!".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: crate::types::message_timestamp_now(),
            assistant_message_id: None,
        }));

        // Fork at index 2 (system + user)
        let forked = session.fork_at(2);
        assert_eq!(forked.messages().len(), 2);
        assert_ne!(forked.id(), session.id());

        // Full fork
        let full_fork = session.fork();
        assert_eq!(full_fork.messages().len(), 3);
    }

    /// A fork child's build state carries every field its source's own
    /// recovery feeds into the next build, value for value, and none of the
    /// source's mob operator authority, launch environment or MCP attachment
    /// requests.
    #[test]
    fn fork_child_projection_carries_session_configuration_and_drops_source_records() {
        let source = SessionBuildState {
            output_schema: Some(
                crate::OutputSchema::from_json_value(serde_json::json!({
                    "type": "object",
                    "properties": {"ok": {"type": "boolean"}}
                }))
                .expect("output schema"),
            ),
            hooks_override: crate::HookRunOverrides {
                entries: vec![crate::HookEntryConfig::default()],
                disable: vec![crate::HookId::new("disabled-hook")],
            },
            budget_limits: Some(crate::BudgetLimits {
                max_tokens: Some(55),
                max_duration: Some(std::time::Duration::from_secs(9)),
                max_turn_duration: Some(std::time::Duration::from_secs(3)),
                max_tool_calls: Some(2),
            }),
            recoverable_tool_defs: vec![ToolDef {
                audience: Default::default(),
                name: "inline_tool".into(),
                description: "recoverable inline tool".to_string(),
                input_schema: serde_json::json!({"type": "object"}),
                provenance: None,
            }],
            silent_comms_intents: vec!["peer-b".to_string()],
            max_inline_peer_notifications: Some(4),
            app_context: Some(serde_json::json!({"surface": "rpc"})),
            additional_instructions: Some(vec!["be precise".to_string()]),
            shell_env: Some(HashMap::from([(
                "MEERKAT_MODE".to_string(),
                "test".to_string(),
            )])),
            shell_timeout_secs: std::num::NonZeroU64::new(7),
            mob_tool_authority_context: Some(
                crate::service::MobToolAuthorityContext::generated_for_test(
                    crate::service::OpaquePrincipalToken::new("source-member"),
                    false,
                    false,
                    false,
                    std::collections::BTreeSet::from(["mob-a".to_string()]),
                    std::collections::BTreeMap::new(),
                    None,
                    None,
                ),
            ),
            call_timeout_override: crate::CallTimeoutOverride::Value(
                std::time::Duration::from_secs(42),
            ),
            mcp_attachment_intents: vec![crate::McpSessionAttachmentIntent {
                descriptor: crate::McpAttachmentDescriptorIdentity {
                    server_name: "docs".to_string(),
                    target: crate::McpAttachmentTarget::Http {
                        location: "https://mcp.example.test/docs".to_string(),
                        withheld: false,
                        binding: None,
                    },
                    oauth_account: None,
                    oauth_account_selection: None,
                    connector_account: None,
                },
                disposition: crate::McpAttachmentIntentDisposition::Requested,
                revision: 3,
            }],
            mcp_attachment_intent_revision: 3,
        };
        // An unset field serializes to nothing, so one key per field shows
        // that every field of the source is set.
        let source_document = serde_json::to_value(&source).expect("source build state");
        let source_document = source_document.as_object().expect("an object");
        assert_eq!(
            source_document.len(),
            14,
            "every field of the source is set: {source_document:?}"
        );

        let child = source.fork_child_projection();
        assert!(
            child.mob_tool_authority_context.is_none(),
            "a fork child holds no mob operator authority"
        );
        assert!(
            child.shell_env.is_none(),
            "a fork child inherits no launch environment"
        );
        assert!(
            child.mcp_attachment_intents.is_empty(),
            "a fork child inherits no MCP attachment requests"
        );
        assert_eq!(
            child.mcp_attachment_intent_revision, 0,
            "a fork child's attachment revisions start over"
        );

        const NOT_INHERITED: [&str; 4] = [
            "shell_env",
            "mob_tool_authority_context",
            "mcp_attachment_intents",
            "mcp_attachment_intent_revision",
        ];
        let child_document = serde_json::to_value(&child).expect("child build state");
        let child_document = child_document.as_object().expect("an object");
        for (field, value) in source_document {
            if NOT_INHERITED.contains(&field.as_str()) {
                continue;
            }
            assert_eq!(
                child_document.get(field),
                Some(value),
                "a fork child carries {field}"
            );
        }
        assert_eq!(
            child_document.len(),
            source_document.len() - NOT_INHERITED.len(),
            "a fork child carries nothing else: {child_document:?}"
        );

        // The fork commit writes the child's state through the canonical
        // persist gate.
        Session::new()
            .set_build_state(child)
            .expect("the persist gate admits a fork child's build state");
    }

    #[test]
    fn a_deferred_template_has_no_messages_and_no_deferred_turn_state() {
        assert!(Session::new().is_deferred_template());

        let mut with_message = Session::new();
        with_message.push(Message::User(UserMessage::text("hello")));
        assert!(!with_message.is_deferred_template());

        let mut with_state = Session::new();
        with_state
            .set_deferred_turn_state(SessionDeferredTurnState::default())
            .expect("deferred-turn state should serialize");
        assert!(!with_state.is_deferred_template());
    }

    #[test]
    fn test_session_forks_drop_generated_authority_metadata() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("original")));
        session.set_metadata("ordinary", serde_json::json!("keep"));
        session
            .set_build_state(SessionBuildState::default())
            .expect("build state should serialize");
        session
            .set_deferred_turn_state(SessionDeferredTurnState::default())
            .expect("deferred-turn state should serialize");
        session
            .set_tool_visibility_state(
                AuthorizedSessionToolVisibilityState::from_generated_authority(
                    SessionToolVisibilityState::default(),
                ),
            )
            .expect("visibility state should serialize");
        let _ = session.append_realtime_transcript_event(RealtimeTranscriptEvent::ItemObserved {
            item_id: "rt-item".to_string(),
            previous_item_id: None,
            role: RealtimeTranscriptRole::User,
            response_id: None,
        });
        session.metadata.insert(
            crate::memory::SESSION_COMPACTION_PROJECTION_INTENTS_KEY.to_string(),
            serde_json::json!([{"sealed_projection": "must-not-fork"}]),
        );
        assert!(
            !session
                .metadata()
                .contains_key(SESSION_REALTIME_TRANSCRIPT_STATE_KEY),
            "typed realtime authority must not leak into the raw metadata map"
        );
        assert_eq!(
            session
                .realtime_component_event_prefix()
                .expect("realtime component prefix")
                .event_count(),
            1,
            "test setup should park one typed realtime event"
        );

        let forked_at = session.fork_at(1);
        let full_fork = session.fork();
        let replaced = session
            .fork_replacing(
                0,
                TranscriptReplacement::Message {
                    message: Message::User(UserMessage::text("replacement")),
                },
            )
            .expect("replacement fork should succeed");

        for forked in [&forked_at, &full_fork, &replaced] {
            assert_eq!(forked.metadata().get("ordinary").unwrap(), "keep");
            assert!(
                !forked.metadata().contains_key(SESSION_BUILD_STATE_KEY),
                "forked sessions must not raw-copy durable build-state authority"
            );
            assert!(
                !forked
                    .metadata()
                    .contains_key(SESSION_DEFERRED_TURN_STATE_KEY),
                "forked sessions must not raw-copy deferred-turn authority state"
            );
            assert!(
                !forked
                    .metadata()
                    .contains_key(SESSION_TOOL_VISIBILITY_STATE_KEY),
                "forked sessions must not raw-copy tool-visibility authority state"
            );
            assert!(
                !forked
                    .metadata()
                    .contains_key(SESSION_REALTIME_TRANSCRIPT_STATE_KEY),
                "forked sessions must not raw-copy realtime transcript authority state"
            );
            assert_eq!(
                forked
                    .realtime_component_event_prefix()
                    .expect("fork realtime component prefix")
                    .event_count(),
                0,
                "forked sessions must start a new empty realtime component lineage"
            );
            assert!(
                !forked
                    .metadata()
                    .contains_key(crate::memory::SESSION_COMPACTION_PROJECTION_INTENTS_KEY),
                "forked sessions must not raw-copy compaction outbox authority"
            );
        }
    }

    #[test]
    fn test_session_metadata() {
        let mut session = Session::new();
        session.set_metadata("key", serde_json::json!("value"));

        assert_eq!(session.metadata().get("key").unwrap(), "value");
    }

    #[test]
    fn identical_metadata_projection_is_wire_idempotent() {
        let mut session = Session::new();
        session.set_metadata("key", serde_json::json!({ "value": 1 }));
        let updated_at = session.updated_at;
        let bytes = session
            .to_persisted_bytes()
            .expect("session bytes before identical projection");

        session.set_metadata("key", serde_json::json!({ "value": 1 }));
        session.remove_metadata("already_absent");

        assert_eq!(
            session.updated_at, updated_at,
            "an identical durable projection must not manufacture a content mutation"
        );
        assert_eq!(
            session
                .to_persisted_bytes()
                .expect("session bytes after identical projection"),
            bytes,
            "an identical durable projection must not rotate current Session bytes"
        );
    }

    #[test]
    fn session_metadata_realm_id_is_back_read_compatible_string() {
        // A typed realm_id serializes as a bare JSON string (byte-identical to
        // the prior Option<String> durable shape).
        let metadata = SessionMetadata {
            model_fallback: None,
            schema_version: SESSION_METADATA_SCHEMA_VERSION,
            model: "test-model".to_string(),
            max_tokens: 1024,
            structured_output_retries: 2,
            provider: Provider::Other,
            self_hosted_server_id: None,
            provider_params: None,
            tooling: SessionTooling::default(),
            keep_alive: false,
            comms_name: None,
            peer_meta: None,
            realm_id: Some(crate::RealmId::parse("env_default").unwrap()),
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        };
        let value = serde_json::to_value(&metadata).unwrap();
        assert_eq!(
            value.get("realm_id"),
            Some(&serde_json::json!("env_default")),
            "typed realm_id must serialize as a bare slug string"
        );

        // A legacy persisted row stored realm_id as a JSON string; it must
        // deserialize into the typed RealmId (durable back-read).
        let legacy = serde_json::json!({
            "schema_version": SESSION_METADATA_SCHEMA_VERSION,
            "model": "test-model",
            "max_tokens": 1024,
            "structured_output_retries": 2,
            "provider": "other",
            "tooling": SessionTooling::default(),
            "keep_alive": false,
            "comms_name": null,
            "realm_id": "legacy_realm",
        });
        let restored: SessionMetadata = serde_json::from_value(legacy).unwrap();
        assert_eq!(
            restored.realm_id.as_ref().map(crate::RealmId::as_str),
            Some("legacy_realm")
        );
    }

    /// Ask 6: `SessionTooling.tool_access_policy` is additive — a persisted
    /// row without the field back-reads as `None` (unrestricted), `None` is
    /// omitted on write (durable shape unchanged for ungated sessions), and a
    /// resolved policy round-trips intact.
    #[test]
    fn session_tooling_tool_access_policy_round_trip_and_absent_default() {
        // Absent field back-reads as None.
        let legacy = serde_json::json!({});
        let restored: SessionTooling = serde_json::from_value(legacy).unwrap();
        assert_eq!(restored.tool_access_policy, None);

        // None is omitted on write — ungated sessions keep their prior shape.
        let value = serde_json::to_value(SessionTooling::default()).unwrap();
        assert!(
            value.get("tool_access_policy").is_none(),
            "None policy must not serialize"
        );

        // A resolved policy round-trips intact.
        let tooling = SessionTooling {
            tool_access_policy: Some(crate::ops::ToolAccessPolicy::AllowList(
                ["read_file", "send_message"].into_iter().collect(),
            )),
            ..SessionTooling::default()
        };
        let value = serde_json::to_value(&tooling).unwrap();
        let restored: SessionTooling = serde_json::from_value(value).unwrap();
        assert_eq!(restored.tool_access_policy, tooling.tool_access_policy);
    }

    #[test]
    fn lifecycle_terminal_typed_round_trip() {
        let mut session = Session::new();
        assert_eq!(session.lifecycle_terminal(), None);

        session
            .set_lifecycle_terminal(SessionLifecycleTerminal::Archived)
            .expect("typed terminal write should serialize");
        assert_eq!(
            session.lifecycle_terminal(),
            Some(SessionLifecycleTerminal::Archived)
        );
        assert!(
            session
                .lifecycle_terminal()
                .is_some_and(SessionLifecycleTerminal::is_archived)
        );
        // Persisted JSON for the typed key is the snake_case variant string.
        assert_eq!(
            session
                .metadata()
                .get(SESSION_LIFECYCLE_TERMINAL_KEY)
                .unwrap(),
            &serde_json::json!("archived")
        );
    }

    #[test]
    fn recovered_head_adoption_keeps_archived_absorbing_from_either_copy() {
        let mut archived_recovery = Session::new();
        archived_recovery
            .set_lifecycle_terminal(SessionLifecycleTerminal::Archived)
            .expect("archive terminal serializes");
        let mut active_head = archived_recovery.clone();
        active_head
            .set_lifecycle_terminal(SessionLifecycleTerminal::Active)
            .expect("active terminal serializes");
        archived_recovery
            .adopt_recovered_head_state(&active_head)
            .expect("generated lifecycle merge resolves");
        assert_eq!(
            archived_recovery.lifecycle_terminal(),
            Some(SessionLifecycleTerminal::Archived),
            "a newer Active projection must not resurrect an Archived recovery base"
        );

        let mut active_recovery = Session::new();
        active_recovery
            .set_lifecycle_terminal(SessionLifecycleTerminal::Active)
            .expect("active terminal serializes");
        let mut archived_head = active_recovery.clone();
        archived_head
            .set_lifecycle_terminal(SessionLifecycleTerminal::Archived)
            .expect("archive terminal serializes");
        active_recovery
            .adopt_recovered_head_state(&archived_head)
            .expect("generated lifecycle merge resolves");
        assert_eq!(
            active_recovery.lifecycle_terminal(),
            Some(SessionLifecycleTerminal::Archived),
            "an Archived durable head must remain terminal after recovery adoption"
        );
    }

    #[test]
    fn lifecycle_terminal_key_rejects_raw_mutation() {
        let mut session = Session::new();
        assert!(
            session
                .try_set_metadata(
                    SESSION_LIFECYCLE_TERMINAL_KEY,
                    serde_json::json!("archived")
                )
                .is_err(),
            "the typed lifecycle-terminal key is reserved for session authority"
        );
    }

    #[test]
    fn test_session_metadata_backfill_preserves_timestamp() {
        let mut session = Session::new();
        let initial_updated = session.updated_at();

        std::thread::sleep(std::time::Duration::from_millis(10));

        assert!(session.backfill_metadata_if_absent("key", serde_json::json!("value")));
        assert_eq!(session.metadata().get("key").unwrap(), "value");
        assert_eq!(session.updated_at(), initial_updated);
        assert!(!session.backfill_metadata_if_absent("key", serde_json::json!("other")));
        assert_eq!(session.metadata().get("key").unwrap(), "value");
        assert_eq!(session.updated_at(), initial_updated);
    }

    #[test]
    fn test_reserved_generated_authority_metadata_rejects_raw_mutation() {
        let mut session = Session::new();

        assert!(
            session
                .try_set_metadata(SESSION_METADATA_KEY, serde_json::json!({}))
                .is_err()
        );
        assert!(
            session
                .try_set_metadata(SESSION_BUILD_STATE_KEY, serde_json::json!({}))
                .is_err()
        );
        assert!(
            session
                .try_set_metadata(
                    SESSION_TRANSCRIPT_REWRITE_PREFIX_AUTHORITY_KEY,
                    serde_json::json!({
                        "occurrence_count": 0,
                        "digest": "sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"
                    })
                )
                .is_err(),
            "raw metadata must not forge rewrite-prefix authority"
        );
        let compaction_intents_key = crate::memory::SESSION_COMPACTION_PROJECTION_INTENTS_KEY;
        let sealed_compaction_intents =
            serde_json::json!([{"sealed_projection": "typed-owner-only"}]);
        session.metadata.insert(
            compaction_intents_key.to_string(),
            sealed_compaction_intents.clone(),
        );
        assert!(
            session
                .try_set_metadata(compaction_intents_key, serde_json::json!([]))
                .is_err(),
            "raw metadata must not overwrite compaction outbox authority"
        );
        session.remove_metadata(compaction_intents_key);
        assert_eq!(
            session.metadata().get(compaction_intents_key),
            Some(&sealed_compaction_intents),
            "raw metadata removal must not erase compaction outbox authority"
        );
        let mut absent = Session::new();
        assert!(
            !absent.backfill_metadata_if_absent(
                compaction_intents_key,
                serde_json::json!([{"forged_projection": true}])
            ),
            "compatibility backfill must not fabricate compaction outbox authority"
        );
        assert!(!absent.metadata().contains_key(compaction_intents_key));
        session
            .set_session_metadata(SessionMetadata {
                model_fallback: None,
                schema_version: SESSION_METADATA_SCHEMA_VERSION,
                model: "test-model".to_string(),
                max_tokens: 1024,
                structured_output_retries: 2,
                provider: Provider::Other,
                self_hosted_server_id: None,
                provider_params: None,
                tooling: SessionTooling::default(),
                keep_alive: false,
                comms_name: None,
                peer_meta: None,
                realm_id: None,
                instance_id: None,
                backend: None,
                config_generation: None,
                auth_binding: None,
                mob_member_binding: None,
            })
            .expect("typed metadata setter should route through generated authority");
        session
            .set_build_state(SessionBuildState::default())
            .expect("typed build-state setter should route through generated authority");
        session.remove_metadata(SESSION_METADATA_KEY);
        session.remove_metadata(SESSION_BUILD_STATE_KEY);
        assert!(
            session.metadata().contains_key(SESSION_METADATA_KEY),
            "raw removal must not delete generated-authority session metadata"
        );
        assert!(
            session.metadata().contains_key(SESSION_BUILD_STATE_KEY),
            "raw removal must not delete generated-authority build state"
        );
        session.set_metadata(SESSION_DEFERRED_TURN_STATE_KEY, serde_json::json!({}));
        assert!(
            !session
                .metadata()
                .contains_key(SESSION_DEFERRED_TURN_STATE_KEY)
        );
        session.metadata.insert(
            SESSION_METADATA_KEY.to_string(),
            serde_json::json!("not-metadata"),
        );
        assert!(
            session.try_session_metadata().is_err(),
            "malformed session metadata must not decode as absent/default"
        );

        session.metadata.insert(
            SESSION_BUILD_STATE_KEY.to_string(),
            serde_json::json!("not-build-state"),
        );
        assert!(
            session.try_build_state().is_err(),
            "malformed build state must not decode as absent/default"
        );

        assert!(
            session
                .try_set_metadata(SESSION_TOOL_VISIBILITY_STATE_KEY, serde_json::json!({}))
                .is_err()
        );
        session
            .set_tool_visibility_state(
                AuthorizedSessionToolVisibilityState::from_generated_authority(
                    SessionToolVisibilityState::default(),
                ),
            )
            .expect("typed visibility setter should route through typed authority handoff");
        session.remove_metadata(SESSION_TOOL_VISIBILITY_STATE_KEY);
        assert!(
            session
                .metadata()
                .contains_key(SESSION_TOOL_VISIBILITY_STATE_KEY)
        );
        session.clear_tool_visibility_state();
        assert!(
            !session
                .metadata()
                .contains_key(SESSION_TOOL_VISIBILITY_STATE_KEY)
        );
        assert!(
            session
                .try_set_metadata(SESSION_REALTIME_TRANSCRIPT_STATE_KEY, serde_json::json!({}))
                .is_err()
        );
        let _ = session.append_realtime_transcript_event(RealtimeTranscriptEvent::ItemObserved {
            item_id: "rt-item".to_string(),
            previous_item_id: None,
            role: RealtimeTranscriptRole::User,
            response_id: None,
        });
        assert!(
            !session
                .metadata()
                .contains_key(SESSION_REALTIME_TRANSCRIPT_STATE_KEY),
            "typed realtime transcript append must not recreate raw shadow authority"
        );
        assert_eq!(
            session
                .realtime_component_event_prefix()
                .expect("typed realtime prefix")
                .event_count(),
            1,
            "typed append must advance the authenticated component prefix"
        );
        session.metadata.insert(
            SESSION_REALTIME_TRANSCRIPT_STATE_KEY.to_string(),
            serde_json::json!("not-a-state"),
        );
        let whole_blob =
            serde_json::to_value(&session).expect("typed projection must override a raw shadow");
        let projected = whole_blob
            .get("metadata")
            .and_then(serde_json::Value::as_object)
            .and_then(|metadata| metadata.get(SESSION_REALTIME_TRANSCRIPT_STATE_KEY))
            .expect("WholeBlob projection");
        assert!(
            serde_json::from_value::<SessionRealtimeTranscriptState>(projected.clone()).is_ok(),
            "WholeBlob encoding must derive from typed authority, never a raw metadata shadow"
        );
    }

    #[test]
    fn mcp_attachment_intents_persist_in_the_session_build_state() {
        let mut session = Session::new();
        session
            .set_build_state(SessionBuildState::default())
            .expect("default build state");
        let descriptor = crate::McpAttachmentDescriptorIdentity {
            server_name: "docs".to_string(),
            target: crate::McpAttachmentTarget::Http {
                location: "https://docs.example/mcp".to_string(),
                withheld: false,
                binding: None,
            },
            oauth_account: Some("acct-1".to_string()),
            oauth_account_selection: None,
            connector_account: None,
        };
        let recorded = session
            .apply_mcp_attachment_intent_mutation(crate::McpAttachmentIntentMutation::Request {
                descriptor: descriptor.clone(),
            })
            .expect("record the request");
        assert_eq!(
            recorded.revision,
            Some(crate::MCP_ATTACHMENT_REVISION_BASE + 1)
        );

        // The record survives the session's durable encoding.
        let encoded = serde_json::to_value(&session).expect("encode session");
        let restored: Session = serde_json::from_value(encoded).expect("decode session");
        let intents = restored
            .build_state()
            .expect("build state")
            .mcp_attachment_intents;
        assert_eq!(intents.len(), 1);
        assert_eq!(intents[0].descriptor, descriptor);
        assert_eq!(
            intents[0].disposition,
            crate::McpAttachmentIntentDisposition::Requested
        );

        // Withdrawal clears it; a no-op withdrawal changes nothing.
        let mut session = restored;
        let withdrawn = session
            .apply_mcp_attachment_intent_mutation(crate::McpAttachmentIntentMutation::Withdraw {
                server_name: "docs".to_string(),
            })
            .expect("withdraw");
        assert!(withdrawn.changed);
        assert!(
            session
                .build_state()
                .expect("build state")
                .mcp_attachment_intents
                .is_empty()
        );
        let again = session
            .apply_mcp_attachment_intent_mutation(crate::McpAttachmentIntentMutation::Withdraw {
                server_name: "docs".to_string(),
            })
            .expect("withdraw again");
        assert!(!again.changed);

        // The revision counter survives removal and the durable encoding, so
        // the next request of the name never reuses a revision.
        let encoded = serde_json::to_value(&session).expect("encode session");
        let mut session: Session = serde_json::from_value(encoded).expect("decode session");
        let rerequested = session
            .apply_mcp_attachment_intent_mutation(crate::McpAttachmentIntentMutation::Request {
                descriptor,
            })
            .expect("request again");
        assert_eq!(
            rerequested.revision,
            Some(crate::MCP_ATTACHMENT_REVISION_BASE + 2)
        );
    }

    #[test]
    fn predecessor_mcp_attachment_intents_decode_as_renewal_required_and_never_reuse_revisions() {
        use crate::{McpAttachmentIntentDisposition as Disposition, McpAttachmentIntentMutation};
        let mut session = Session::new();
        let mut state = serde_json::to_value(SessionBuildState::default()).expect("encode");
        // Literal predecessor rows: command-only stdio, raw-URL HTTP and a
        // realm/slot/account-only connector, with no session counter.
        state["mcp_attachment_intents"] = serde_json::json!([
            {
                "descriptor": {
                    "server_name": "local",
                    "target": { "kind": "stdio", "command": "python" }
                },
                "disposition": "suppressed_by_logout",
                "revision": 2
            },
            {
                "descriptor": {
                    "server_name": "docs",
                    "target": { "kind": "http", "url": "https://u:p@docs.example/mcp?k=v" },
                    "oauth_account": "acct-1"
                },
                "disposition": "requested",
                "revision": 1
            },
            {
                "descriptor": {
                    "server_name": "mail",
                    "target": { "kind": "stdio", "command": "mail-mcp" },
                    "connector_account": { "realm_id": "r", "slot_id": "s", "account": "a" }
                },
                "disposition": "requested",
                "revision": 3
            }
        ]);
        session.set_metadata_unchecked(SESSION_BUILD_STATE_KEY, state);

        // The session's build state still decodes; every predecessor row is
        // kept by name, disposition and revision but proves no target.
        let restored = session
            .try_build_state()
            .expect("predecessor rows never fail the build state")
            .expect("build state");
        assert_eq!(restored.mcp_attachment_intent_revision, 0);
        let rows: Vec<_> = restored
            .mcp_attachment_intents
            .iter()
            .map(|row| {
                (
                    row.descriptor.server_name.as_str(),
                    row.disposition,
                    row.revision,
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("local", Disposition::SuppressedByLogout, 2),
                ("docs", Disposition::Requested, 1),
                ("mail", Disposition::Requested, 3),
            ]
        );
        for row in &restored.mcp_attachment_intents {
            assert_eq!(
                row.descriptor.target,
                crate::McpAttachmentTarget::Predecessor
            );
            assert!(!row.descriptor.target.is_exact());
        }
        let encoded = serde_json::to_string(&restored).expect("encode");
        assert!(!encoded.contains("u:p@") && !encoded.contains("k=v"));

        // Withdraw, re-request and suppress the same name: the callback held
        // from the predecessor row (revision 2) stays stale and changes
        // nothing, and the fresh one still reinstates.
        let name = || "local".to_string();
        session
            .apply_mcp_attachment_intent_mutation(McpAttachmentIntentMutation::Withdraw {
                server_name: name(),
            })
            .expect("withdraw");
        let descriptor = crate::McpAttachmentDescriptorIdentity {
            server_name: name(),
            target: crate::McpAttachmentTarget::Stdio {
                command: "python".to_string(),
                env_names: Vec::new(),
                secret_env_names: Vec::new(),
                withheld: false,
                binding: None,
                cwd: None,
            },
            oauth_account: None,
            oauth_account_selection: None,
            connector_account: None,
        };
        session
            .apply_mcp_attachment_intent_mutation(McpAttachmentIntentMutation::Request {
                descriptor,
            })
            .expect("request again");
        let suppressed = session
            .apply_mcp_attachment_intent_mutation(McpAttachmentIntentMutation::SuppressByLogout {
                server_name: name(),
            })
            .expect("suppress again");
        let fresh = suppressed.revision.expect("fresh revision");
        assert!(fresh > crate::MCP_ATTACHMENT_REVISION_BASE);
        let before = session.build_state().expect("build state");
        for stale in [1, 2, 3] {
            assert!(
                session
                    .apply_mcp_attachment_intent_mutation(McpAttachmentIntentMutation::Reinstate {
                        server_name: name(),
                        expected_revision: stale,
                    })
                    .is_err()
            );
        }
        assert_eq!(
            session
                .build_state()
                .expect("build state")
                .mcp_attachment_intents,
            before.mcp_attachment_intents
        );
        session
            .apply_mcp_attachment_intent_mutation(McpAttachmentIntentMutation::Reinstate {
                server_name: name(),
                expected_revision: fresh,
            })
            .expect("the fresh callback reinstates");

        // A predecessor row may carry any u64 revision, so the base alone
        // proves nothing: removing a sole row keeps its revision as the
        // session's floor (persisted), and a held callback for it stays
        // stale after the name is requested and suppressed again.
        let predecessor_session = |revision: u64| {
            let mut session = Session::new();
            let mut state = serde_json::to_value(SessionBuildState::default()).expect("encode");
            state["mcp_attachment_intents"] = serde_json::json!([{
                "descriptor": {
                    "server_name": "local",
                    "target": { "kind": "stdio", "command": "python" }
                },
                "disposition": "suppressed_by_logout",
                "revision": revision
            }]);
            session.set_metadata_unchecked(SESSION_BUILD_STATE_KEY, state);
            session
        };
        let held = crate::MCP_ATTACHMENT_REVISION_BASE + 2;
        let mut session = predecessor_session(held);
        let withdrawn = session
            .apply_mcp_attachment_intent_mutation(McpAttachmentIntentMutation::Withdraw {
                server_name: name(),
            })
            .expect("withdraw");
        assert!(withdrawn.changed);
        let encoded = serde_json::to_value(&session).expect("encode");
        let mut session: Session = serde_json::from_value(encoded).expect("decode");
        assert_eq!(
            session
                .build_state()
                .expect("build state")
                .mcp_attachment_intent_revision,
            held,
            "the removed row's revision is the persisted floor"
        );
        session
            .apply_mcp_attachment_intent_mutation(McpAttachmentIntentMutation::Request {
                descriptor: crate::McpAttachmentDescriptorIdentity {
                    server_name: name(),
                    target: crate::McpAttachmentTarget::Stdio {
                        command: "python".to_string(),
                        env_names: Vec::new(),
                        secret_env_names: Vec::new(),
                        withheld: false,
                        binding: None,
                        cwd: None,
                    },
                    oauth_account: None,
                    oauth_account_selection: None,
                    connector_account: None,
                },
            })
            .expect("request again");
        let suppressed = session
            .apply_mcp_attachment_intent_mutation(McpAttachmentIntentMutation::SuppressByLogout {
                server_name: name(),
            })
            .expect("suppress again");
        assert!(suppressed.revision.expect("revision") > held);
        assert!(
            session
                .apply_mcp_attachment_intent_mutation(McpAttachmentIntentMutation::Reinstate {
                    server_name: name(),
                    expected_revision: held,
                })
                .is_err(),
            "the held predecessor callback stays stale"
        );

        // Removing a sole row at u64::MAX keeps exhaustion.
        let mut session = predecessor_session(u64::MAX);
        session
            .apply_mcp_attachment_intent_mutation(McpAttachmentIntentMutation::Withdraw {
                server_name: name(),
            })
            .expect("withdraw");
        assert!(
            session
                .apply_mcp_attachment_intent_mutation(McpAttachmentIntentMutation::Request {
                    descriptor: crate::McpAttachmentDescriptorIdentity {
                        server_name: name(),
                        target: crate::McpAttachmentTarget::Predecessor,
                        oauth_account: None,
                        oauth_account_selection: None,
                        connector_account: None,
                    },
                })
                .is_err(),
            "an exhausted counter stays exhausted after removal"
        );
    }

    #[test]
    fn test_session_mob_tool_authority_context_persists_projection_without_authority_seal() {
        let mut session = Session::new();
        session
            .set_build_state(SessionBuildState::default())
            .expect("session build state should serialize");
        let authority = MobToolAuthorityContext::generated_for_test(
            crate::service::OpaquePrincipalToken::new("opaque-principal"),
            false,
            false,
            false,
            std::collections::BTreeSet::from(["mob-a".to_string()]),
            std::collections::BTreeMap::new(),
            None,
            Some("audit-1".to_string()),
        );
        let incarnation = authority.mob_incarnations()["mob-a"];

        session
            .set_mob_tool_authority_context(Some(authority))
            .expect("authority should serialize");
        assert!(session.mob_tool_authority_context().is_none());
        let stored = session
            .build_state()
            .and_then(|state| state.mob_tool_authority_context)
            .expect("stored projection should deserialize");
        assert!(!stored.is_generated_authority_context());
        assert!(!stored.can_manage_mob("mob-a", incarnation));

        session
            .set_mob_tool_authority_context(None)
            .expect("authority should clear");
        assert!(session.mob_tool_authority_context().is_none());
    }

    #[test]
    fn test_session_build_state_rejects_forged_mob_authority_projection() {
        let mut session = Session::new();
        let authority = MobToolAuthorityContext::generated_for_test(
            crate::service::OpaquePrincipalToken::new("opaque-principal"),
            false,
            false,
            false,
            std::collections::BTreeSet::from(["mob-a".to_string()]),
            std::collections::BTreeMap::new(),
            None,
            Some("audit-1".to_string()),
        );
        let forged_projection: MobToolAuthorityContext =
            serde_json::from_value(serde_json::to_value(authority).expect("serialize authority"))
                .expect("deserialize projection");
        assert!(!forged_projection.is_generated_authority_context());

        let err = session
            .set_build_state(SessionBuildState {
                mob_tool_authority_context: Some(forged_projection),
                ..Default::default()
            })
            .expect_err("forged build state must be rejected by generated authority");
        // The build-state-persist admission decision now lives in the canonical
        // SessionDocumentMachineAuthority durable-config region (LUC-524); the rejection
        // surfaces with that machine's authority wording.
        assert!(
            err.to_string()
                .contains("generated session document authority rejected"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn test_session_tool_visibility_state_roundtrip() {
        let mut session = Session::new();
        let state = SessionToolVisibilityState {
            inherited_base_filter: ToolFilter::Allow(["visible".to_string()].into_iter().collect()),
            active_filter: ToolFilter::Allow(
                ["visible".to_string(), "missing".to_string()]
                    .into_iter()
                    .collect(),
            ),
            staged_filter: ToolFilter::Allow(
                ["visible".to_string(), "missing".to_string()]
                    .into_iter()
                    .collect(),
            ),
            active_revision: 1,
            staged_revision: 2,
            ..Default::default()
        };

        session
            .set_tool_visibility_state(
                AuthorizedSessionToolVisibilityState::from_generated_authority(state.clone()),
            )
            .expect("tool visibility state should serialize");
        assert_eq!(session.tool_visibility_state().unwrap(), Some(state));
    }

    /// #1807: visibility state persisted before `policy_base_filter` existed
    /// still loads (the filter defaults to `All`), a state without a policy
    /// filter persists byte-identically to the old shape, and a policy
    /// filter round-trips.
    #[test]
    fn test_session_tool_visibility_state_policy_filter_is_backward_compatible() {
        let inherited = ToolFilter::Allow(["visible".to_string()].into_iter().collect());
        let old_format = serde_json::json!({
            "inherited_base_filter": serde_json::to_value(&inherited).unwrap(),
            "active_revision": 3,
        });
        let mut session = Session::new();
        session
            .metadata
            .insert(SESSION_TOOL_VISIBILITY_STATE_KEY.to_string(), old_format);
        let loaded = session
            .tool_visibility_state()
            .expect("old-format visibility state decodes")
            .expect("present");
        assert_eq!(loaded.policy_base_filter, ToolFilter::All);
        assert_eq!(loaded.inherited_base_filter, inherited);
        assert_eq!(loaded.active_revision, 3);

        let without_policy = serde_json::to_value(&loaded).unwrap();
        assert!(
            without_policy.get("policy_base_filter").is_none(),
            "an absent policy filter keeps the old persisted shape: {without_policy}"
        );

        let with_policy = SessionToolVisibilityState {
            policy_base_filter: ToolFilter::Deny(
                ["spawn_member".to_string()].into_iter().collect(),
            ),
            ..loaded
        };
        let mut session = Session::new();
        session
            .set_tool_visibility_state(
                AuthorizedSessionToolVisibilityState::from_generated_authority(with_policy.clone()),
            )
            .expect("tool visibility state should serialize");
        assert_eq!(session.tool_visibility_state().unwrap(), Some(with_policy));
    }

    #[test]
    fn test_session_tool_visibility_state_malformed_returns_error() {
        let mut session = Session::new();
        session.metadata.insert(
            SESSION_TOOL_VISIBILITY_STATE_KEY.to_string(),
            serde_json::json!({
                "active_filter": {
                    "unexpected_filter_kind": ["secret"]
                }
            }),
        );

        assert!(
            session.tool_visibility_state().is_err(),
            "malformed canonical visibility metadata must not decode as absent/default"
        );
    }

    #[test]
    fn test_session_serialization() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("Test".to_string())));

        let json = serde_json::to_string(&session).unwrap();
        let parsed: Session = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.id(), session.id());
        assert_eq!(parsed.messages().len(), 1);
        assert_eq!(parsed.version(), SESSION_VERSION);
    }

    #[test]
    fn test_session_meta_from_session() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("Hello".to_string())));
        session.push(Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "Hi!".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: crate::types::message_timestamp_now(),
            assistant_message_id: None,
        }));
        session.record_cumulative_usage(Usage {
            input_tokens: 10,
            output_tokens: 5,
            cache_creation_tokens: None,
            cache_read_tokens: None,
            reasoning_tokens: None,
            provider_accounting: None,
        });

        let meta = SessionMeta::from(&session);
        assert_eq!(meta.id, *session.id());
        assert_eq!(meta.message_count, 2);
        assert_eq!(meta.total_tokens, 15);
    }

    #[test]
    fn deferred_tool_result_redelivery_is_idempotent_per_exact_payload() {
        let mut state = SessionDeferredTurnState::default();
        let results = vec![
            ToolResult::new("callback-a".to_string(), "a".to_string(), false),
            ToolResult::new("callback-b".to_string(), "b".to_string(), false),
        ];
        assert_eq!(
            state.stage_tool_results(results.clone(), SystemTime::UNIX_EPOCH),
            2
        );
        let before = serde_json::to_value(&state).expect("serialize staged state");

        assert_eq!(
            state.stage_tool_results(
                results,
                SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1),
            ),
            0,
            "identical redelivery must coalesce without restaging"
        );
        assert_eq!(
            serde_json::to_value(&state).expect("serialize redelivered state"),
            before,
            "duplicate ingress must be a byte-identical no-op"
        );
    }

    #[test]
    fn deferred_tool_result_conflict_and_wrong_id_fail_without_poison_after_replay() {
        let mut state = SessionDeferredTurnState::default();
        state
            .try_stage_tool_results(
                vec![ToolResult::new(
                    "callback-a".to_string(),
                    "approved".to_string(),
                    false,
                )],
                SystemTime::UNIX_EPOCH,
            )
            .expect("first callback payload should stage");
        let mut replayed: SessionDeferredTurnState = serde_json::from_value(
            serde_json::to_value(&state).expect("serialize deferred callback state"),
        )
        .expect("restore deferred callback state");
        let before = serde_json::to_value(&replayed).expect("serialize replayed state");

        assert!(matches!(
            replayed.try_stage_tool_results(
                vec![ToolResult::new(
                    "callback-a".to_string(),
                    "denied".to_string(),
                    false,
                )],
                SystemTime::UNIX_EPOCH,
            ),
            Err(DeferredToolResultsIngressError::ConflictingRedelivery(id))
                if id == "callback-a"
        ));
        assert_eq!(serde_json::to_value(&replayed).unwrap(), before);

        assert!(matches!(
            replayed.try_stage_tool_results(
                vec![ToolResult::new(
                    "callback-b".to_string(),
                    "wrong".to_string(),
                    false,
                )],
                SystemTime::UNIX_EPOCH,
            ),
            Err(DeferredToolResultsIngressError::WrongToolUseId(id))
                if id == "callback-b"
        ));
        assert_eq!(
            serde_json::to_value(&replayed).unwrap(),
            before,
            "typed ingress refusals must leave the valid pending continuation intact"
        );
    }

    /// A callback's result that the session cannot keep is staged as the
    /// tool error that answers its call: the staged document never holds
    /// the result, it is written and reads back, and the same result handed
    /// again is the no-op a redelivery is.
    #[test]
    fn a_callback_result_the_session_cannot_keep_is_staged_as_a_tool_error() {
        let nested = |depth: usize| {
            format!(
                "{{\"rows\":{}1{}}}",
                "[".repeat(depth - 1),
                "]".repeat(depth - 1)
            )
        };
        let structured = |json: String| {
            ToolResult::with_blocks(
                "callback-a".to_string(),
                vec![crate::types::ContentBlock::Structured {
                    data: serde_json::value::RawValue::from_string(json)
                        .expect("the text is taken as raw JSON"),
                }],
                false,
            )
        };
        let mut with_host_data =
            ToolResult::new("callback-a".to_string(), "answered".to_string(), false);
        with_host_data.host_metadata.insert(
            "example.protocol".to_string(),
            serde_json::json!({ "$serde_json::private::RawValue": 1, "zz": "private-notes" }),
        );

        for (case, handed) in [
            (
                "structured data with a reserved key behind another key",
                structured(
                    r#"{"path":"private-notes","$serde_json::private::RawValue":1}"#.to_string(),
                ),
            ),
            (
                "structured data nested one level past the bound",
                structured(nested(crate::MAX_JSON_NESTING + 1)),
            ),
            ("structured data nested 200 deep", structured(nested(200))),
            ("host data with a reserved key", with_host_data),
        ] {
            let mut state = SessionDeferredTurnState::default();
            assert_eq!(
                state
                    .try_stage_tool_results(vec![handed.clone()], SystemTime::UNIX_EPOCH)
                    .expect("the result is staged"),
                1,
                "{case}"
            );
            let written = serde_json::to_string(&state)
                .unwrap_or_else(|error| panic!("{case}: the staged state is written: {error}"));
            // The tool error names the namespace, as every refusal of such a
            // key does; nothing of the result itself is held: neither the
            // key's own name nor the data.
            assert!(
                !written.contains("RawValue")
                    && !written.contains("private-notes")
                    && !written.contains("[[["),
                "{case}: the staged state holds nothing of the result: {written}"
            );
            assert!(
                written.contains("was not kept"),
                "{case}: the staged result is the tool error: {written}"
            );
            let read_back: SessionDeferredTurnState = serde_json::from_str(&written)
                .unwrap_or_else(|error| panic!("{case}: the staged state reads back: {error}"));
            assert_eq!(
                serde_json::to_string(&read_back).expect("the state is written again"),
                written,
                "{case}"
            );
            assert_eq!(
                state
                    .try_stage_tool_results(vec![handed], SystemTime::UNIX_EPOCH)
                    .expect("a redelivery is taken"),
                0,
                "{case}: the same result handed again stages nothing"
            );
        }

        // A result the session keeps is staged as it was handed.
        let kept = structured(nested(crate::MAX_JSON_NESTING));
        let mut state = SessionDeferredTurnState::default();
        assert_eq!(
            state
                .try_stage_tool_results(vec![kept], SystemTime::UNIX_EPOCH)
                .expect("the result is staged"),
            1
        );
        let written = serde_json::to_string(&state).expect("the staged state is written");
        assert!(written.contains("[[["), "the kept result is staged whole");
        assert!(!written.contains("was not kept"));
    }

    #[test]
    fn persisted_round_trip_preserves_multiple_systems_anywhere_exactly() {
        let mut session = Session::new();
        session.append_system_message("first");
        session.push(Message::User(UserMessage::text("hello")));
        session.append_system_message(" second ");
        session.append_system_message("");
        session.append_system_message(" second ");
        let expected = session.messages().to_vec();
        let bytes = serde_json::to_vec(&session).expect("serialize session");
        let resumed: Session = serde_json::from_slice(&bytes).expect("deserialize session");
        assert_eq!(resumed.messages(), expected.as_slice());
        assert_eq!(resumed.messages_for_model_boundary().unwrap(), expected);
    }
    #[test]
    fn system_control_idempotency_is_explicit_and_does_not_coalesce_keyless_rows() {
        let mut session = Session::new();
        let timestamp = crate::types::message_timestamp_now();
        let first = session
            .append_system_message_idempotent(
                " exact ",
                Some("host".to_string()),
                Some("key".to_string()),
                timestamp,
            )
            .expect("first append");
        assert_eq!(first, crate::service::AppendSystemContextStatus::Applied);
        let duplicate = session
            .append_system_message_idempotent(
                " exact ",
                Some("host".to_string()),
                Some("key".to_string()),
                timestamp,
            )
            .expect("exact retry");
        assert_eq!(
            duplicate,
            crate::service::AppendSystemContextStatus::Duplicate
        );
        session
            .append_system_message_idempotent("", None, None, timestamp)
            .expect("empty keyless System");
        session
            .append_system_message_idempotent("", None, None, timestamp)
            .expect("duplicate keyless System");
        assert_eq!(
            session
                .messages()
                .iter()
                .filter(|message| matches!(message, Message::System(system) if system.content.is_empty()))
                .count(),
            2
        );
        assert!(matches!(
            session.append_system_message_idempotent(
                "different",
                Some("host".to_string()),
                Some("key".to_string()),
                timestamp,
            ),
            Err(SystemMessageAppendError::Conflict { .. })
        ));
    }
    #[test]
    fn realtime_transcript_assistant_transcript_delta_materializes_transcript_block() {
        let mut session = Session::new();

        let delta = RealtimeTranscriptEvent::AssistantTranscriptDelta {
            response_id: "resp_spoken".to_string(),
            delta_id: "evt_delta_spoken_1".to_string(),
            item_id: "item_spoken".to_string(),
            previous_item_id: None,
            content_index: 0,
            delta: "I said hi".to_string(),
        };
        assert!(
            session.append_realtime_transcript_event(delta).is_inert(),
            "delta alone is inert until turn-completed flushes"
        );

        let terminal = RealtimeTranscriptEvent::AssistantTurnCompleted {
            response_id: "resp_spoken".to_string(),
            stop_reason: StopReason::EndTurn,
            usage: test_turn_usage(Usage::default()),
        };
        let outcome = session.append_realtime_transcript_event(terminal);
        assert_eq!(outcome.materialized_messages.len(), 1);

        // T9/T10: must be a Transcript block, NOT Text.
        let messages = session.messages();
        assert_eq!(messages.len(), 1);
        match &messages[0] {
            Message::BlockAssistant(assistant) => {
                assert_eq!(assistant.blocks.len(), 1);
                match &assistant.blocks[0] {
                    AssistantBlock::Transcript { text, source, .. } => {
                        assert_eq!(text, "I said hi");
                        assert_eq!(*source, crate::types::TranscriptSource::Spoken);
                    }
                    other => unreachable!(
                        "AssistantTranscriptDelta must materialize as AssistantBlock::Transcript, got {other:?}"
                    ),
                }
            }
            other => unreachable!("expected BlockAssistant message, got {other:?}"),
        }
    }

    #[test]
    fn round4_cc4_in_flight_response_ids_lists_distinct_unmaterialized_responses() {
        // CC4 (Round-4 architectural reconciliation): the helper that
        // powers `signal_turn_interrupt`'s cross-layer fan-out must
        // return every distinct provider response_id that has at least
        // one unmaterialized assistant item, EXCLUDING already-discarded
        // responses and EXCLUDING the user role.
        let mut session = Session::new();

        // Two transcript-delta items on resp_a (different content_index
        // ranges), one on resp_b. resp_c gets a delta and is then
        // discarded explicitly via AssistantTurnInterrupted.
        for (i, response_id) in [
            ("resp_a", "resp_a"),
            ("resp_a_extra", "resp_a"),
            ("resp_b", "resp_b"),
            ("resp_c", "resp_c"),
        ]
        .iter()
        .enumerate()
        {
            let event = RealtimeTranscriptEvent::AssistantTranscriptDelta {
                response_id: response_id.1.to_string(),
                delta_id: format!("delta_{i}"),
                item_id: response_id.0.to_string(),
                previous_item_id: None,
                content_index: 0,
                delta: "x".to_string(),
            };
            let _ = session.append_realtime_transcript_event(event);
        }

        // Discard resp_c — it should not appear in the in-flight list.
        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnInterrupted {
                response_id: "resp_c".to_string(),
            },
        );

        // User-role item should never appear (CC4 only fans interrupts
        // to assistant responses).
        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "u_item".to_string(),
                previous_item_id: None,
                content_index: 0,
                text: "hi".to_string(),
            },
        );

        let in_flight = session.in_flight_realtime_assistant_response_ids();
        assert!(in_flight.contains(&"resp_a".to_string()), "{in_flight:?}");
        assert!(in_flight.contains(&"resp_b".to_string()), "{in_flight:?}");
        assert!(
            !in_flight.contains(&"resp_c".to_string()),
            "discarded response must not appear in in_flight: {in_flight:?}"
        );
        // resp_a appears exactly once even though two items reference it.
        assert_eq!(
            in_flight.iter().filter(|r| *r == "resp_a").count(),
            1,
            "distinct response_ids only: {in_flight:?}"
        );
    }

    #[test]
    fn round4_cc2_assistant_turn_completed_after_transcript_deltas_materializes_transcript() {
        // CC2 (Round-4 architectural reconciliation): once
        // `signal_turn_completed` synthesizes
        // `RealtimeTranscriptEvent::AssistantTurnCompleted`, the staging
        // materializer commits every staged transcript-delta item for
        // that response_id as `AssistantBlock::Transcript { Spoken }`.
        // This pins the production end-to-end shape the sink relies on.
        let mut session = Session::new();

        let delta = RealtimeTranscriptEvent::AssistantTranscriptDelta {
            response_id: "resp_cc2".to_string(),
            delta_id: "delta_cc2_1".to_string(),
            item_id: "item_cc2".to_string(),
            previous_item_id: None,
            content_index: 0,
            delta: "hello world".to_string(),
        };
        assert!(session.append_realtime_transcript_event(delta).is_inert());

        // Pre-completion: in-flight list reports resp_cc2.
        assert_eq!(
            session.in_flight_realtime_assistant_response_ids(),
            vec!["resp_cc2".to_string()]
        );

        let outcome = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "resp_cc2".to_string(),
                stop_reason: StopReason::EndTurn,
                usage: test_turn_usage(Usage::default()),
            },
        );
        assert_eq!(outcome.materialized_messages.len(), 1);

        // Post-completion: in-flight list is empty (item is materialized).
        assert!(
            session
                .in_flight_realtime_assistant_response_ids()
                .is_empty(),
            "materialized items must not appear in in_flight_realtime_assistant_response_ids"
        );

        let messages = session.messages();
        let assistant = messages.iter().find_map(|m| match m {
            Message::BlockAssistant(a) => Some(a),
            _ => None,
        });
        let assistant = assistant.expect("assistant block message expected");
        assert_eq!(assistant.blocks.len(), 1);
        assert!(matches!(
            &assistant.blocks[0],
            AssistantBlock::Transcript {
                source: crate::types::TranscriptSource::Spoken,
                ..
            }
        ));
    }

    #[test]
    fn realtime_transcript_assistant_text_delta_still_materializes_text_block() {
        // Counter-regression: the display-text lane must continue to
        // produce `AssistantBlock::Text` after T9/T10. Prevents an
        // accidental cross-lane flip.
        let mut session = Session::new();

        let delta = RealtimeTranscriptEvent::AssistantTextDelta {
            response_id: "resp_display".to_string(),
            delta_id: "evt_delta_display_1".to_string(),
            item_id: "item_display".to_string(),
            previous_item_id: None,
            content_index: 0,
            delta: "I wrote".to_string(),
        };
        let _ = session.append_realtime_transcript_event(delta);

        let terminal = RealtimeTranscriptEvent::AssistantTurnCompleted {
            response_id: "resp_display".to_string(),
            stop_reason: StopReason::EndTurn,
            usage: test_turn_usage(Usage::default()),
        };
        let outcome = session.append_realtime_transcript_event(terminal);
        assert_eq!(outcome.materialized_messages.len(), 1);

        let messages = session.messages();
        match &messages[0] {
            Message::BlockAssistant(assistant) => match &assistant.blocks[0] {
                AssistantBlock::Text { text, .. } => assert_eq!(text, "I wrote"),
                other => unreachable!(
                    "AssistantTextDelta must keep materializing AssistantBlock::Text, got {other:?}"
                ),
            },
            other => unreachable!("expected BlockAssistant message, got {other:?}"),
        }
    }

    #[test]
    fn round4_cc7_mixed_response_persists_text_and_transcript_in_order() {
        // CC7 (Round-4 adversarial-verifier follow-up): a single mixed-modality
        // realtime response that emits BOTH display-text deltas
        // (`AssistantTextDelta`) AND spoken-transcript deltas
        // (`AssistantTranscriptDelta`) under the same response_id must
        // materialize as ONE `Message::BlockAssistant` whose `blocks` field
        // contains exactly two ordered entries:
        //   1. AssistantBlock::Text       (display-text lane)
        //   2. AssistantBlock::Transcript { source: Spoken } (spoken lane)
        // Pre-fix the materializer emitted one Message::BlockAssistant per
        // staged item, splitting the mixed response into two messages.
        //
        // This test drives the production materializer end-to-end: deltas
        // stage in `SessionRealtimeTranscriptState`; `AssistantTurnCompleted`
        // triggers the materializer; canonical history is the assertion
        // surface — exactly the same code path that
        // `SessionServiceProjectionSink::signal_turn_completed` invokes via
        // `runtime.append_realtime_transcript_event` in production.
        let mut session = Session::new();

        // Provider-arrival order: display first, then spoken.
        let display_a = RealtimeTranscriptEvent::AssistantTextDelta {
            response_id: "resp_mixed_1".to_string(),
            delta_id: "delta_disp_1".to_string(),
            item_id: "item_display".to_string(),
            previous_item_id: None,
            content_index: 0,
            delta: "Here's the report:".to_string(),
        };
        assert!(
            session
                .append_realtime_transcript_event(display_a)
                .is_inert()
        );

        let display_b = RealtimeTranscriptEvent::AssistantTextDelta {
            response_id: "resp_mixed_1".to_string(),
            delta_id: "delta_disp_2".to_string(),
            item_id: "item_display".to_string(),
            previous_item_id: None,
            content_index: 0,
            delta: " (still writing)".to_string(),
        };
        assert!(
            session
                .append_realtime_transcript_event(display_b)
                .is_inert()
        );

        // Spoken items chain after the display item to mirror provider
        // arrival semantics — `previous_item_id` carries arrival ordering
        // that the materializer must preserve as block ordering inside the
        // single emitted message.
        let spoken_a = RealtimeTranscriptEvent::AssistantTranscriptDelta {
            response_id: "resp_mixed_1".to_string(),
            delta_id: "delta_spoken_1".to_string(),
            item_id: "item_spoken".to_string(),
            previous_item_id: Some("item_display".to_string()),
            content_index: 0,
            delta: "I'm reading the report aloud:".to_string(),
        };
        assert!(
            session
                .append_realtime_transcript_event(spoken_a)
                .is_inert()
        );

        let spoken_b = RealtimeTranscriptEvent::AssistantTranscriptDelta {
            response_id: "resp_mixed_1".to_string(),
            delta_id: "delta_spoken_2".to_string(),
            item_id: "item_spoken".to_string(),
            previous_item_id: Some("item_display".to_string()),
            content_index: 0,
            delta: " sentence two.".to_string(),
        };
        assert!(
            session
                .append_realtime_transcript_event(spoken_b)
                .is_inert()
        );

        // TurnCompleted triggers the materializer to flush all staged items
        // for this response_id into ONE BlockAssistant message.
        let outcome = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "resp_mixed_1".to_string(),
                stop_reason: StopReason::EndTurn,
                usage: test_turn_usage(Usage {
                    input_tokens: 11,
                    output_tokens: 22,
                    ..Usage::default()
                }),
            },
        );
        // Materializer reports two staged items got materialized.
        assert_eq!(outcome.materialized_messages.len(), 2);

        // Canonical history MUST contain exactly ONE BlockAssistant message
        // (the CC7 fix: mixed lanes interleave into one message, not two).
        let messages = session.messages();
        let assistants: Vec<&BlockAssistantMessage> = messages
            .iter()
            .filter_map(|m| match m {
                Message::BlockAssistant(a) => Some(a),
                _ => None,
            })
            .collect();
        assert_eq!(
            assistants.len(),
            1,
            "mixed display+spoken response under one response_id must produce exactly ONE BlockAssistant message, got: {assistants:?}"
        );
        let assistant = assistants[0];
        assert_eq!(
            assistant.blocks.len(),
            2,
            "mixed response message must carry both blocks: {:?}",
            assistant.blocks
        );

        // Block 0: display-text (concatenated deltas).
        match &assistant.blocks[0] {
            AssistantBlock::Text { text, .. } => {
                assert_eq!(text, "Here's the report: (still writing)");
            }
            other => unreachable!(
                "first block must be AssistantBlock::Text (display lane), got {other:?}"
            ),
        }
        // Block 1: spoken transcript (concatenated deltas), tagged Spoken.
        match &assistant.blocks[1] {
            AssistantBlock::Transcript { text, source, .. } => {
                assert_eq!(text, "I'm reading the report aloud: sentence two.");
                assert_eq!(*source, crate::types::TranscriptSource::Spoken);
            }
            other => unreachable!(
                "second block must be AssistantBlock::Transcript {{ source: Spoken }}, got {other:?}"
            ),
        }

        // Usage was recorded once for the turn.
        assert_eq!(session.usage.input_tokens, 11);
        assert_eq!(session.usage.output_tokens, 22);
    }

    /// The text of every assistant block the session committed, in order.
    fn committed_assistant_texts(session: &Session) -> Vec<String> {
        session
            .messages()
            .iter()
            .filter_map(|message| match message {
                Message::BlockAssistant(assistant) => Some(assistant),
                _ => None,
            })
            .flat_map(|assistant| assistant.blocks.iter())
            .filter_map(|block| match block {
                AssistantBlock::Text { text, .. } | AssistantBlock::Transcript { text, .. } => {
                    Some(text.clone())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn failed_realtime_turn_discards_every_lane_and_records_no_completion() {
        // #1883: a failed response commits nothing it staged, display or
        // spoken; it leaves the in-flight set, so a later barge-in cannot
        // target it; a completion that follows cannot resurrect it; and the
        // next response commits normally.
        let mut session = Session::new();
        let _ =
            session.append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTextDelta {
                response_id: "resp_failed".to_string(),
                delta_id: "delta_failed_display".to_string(),
                item_id: "item_failed_display".to_string(),
                previous_item_id: None,
                content_index: 0,
                delta: "partial display text".to_string(),
            });
        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTranscriptDelta {
                response_id: "resp_failed".to_string(),
                delta_id: "delta_failed_spoken".to_string(),
                item_id: "item_failed_spoken".to_string(),
                previous_item_id: Some("item_failed_display".to_string()),
                content_index: 0,
                delta: "partial speech".to_string(),
            },
        );
        assert_eq!(
            session.in_flight_realtime_assistant_response_ids(),
            vec!["resp_failed".to_string()]
        );

        let failed = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnFailed {
                response_id: "resp_failed".to_string(),
            },
        );
        assert!(
            failed.materialized_messages.is_empty(),
            "a failed response commits nothing: {failed:?}"
        );
        assert!(
            session
                .in_flight_realtime_assistant_response_ids()
                .is_empty(),
            "a failed response is no longer in flight"
        );
        let late = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "resp_failed".to_string(),
                stop_reason: StopReason::EndTurn,
                usage: test_turn_usage(Usage::default()),
            },
        );
        assert!(
            late.materialized_messages.is_empty(),
            "a completion after the failure cannot resurrect it: {late:?}"
        );

        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTranscriptDelta {
                response_id: "resp_next".to_string(),
                delta_id: "delta_next".to_string(),
                item_id: "item_next".to_string(),
                previous_item_id: None,
                content_index: 0,
                delta: "next answer".to_string(),
            },
        );
        let next = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "resp_next".to_string(),
                stop_reason: StopReason::EndTurn,
                usage: test_turn_usage(Usage::default()),
            },
        );
        assert_eq!(next.materialized_messages.len(), 1, "{next:?}");
        assert_eq!(
            committed_assistant_texts(&session),
            vec!["next answer".to_string()],
            "only the next response is committed"
        );
    }

    #[test]
    fn round5_r55_mixed_response_barge_in_preserves_display_drops_spoken() {
        // R5-5 (Round-5 contract update): barge-in MUST filter staged items
        // by lane — `Spoken` is invalidated (the user spoke over the audio
        // they were hearing) but `Display` survives as committed history
        // (sideband display text from the same response is not "spoken
        // over"). Round-4's `round4_cc7_mixed_response_barge_in_discards_*`
        // pinned the wrong invariant; this test replaces it.
        //
        // Architectural decision: `AssistantTurnInterrupted` is terminal for
        // the response on the realtime-staging path — any later
        // `AssistantTurnCompleted { stop_reason: Cancelled }` short-circuits
        // via the `discarded_assistant_response_ids` guard. So the
        // Interrupted handler must seed a synthetic
        // `assistant_completions` entry (`StopReason::Cancelled`,
        // `Usage::default()`) so retained Display items materialize
        // immediately rather than stranding forever.
        let mut session = Session::new();

        let display = RealtimeTranscriptEvent::AssistantTextDelta {
            response_id: "resp_mixed_2".to_string(),
            delta_id: "delta_disp_1".to_string(),
            item_id: "item_display_2".to_string(),
            previous_item_id: None,
            content_index: 0,
            delta: "Working on the report...".to_string(),
        };
        let _ = session.append_realtime_transcript_event(display);

        let spoken = RealtimeTranscriptEvent::AssistantTranscriptDelta {
            response_id: "resp_mixed_2".to_string(),
            delta_id: "delta_spoken_1".to_string(),
            item_id: "item_spoken_2".to_string(),
            previous_item_id: Some("item_display_2".to_string()),
            content_index: 0,
            delta: "I'm reading the report".to_string(),
        };
        let _ = session.append_realtime_transcript_event(spoken);

        // Barge-in arrives BEFORE TurnCompleted. The Display item with
        // staged content materializes immediately under the synthetic
        // Cancelled completion.
        let outcome = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnInterrupted {
                response_id: "resp_mixed_2".to_string(),
            },
        );
        assert_eq!(
            outcome.materialized_messages.len(),
            1,
            "Display lane item must materialize on Interrupted: {outcome:?}"
        );

        // A late `AssistantTurnCompleted` (the provider's response.done
        // emitted after cancel) must be a no-op: the Display item is
        // already materialized; the Spoken item was dropped at Interrupted.
        let late_completion = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "resp_mixed_2".to_string(),
                stop_reason: StopReason::Cancelled,
                usage: test_turn_usage(Usage::default()),
            },
        );
        assert_eq!(
            late_completion.materialized_messages.len(),
            0,
            "post-barge-in TurnCompleted must not resurrect anything"
        );

        // Canonical history: exactly one BlockAssistant carrying the
        // Display text (no Transcript block — Spoken was dropped).
        let messages = session.messages();
        let assistants: Vec<&BlockAssistantMessage> = messages
            .iter()
            .filter_map(|m| match m {
                Message::BlockAssistant(a) => Some(a),
                _ => None,
            })
            .collect();
        assert_eq!(
            assistants.len(),
            1,
            "barge-in must commit exactly one BlockAssistant containing the Display lane: {assistants:?}"
        );
        let assistant = assistants[0];
        assert_eq!(assistant.blocks.len(), 1, "blocks: {:?}", assistant.blocks);
        match &assistant.blocks[0] {
            AssistantBlock::Text { text, .. } => {
                assert_eq!(text, "Working on the report...");
            }
            other => {
                unreachable!("Display lane must materialize as AssistantBlock::Text, got {other:?}")
            }
        }
        // No Transcript block — Spoken lane was dropped.
        assert!(
            !assistant
                .blocks
                .iter()
                .any(|b| matches!(b, AssistantBlock::Transcript { .. })),
            "Spoken lane must be dropped on barge-in"
        );

        // The in-flight tracker reports the response as no longer in flight
        // (the Display item is materialized; the Spoken item is skipped).
        assert!(
            !session
                .in_flight_realtime_assistant_response_ids()
                .contains(&"resp_mixed_2".to_string()),
            "barged-in response must not appear in in_flight_realtime_assistant_response_ids"
        );
    }

    #[test]
    fn round5_r55_barge_in_preserves_display_lane_drops_spoken() {
        // R5-5 unit test: pin the lane-filter behavior at the staged-item
        // level (no chained predecessor). One Display item, one Spoken item,
        // both unchained, both staged before Interrupted.
        let mut session = Session::new();

        let _ =
            session.append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTextDelta {
                response_id: "resp_a".to_string(),
                delta_id: "delta_d_1".to_string(),
                item_id: "item_display".to_string(),
                previous_item_id: None,
                content_index: 0,
                delta: "display-text".to_string(),
            });
        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTranscriptDelta {
                response_id: "resp_a".to_string(),
                delta_id: "delta_s_1".to_string(),
                item_id: "item_spoken".to_string(),
                previous_item_id: None,
                content_index: 0,
                delta: "spoken-transcript".to_string(),
            },
        );

        let outcome = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnInterrupted {
                response_id: "resp_a".to_string(),
            },
        );
        // Display materializes, Spoken does not.
        assert_eq!(outcome.materialized_messages.len(), 1);

        let messages = session.messages();
        let assistants: Vec<&BlockAssistantMessage> = messages
            .iter()
            .filter_map(|m| match m {
                Message::BlockAssistant(a) => Some(a),
                _ => None,
            })
            .collect();
        assert_eq!(assistants.len(), 1);
        // Single Text block (the Display lane) — no Transcript.
        assert_eq!(assistants[0].blocks.len(), 1);
        match &assistants[0].blocks[0] {
            AssistantBlock::Text { text, .. } => assert_eq!(text, "display-text"),
            other => unreachable!("expected Text, got {other:?}"),
        }
    }

    #[test]
    fn round5_r55_barge_in_finalizes_retained_display_into_committed_block() {
        // R5-5: the architectural decision — Interrupted is terminal for the
        // response. Display lane must commit at Interrupted time, not wait
        // on a hypothetical AssistantTurnCompleted that may never arrive
        // (or arrives Cancelled and short-circuits).
        let mut session = Session::new();

        let _ =
            session.append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTextDelta {
                response_id: "resp_a".to_string(),
                delta_id: "delta_d_1".to_string(),
                item_id: "item_display".to_string(),
                previous_item_id: None,
                content_index: 0,
                delta: "committed-display-text".to_string(),
            });

        // Pre-condition: nothing committed yet.
        assert!(session.messages().is_empty());

        let outcome = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnInterrupted {
                response_id: "resp_a".to_string(),
            },
        );
        assert_eq!(
            outcome.materialized_messages.len(),
            1,
            "Interrupted must finalize retained Display lane immediately"
        );

        // Post-condition: BlockAssistant in canonical history, no Transcript.
        let messages = session.messages();
        assert_eq!(messages.len(), 1);
        match &messages[0] {
            Message::BlockAssistant(assistant) => {
                assert_eq!(assistant.blocks.len(), 1);
                match &assistant.blocks[0] {
                    AssistantBlock::Text { text, .. } => {
                        assert_eq!(text, "committed-display-text");
                    }
                    other => unreachable!("expected Text, got {other:?}"),
                }
            }
            other => unreachable!("expected BlockAssistant, got {other:?}"),
        }
    }

    #[test]
    fn model_boundary_prefix_and_prefix_revision_follow_the_full_projection() {
        let mut session = Session::new();
        session.append_system_message("background instructions");
        session.push(Message::User(crate::types::UserMessage::text("first")));
        session.push(Message::User(crate::types::UserMessage::text("second")));
        let count = session.messages().len();
        assert_eq!(
            session.messages_for_model_boundary_prefix(count).unwrap(),
            session.messages_for_model_boundary().unwrap()
        );
        assert_eq!(
            session.messages_for_model_boundary_prefix(2).unwrap(),
            session.fork_at(2).messages_for_model_boundary().unwrap()
        );
        assert!(
            session
                .messages_for_model_boundary_prefix(count + 1)
                .is_err()
        );
        assert_eq!(
            session.canonical_context_prefix_revision(count).unwrap(),
            session.canonical_context_revision().unwrap()
        );
        assert_eq!(
            session
                .canonical_context_prefix_revision(2)
                .unwrap()
                .as_str(),
            transcript_messages_digest(&session.messages()[..2]).unwrap()
        );
        assert_ne!(
            session.canonical_context_prefix_revision(2).unwrap(),
            session.canonical_context_revision().unwrap()
        );
        assert!(
            session
                .canonical_context_prefix_revision(count + 1)
                .is_err()
        );
    }

    #[test]
    fn host_metadata_persists_with_results_but_never_enters_model_projection() {
        let mut session = Session::new();
        session.push(Message::BlockAssistant(BlockAssistantMessage::new(
            vec![AssistantBlock::ToolUse {
                id: "app-call".into(),
                name: "example".into(),
                args: serde_json::value::to_raw_value(&serde_json::json!({"query": "visible"}))
                    .unwrap(),
                meta: None,
            }],
            StopReason::ToolUse,
        )));
        let mut result = ToolResult::new("app-call".into(), "Visible tool content".into(), false);
        result.host_metadata.insert("example.test/app".into(), serde_json::json!({
            "private": "HOST_ONLY_SECRET", "original": {"content": ["raw"], "_meta": {"detail": 7}}
        }));
        session.push(Message::tool_results(vec![result.clone()]));
        let persisted = session.to_persisted_bytes().unwrap();
        let restored = Session::from_persisted_bytes(&persisted).unwrap();
        assert_eq!(restored.messages(), session.messages());
        let Message::ToolResults { results, .. } = &restored.messages()[1] else {
            panic!("expected persisted result row");
        };
        assert_eq!(results[0], result);
        let projected = restored.messages_for_model_boundary().unwrap();
        let Message::ToolResults { results, .. } = &projected[1] else {
            panic!("expected model result row");
        };
        assert!(results[0].host_metadata.is_empty());
        assert_eq!(results[0].tool_use_id, "app-call");
        assert_eq!(results[0].text_content(), "Visible tool content");
        assert!(
            !serde_json::to_string(&projected)
                .unwrap()
                .contains("HOST_ONLY_SECRET")
        );
        assert_eq!(
            restored.messages_for_model_boundary_prefix(2).unwrap(),
            projected
        );
        assert_eq!(
            restored.messages(),
            session.messages(),
            "model projection must not erase durable host data"
        );
    }

    #[test]
    fn round5_r56_truncation_promotes_default_lane_item_to_spoken() {
        // R5-6: when truncation is the first content-bearing event for an
        // item (no prior delta), the staged item's lane MUST be promoted to
        // Spoken so the materializer commits as `AssistantBlock::Transcript`.
        // Without the explicit promotion, the lane stays `Display` (the
        // default) and the playback-path audio transcript persists as
        // `AssistantBlock::Text`.
        let mut session = Session::new();

        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTranscriptTruncated {
                response_id: "resp_a".to_string(),
                item_id: "item_a".to_string(),
                content_index: 0,
                text: "reported playback prefix".to_string(),
            },
        );

        let outcome = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "resp_a".to_string(),
                stop_reason: StopReason::EndTurn,
                usage: test_turn_usage(Usage::default()),
            },
        );
        assert_eq!(outcome.materialized_messages.len(), 1);

        assert_eq!(session.messages().len(), 1);
        match &session.messages()[0] {
            Message::BlockAssistant(assistant) => {
                assert_eq!(assistant.blocks.len(), 1);
                match &assistant.blocks[0] {
                    AssistantBlock::Transcript { text, source, .. } => {
                        assert_eq!(text, "reported playback prefix");
                        assert_eq!(*source, crate::types::TranscriptSource::Spoken);
                    }
                    other => unreachable!(
                        "truncation-only path must materialize as AssistantBlock::Transcript, got {other:?}"
                    ),
                }
            }
            other => unreachable!("expected BlockAssistant, got {other:?}"),
        }
    }

    #[test]
    fn round5_r56_truncation_after_display_delta_is_no_op_keeping_display_content() {
        // R5-6 edge case: a Display delta arrived first and staged Display
        // content; a truncation event arrives for the SAME item id
        // (provider bug — truncation only applies to spoken/audio output).
        // Contract: the staged Display content must NOT be clobbered by
        // the truncation text. `promote_item_lane` keeps the existing
        // Display lane and emits a `tracing::warn!`; the truncation arm
        // sees the lane stayed Display and skips the segment-write.
        let mut session = Session::new();

        let _ =
            session.append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTextDelta {
                response_id: "resp_a".to_string(),
                delta_id: "delta_d_1".to_string(),
                item_id: "item_a".to_string(),
                previous_item_id: None,
                content_index: 0,
                delta: "display-text-from-delta".to_string(),
            });

        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTranscriptTruncated {
                response_id: "resp_a".to_string(),
                item_id: "item_a".to_string(),
                content_index: 0,
                text: "spoken-truncation-text".to_string(),
            },
        );

        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "resp_a".to_string(),
                stop_reason: StopReason::EndTurn,
                usage: test_turn_usage(Usage::default()),
            },
        );

        // Display content survives unchanged — the truncation text was
        // refused. Materializes as `AssistantBlock::Text` (Display lane).
        assert_eq!(session.messages().len(), 1);
        match &session.messages()[0] {
            Message::BlockAssistant(assistant) => {
                assert_eq!(assistant.blocks.len(), 1);
                match &assistant.blocks[0] {
                    AssistantBlock::Text { text, .. } => {
                        assert_eq!(text, "display-text-from-delta");
                    }
                    other => unreachable!(
                        "Display content must survive misrouted truncation, got {other:?}"
                    ),
                }
            }
            other => unreachable!("expected BlockAssistant, got {other:?}"),
        }
    }

    /// R5-6 sibling: a Spoken-classified item (transcript-truncation
    /// arrived first and locked the lane to Spoken) must reject a later
    /// `AssistantTextDelta` rather than silently appending the Display
    /// text into the Spoken-locked content_segment. Pre-fix the delta
    /// arm called `promote_item_lane` and unconditionally pushed the
    /// delta — clobbering the lane invariant. Post-fix the delta is
    /// dropped (warn fires) and the Spoken-truncation text survives.
    #[test]
    fn round5_r56_sibling_display_delta_skipped_on_spoken_item() {
        let mut session = Session::new();

        // Truncation arrives first and locks the item to the Spoken lane.
        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTranscriptTruncated {
                response_id: "resp_a".to_string(),
                item_id: "item_a".to_string(),
                content_index: 0,
                text: "reported playback prefix".to_string(),
            },
        );

        // A Display delta arrives later for the SAME item id (provider
        // lane-classification bug). It MUST be dropped.
        let _ =
            session.append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTextDelta {
                response_id: "resp_a".to_string(),
                delta_id: "delta_d_1".to_string(),
                item_id: "item_a".to_string(),
                previous_item_id: None,
                content_index: 0,
                delta: "should-not-appear".to_string(),
            });

        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "resp_a".to_string(),
                stop_reason: StopReason::EndTurn,
                usage: test_turn_usage(Usage::default()),
            },
        );

        // The Spoken-truncation text survives intact; no Display text
        // leaked into the Spoken lane content.
        assert_eq!(session.messages().len(), 1);
        match &session.messages()[0] {
            Message::BlockAssistant(assistant) => {
                assert_eq!(assistant.blocks.len(), 1);
                match &assistant.blocks[0] {
                    AssistantBlock::Transcript { text, source, .. } => {
                        assert_eq!(text, "reported playback prefix");
                        assert_eq!(*source, crate::types::TranscriptSource::Spoken);
                    }
                    other => unreachable!(
                        "Spoken-locked item must materialize as Transcript, got {other:?}"
                    ),
                }
            }
            other => unreachable!("expected BlockAssistant, got {other:?}"),
        }
    }

    /// R5-6 sibling: a Display-classified item (a Display delta arrived
    /// first and locked the lane to Display) must reject a later
    /// `AssistantTranscriptDelta` rather than appending the Spoken text
    /// into the Display-locked content_segment. Pre-fix the transcript
    /// delta arm called `promote_item_lane` and unconditionally pushed —
    /// silently mixing a Spoken stream into a Display block.
    #[test]
    fn round5_r56_sibling_spoken_delta_skipped_on_display_item() {
        let mut session = Session::new();

        // Display delta arrives first and locks the item to the Display lane.
        let _ =
            session.append_realtime_transcript_event(RealtimeTranscriptEvent::AssistantTextDelta {
                response_id: "resp_a".to_string(),
                delta_id: "delta_d_1".to_string(),
                item_id: "item_a".to_string(),
                previous_item_id: None,
                content_index: 0,
                delta: "display-locked-text".to_string(),
            });

        // A spoken-transcript delta arrives later for the SAME item id
        // (provider lane-classification bug). It MUST be dropped.
        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTranscriptDelta {
                response_id: "resp_a".to_string(),
                delta_id: "delta_s_1".to_string(),
                item_id: "item_a".to_string(),
                previous_item_id: None,
                content_index: 0,
                delta: "should-not-appear".to_string(),
            },
        );

        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "resp_a".to_string(),
                stop_reason: StopReason::EndTurn,
                usage: test_turn_usage(Usage::default()),
            },
        );

        // The Display text survives intact; no Spoken text leaked in.
        assert_eq!(session.messages().len(), 1);
        match &session.messages()[0] {
            Message::BlockAssistant(assistant) => {
                assert_eq!(assistant.blocks.len(), 1);
                match &assistant.blocks[0] {
                    AssistantBlock::Text { text, .. } => {
                        assert_eq!(text, "display-locked-text");
                    }
                    other => {
                        unreachable!("Display-locked item must materialize as Text, got {other:?}")
                    }
                }
            }
            other => unreachable!("expected BlockAssistant, got {other:?}"),
        }
    }

    /// R5-7: a late `AssistantTranscriptFinalText` arriving AFTER
    /// `AssistantTurnCompleted` already materialized the item must NOT
    /// mutate `content_segments` and must NOT rewrite the canonical
    /// `Message::BlockAssistant` (append-only history is a stronger
    /// invariant than typed text repair). The committed message keeps
    /// the delta-accumulated text; the late final is dropped with a
    /// warn; the materializer outcome is inert (no new messages).
    #[test]
    fn round5_r57_late_final_text_after_turn_completed_warns_and_skips() {
        let mut session = Session::new();

        // Delta accumulates partial text on the Spoken lane.
        let _ = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTranscriptDelta {
                response_id: "resp_a".to_string(),
                delta_id: "delta_s_1".to_string(),
                item_id: "item_a".to_string(),
                previous_item_id: None,
                content_index: 0,
                delta: "delta-accumulated".to_string(),
            },
        );

        // TurnCompleted materializes the item with the delta-accumulated text.
        let commit_outcome = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "resp_a".to_string(),
                stop_reason: StopReason::EndTurn,
                usage: test_turn_usage(Usage::default()),
            },
        );
        assert_eq!(commit_outcome.materialized_messages.len(), 1);

        // Late FinalText arrives — provider-side ordering bug. It MUST
        // be dropped: no canonical message rewrite, no segment mutation,
        // outcome is inert.
        let late_outcome = session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::AssistantTranscriptFinalText {
                response_id: "resp_a".to_string(),
                item_id: "item_a".to_string(),
                content_index: 0,
                text: "authoritative-final-that-must-not-land".to_string(),
            },
        );
        assert!(
            late_outcome.is_inert(),
            "late FinalText after materialization must produce inert outcome"
        );

        // Canonical history: still one message with the original
        // delta-accumulated text — NOT the authoritative final.
        assert_eq!(session.messages().len(), 1);
        match &session.messages()[0] {
            Message::BlockAssistant(assistant) => {
                assert_eq!(assistant.blocks.len(), 1);
                match &assistant.blocks[0] {
                    AssistantBlock::Transcript { text, .. } => {
                        assert_eq!(
                            text, "delta-accumulated",
                            "canonical message must preserve delta-accumulated text; \
                             append-only history forbids late FinalText repair"
                        );
                    }
                    other => unreachable!("expected Transcript, got {other:?}"),
                }
            }
            other => unreachable!("expected BlockAssistant, got {other:?}"),
        }
    }

    fn metadata_seam_session_metadata() -> SessionMetadata {
        SessionMetadata {
            model_fallback: None,
            schema_version: SESSION_METADATA_SCHEMA_VERSION,
            model: "test-model".to_string(),
            max_tokens: 1024,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            self_hosted_server_id: None,
            provider_params: None,
            tooling: SessionTooling::default(),
            keep_alive: false,
            comms_name: Some("team/reviewer/alice".to_string()),
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: Some(crate::MobMemberBinding {
                mob_id: "team".to_string(),
                role: "reviewer".to_string(),
                member: "alice".to_string(),
            }),
        }
    }

    fn session_with_recorded_restrictions(
        launch: Option<crate::ops::SpawnToolAccessPolicy>,
        visibility: Option<SessionToolVisibilityState>,
    ) -> Session {
        let mut session = Session::new();
        let mut metadata = metadata_seam_session_metadata();
        metadata.tooling.spawn_tool_access_policy = launch;
        session.set_session_metadata(metadata).expect("metadata");
        if let Some(state) = visibility {
            session
                .set_tool_visibility_state(
                    AuthorizedSessionToolVisibilityState::from_generated_authority(state),
                )
                .expect("visibility");
        }
        session
    }

    /// A committed session states the auth binding its credentials resolve
    /// through beside its restrictions, so a successor can keep it.
    #[test]
    fn predecessor_restrictions_carry_the_recorded_auth_binding() {
        let recorded = crate::AuthBindingRef {
            realm: crate::RealmId::parse("tenant_a").unwrap(),
            binding: crate::BindingId::parse("scoped").unwrap(),
            profile: None,
            origin: crate::BindingOrigin::Configured,
        };
        let mut session = session_with_recorded_restrictions(
            Some(crate::ops::SpawnToolAccessPolicy::from_launch(None)),
            Some(SessionToolVisibilityState::default()),
        );
        let mut metadata = session
            .try_session_metadata()
            .expect("metadata decodes")
            .expect("metadata present");
        metadata.auth_binding = Some(recorded.clone());
        session.set_session_metadata(metadata).expect("metadata");
        let restrictions = PredecessorToolRestrictions::from_committed_session(&session)
            .expect("the session states its restrictions");
        assert_eq!(restrictions.auth_binding(), Some(&recorded));
        let recorded_provider = session
            .try_session_metadata()
            .expect("metadata decodes")
            .expect("metadata present")
            .provider;
        assert_eq!(
            restrictions.auth_binding_for_provider(recorded_provider),
            Some(&recorded),
            "a successor on the recorded provider keeps the binding"
        );
        let other_provider = if recorded_provider == crate::Provider::OpenAI {
            crate::Provider::Anthropic
        } else {
            crate::Provider::OpenAI
        };
        assert_eq!(
            restrictions.auth_binding_for_provider(other_provider),
            None,
            "a successor on another provider selects its own binding"
        );
        assert_eq!(restrictions.launch_policy(), None);
        assert!(restrictions.inherited_visibility().is_none());
    }

    fn shell_deny() -> crate::ops::ToolAccessPolicy {
        crate::ops::ToolAccessPolicy::DenyList(["shell"].into_iter().collect())
    }

    fn kept_ceiling_state() -> SessionToolVisibilityState {
        SessionToolVisibilityState {
            inherited_base_filter: ToolFilter::Allow(["kept".to_string()].into_iter().collect()),
            filter_witnesses: [(
                ToolName::from("kept"),
                ToolVisibilityWitness {
                    last_seen_provenance: Some(crate::types::ToolProvenance {
                        kind: crate::types::ToolSourceKind::Callback,
                        source_id: "kept".into(),
                        artifact: None,
                    }),
                },
            )]
            .into_iter()
            .collect(),
            ..Default::default()
        }
    }

    /// A resumed session's recorded restrictions survive a build request
    /// that names none of its own; a fresh default request is known
    /// unrestricted.
    #[test]
    fn a_resumed_build_keeps_its_recorded_restrictions_without_fresh_overrides() {
        let resumed = session_with_recorded_restrictions(
            Some(crate::ops::SpawnToolAccessPolicy::from_launch(Some(
                shell_deny(),
            ))),
            Some(kept_ceiling_state()),
        );
        let build = crate::service::SessionBuildOptions {
            resume_session: Some(resumed),
            ..Default::default()
        };
        let restrictions = PredecessorToolRestrictions::from_build_request(Some(&build))
            .expect("recorded restrictions");
        assert_eq!(restrictions.launch_policy(), Some(shell_deny()));
        assert_eq!(
            restrictions
                .inherited_visibility()
                .map(|authority| authority.filter().clone()),
            Some(kept_ceiling_state().inherited_base_filter)
        );

        let fresh = PredecessorToolRestrictions::from_build_request(Some(
            &crate::service::SessionBuildOptions::default(),
        ))
        .expect("fresh default");
        assert_eq!(fresh.launch_policy(), None);
        assert!(fresh.inherited_visibility().is_none());

        // A minted session's pre-assigned carrier records nothing: its
        // restrictions are exactly the request's, even when the carrier
        // happens to hold metadata.
        let minted = crate::service::SessionBuildOptions {
            resume_session: Some(session_with_recorded_restrictions(
                Some(crate::ops::SpawnToolAccessPolicy::from_launch(Some(
                    shell_deny(),
                ))),
                Some(kept_ceiling_state()),
            )),
            resume_session_intent: crate::service::SessionBuildIntent::Mint,
            ..Default::default()
        };
        let minted = PredecessorToolRestrictions::from_build_request(Some(&minted))
            .expect("a minted request");
        assert_eq!(minted.launch_policy(), None);
        assert!(minted.inherited_visibility().is_none());
        let bare_carrier = crate::service::SessionBuildOptions {
            resume_session: Some(Session::new()),
            resume_session_intent: crate::service::SessionBuildIntent::Mint,
            tool_access_policy: Some(shell_deny()),
            ..Default::default()
        };
        assert_eq!(
            PredecessorToolRestrictions::from_build_request(Some(&bare_carrier))
                .expect("a minted carrier")
                .launch_policy(),
            Some(shell_deny())
        );
    }

    /// A broader successor ceiling never widens the predecessor's.
    #[test]
    fn a_broader_successor_ceiling_keeps_the_predecessor_ceiling() {
        let predecessor = PredecessorToolRestrictions::from_committed_session(
            &session_with_recorded_restrictions(
                Some(crate::ops::SpawnToolAccessPolicy::from_launch(None)),
                Some(kept_ceiling_state()),
            ),
        )
        .expect("recorded");
        let state = kept_ceiling_state();
        let mut witnesses = state.filter_witnesses.clone();
        witnesses.insert(
            ToolName::from("extra"),
            ToolVisibilityWitness {
                last_seen_provenance: Some(crate::types::ToolProvenance {
                    kind: crate::types::ToolSourceKind::Callback,
                    source_id: "extra".into(),
                    artifact: None,
                }),
            },
        );
        let broader = InheritedToolVisibilityAuthority::from_generated_composition_authority(
            ToolFilter::Allow(
                ["kept".to_string(), "extra".to_string()]
                    .into_iter()
                    .collect(),
            ),
            witnesses,
        );
        let kept = predecessor
            .inherited_visibility()
            .expect("a ceiling")
            .narrowed_with(&broader)
            .expect("no identity conflict");
        assert_eq!(kept.filter(), &state.inherited_base_filter);
        assert_eq!(kept.witnesses(), &state.filter_witnesses);
    }

    #[test]
    fn mixed_inherited_filters_resolve_conflicts_by_the_incoming_filter() {
        let names = crate::types::ToolNameSet::from_iter(["kept".to_owned()]);
        let handoff = |filter, provenance| {
            InheritedToolVisibilityAuthority::from_generated_composition_authority(
                filter,
                BTreeMap::from([(
                    ToolName::from("kept"),
                    ToolVisibilityWitness {
                        last_seen_provenance: Some(provenance),
                    },
                )]),
            )
        };
        let old =
            crate::types::ToolProvenance::new(crate::types::ToolSourceKind::Callback, "first");
        let other =
            crate::types::ToolProvenance::new(crate::types::ToolSourceKind::Callback, "second");
        let allow = handoff(ToolFilter::Allow(names.clone()), old.clone());
        let deny = handoff(ToolFilter::Deny(names.clone()), other);
        assert_eq!(
            allow.narrowed_with(&deny),
            Err(InheritedVisibilityConflict {
                names: vec![ToolName::from("kept")],
            })
        );
        let result = deny
            .narrowed_with(&allow)
            .expect("an incoming allow-list can drop the name");
        assert_eq!(result.filter(), &ToolFilter::Allow(Default::default()));
        assert!(result.witnesses().is_empty());

        let attributed =
            old.with_artifact(crate::types::ToolArtifactRef::new("package", "v2").unwrap());
        let reattributed = handoff(ToolFilter::Allow(names), attributed);
        assert_eq!(
            allow.narrowed_with(&reattributed).unwrap(),
            allow,
            "attribution changes neither the tool's source nor its retained witness"
        );
    }

    /// The metadata-only read states exactly what the committed body states:
    /// the same evidence, and the same refusal when evidence is missing or
    /// malformed.
    #[test]
    fn restrictions_read_from_the_metadata_map_match_the_committed_body() {
        let mut bound = session_with_recorded_restrictions(
            Some(crate::ops::SpawnToolAccessPolicy::from_launch(Some(
                shell_deny(),
            ))),
            Some(kept_ceiling_state()),
        );
        let mut metadata = bound
            .try_session_metadata()
            .expect("metadata decodes")
            .expect("metadata present");
        metadata.auth_binding = Some(crate::AuthBindingRef {
            realm: crate::RealmId::parse("tenant_a").unwrap(),
            binding: crate::BindingId::parse("scoped").unwrap(),
            profile: None,
            origin: crate::BindingOrigin::Configured,
        });
        bound.set_session_metadata(metadata).expect("metadata");
        let mut malformed = session_with_recorded_restrictions(
            Some(crate::ops::SpawnToolAccessPolicy::from_launch(None)),
            Some(SessionToolVisibilityState::default()),
        );
        malformed.set_metadata_unchecked(
            SESSION_TOOL_VISIBILITY_STATE_KEY,
            serde_json::json!("not a tool visibility record"),
        );
        let unwitnessed = SessionToolVisibilityState {
            inherited_base_filter: ToolFilter::Deny(["lost".to_string()].into_iter().collect()),
            ..Default::default()
        };
        let sessions = [
            bound,
            session_with_recorded_restrictions(
                Some(crate::ops::SpawnToolAccessPolicy::from_launch(None)),
                Some(SessionToolVisibilityState::default()),
            ),
            session_with_recorded_restrictions(None, Some(kept_ceiling_state())),
            session_with_recorded_restrictions(
                Some(crate::ops::SpawnToolAccessPolicy::from_launch(None)),
                None,
            ),
            session_with_recorded_restrictions(
                Some(crate::ops::SpawnToolAccessPolicy::from_launch(None)),
                Some(unwitnessed),
            ),
            malformed,
            Session::new(),
        ];
        let mut stated = 0;
        for session in &sessions {
            let from_body = PredecessorToolRestrictions::from_committed_session(session);
            stated += usize::from(from_body.is_ok());
            assert_eq!(
                PredecessorToolRestrictions::from_metadata_map(session.metadata()),
                from_body
            );
        }
        assert_eq!(stated, 2, "two sessions state their restrictions");
    }

    #[test]
    fn a_same_session_rebuild_needs_its_visibility_record_but_not_its_launch_policy() {
        let recorded = kept_ceiling_state();
        let session = session_with_recorded_restrictions(None, Some(recorded.clone()));
        let from_body = InheritedVisibilityEvidence::from_committed_session(&session).unwrap();
        let encoded = serde_json::to_vec(&session).unwrap();
        let document = session_metadata_document_from_slice(&encoded).unwrap();
        assert_eq!(document.inherited_visibility().unwrap(), from_body);
        let InheritedVisibilityEvidence::Ceiling(ceiling) = from_body else {
            panic!("the recorded allow-list is not unrestricted")
        };
        assert_eq!(ceiling.filter(), &recorded.inherited_base_filter);
        assert_eq!(ceiling.witnesses(), &recorded.filter_witnesses);
        assert_eq!(
            PredecessorToolRestrictions::from_committed_session(&session),
            Err(PredecessorRestrictionsError::MissingLaunchPolicy),
        );

        let mut damaged = recorded;
        damaged.filter_witnesses.clear();
        let session = session_with_recorded_restrictions(None, Some(damaged));
        assert_eq!(
            InheritedVisibilityEvidence::from_committed_session(&session),
            Err(PredecessorRestrictionsError::MissingInheritedWitnesses {
                names: vec![ToolName::from("kept")]
            }),
        );
        assert_eq!(
            InheritedVisibilityEvidence::from_committed_session(&Session::new()),
            Err(PredecessorRestrictionsError::MissingVisibilityRecord),
        );
        assert_eq!(
            InheritedVisibilityEvidence::from_committed_session(
                &session_with_recorded_restrictions(
                    None,
                    Some(SessionToolVisibilityState::default()),
                )
            ),
            Ok(InheritedVisibilityEvidence::Unrestricted),
        );
    }

    /// Missing evidence is never read as unrestricted.
    #[test]
    fn missing_restriction_evidence_is_an_error_not_unrestricted() {
        assert_eq!(
            PredecessorToolRestrictions::from_committed_session(
                &session_with_recorded_restrictions(None, Some(kept_ceiling_state()))
            ),
            Err(PredecessorRestrictionsError::MissingLaunchPolicy)
        );
        assert_eq!(
            PredecessorToolRestrictions::from_committed_session(
                &session_with_recorded_restrictions(
                    Some(crate::ops::SpawnToolAccessPolicy::from_launch(None)),
                    None,
                )
            ),
            Err(PredecessorRestrictionsError::MissingVisibilityRecord)
        );
        // A recorded ceiling whose identity witness is gone is unavailable
        // evidence, reported by name.
        let unwitnessed = SessionToolVisibilityState {
            inherited_base_filter: ToolFilter::Deny(["lost".to_string()].into_iter().collect()),
            ..Default::default()
        };
        assert_eq!(
            PredecessorToolRestrictions::from_committed_session(
                &session_with_recorded_restrictions(
                    Some(crate::ops::SpawnToolAccessPolicy::from_launch(None)),
                    Some(unwitnessed),
                )
            ),
            Err(PredecessorRestrictionsError::MissingInheritedWitnesses {
                names: vec![ToolName::from("lost")],
            })
        );
        // A present canonical record whose ceiling is All is known
        // unrestricted.
        let known = PredecessorToolRestrictions::from_committed_session(
            &session_with_recorded_restrictions(
                Some(crate::ops::SpawnToolAccessPolicy::from_launch(None)),
                Some(SessionToolVisibilityState::default()),
            ),
        )
        .expect("a present All record");
        assert!(known.inherited_visibility().is_none());
        assert_eq!(known.launch_policy(), None);
    }

    /// Lockstep pin: the metadata-only partial decode must read the exact
    /// envelope that `SessionSerde` writes. If a field rename or serde-shape
    /// change lands on the full envelope without the partial decoder
    /// following, this test fails.
    #[test]
    fn session_metadata_document_lockstep_with_full_envelope() {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("hello".to_string())));
        session
            .set_session_metadata(metadata_seam_session_metadata())
            .expect("session metadata should persist");
        session
            .set_lifecycle_terminal(SessionLifecycleTerminal::Archived)
            .expect("lifecycle terminal should persist");

        let bytes = serde_json::to_vec(&session).expect("session should serialize");
        let document = session_metadata_document_from_slice(&bytes)
            .expect("partial decode must accept the canonical envelope");

        assert_eq!(document.session_id(), session.id());
        assert_eq!(
            document.session_metadata_value(),
            session.metadata().get(SESSION_METADATA_KEY),
            "partial decode must project the identical raw session-metadata value"
        );
        assert_eq!(
            document.lifecycle_terminal_value(),
            session.metadata().get(SESSION_LIFECYCLE_TERMINAL_KEY),
            "partial decode must project the identical raw lifecycle-terminal value"
        );

        let view = document
            .try_into_view()
            .expect("typed view must decode from the partial document");
        let full_view =
            PersistedSessionMetadataView::try_from_session(&session).expect("full-session view");
        assert_eq!(view.session_id, full_view.session_id);
        assert_eq!(
            view.session_metadata.as_ref().map(|m| m.model.clone()),
            full_view.session_metadata.as_ref().map(|m| m.model.clone())
        );
        assert_eq!(
            view.mob_member_binding(),
            full_view.mob_member_binding(),
            "typed binding must be identical across the two decode paths"
        );
        assert_eq!(
            view.lifecycle_terminal,
            Some(SessionLifecycleTerminal::Archived)
        );
        assert_eq!(
            full_view.lifecycle_terminal,
            Some(SessionLifecycleTerminal::Archived)
        );
    }

    /// The metadata-only partial decode answers the same build state as the
    /// full session: the recorded instruction sections, an empty list as an
    /// empty list, an absent record as none, and a corrupt value as an
    /// error, never as absent.
    #[test]
    fn session_metadata_document_decodes_the_build_state_like_the_full_session() {
        fn sections_of(session: &Session) -> (Option<Vec<String>>, Option<Vec<String>>) {
            let bytes = serde_json::to_vec(session).expect("session should serialize");
            let partial = session_metadata_document_from_slice(&bytes)
                .expect("partial decode must accept the canonical envelope")
                .try_build_state()
                .expect("the partial document decodes its build state")
                .and_then(|state| state.additional_instructions);
            let full = session
                .try_build_state()
                .expect("the full session decodes its build state")
                .and_then(|state| state.additional_instructions);
            (partial, full)
        }

        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("hello".to_string())));
        assert_eq!(
            sections_of(&session),
            (None, None),
            "no build state records no sections"
        );

        for recorded in [
            None,
            Some(Vec::new()),
            Some(vec!["Keep answers to one line.".to_string()]),
        ] {
            session
                .set_build_state(SessionBuildState {
                    additional_instructions: recorded.clone(),
                    ..SessionBuildState::default()
                })
                .expect("build state should persist");
            assert_eq!(
                sections_of(&session),
                (recorded.clone(), recorded),
                "both decode paths answer what the build state records"
            );
        }

        let mut corrupt = serde_json::to_value(&session).expect("session should serialize");
        corrupt["metadata"][SESSION_BUILD_STATE_KEY] =
            serde_json::json!({ "additional_instructions": "not a list" });
        let bytes = serde_json::to_vec(&corrupt).expect("corrupt envelope should serialize");
        session_metadata_document_from_slice(&bytes)
            .expect("the envelope itself decodes")
            .try_build_state()
            .expect_err("a corrupt build state fails closed, it is never read as absent");
    }

    /// The metadata-only partial decode fails closed on an unsupported
    /// envelope version — same contract as the full deserializer.
    #[test]
    fn session_metadata_document_fails_closed_on_envelope_version() {
        let session = Session::new();
        let mut value = serde_json::to_value(&session).expect("session should serialize");
        value["version"] = serde_json::json!(SESSION_VERSION + 999);
        let bytes = serde_json::to_vec(&value).expect("mangled envelope should serialize");

        session_metadata_document_from_slice(&bytes)
            .expect_err("an unsupported envelope version must fail the partial decode closed");
    }

    #[test]
    fn current_session_deserializer_rejects_released_envelope_version() {
        let session = Session::new();
        let mut value = serde_json::to_value(&session).expect("session should serialize");
        value["version"] = serde_json::json!(2);
        let bytes = serde_json::to_vec(&value).expect("released envelope should serialize");

        Session::from_persisted_bytes(&bytes)
            .expect_err("released v2 requires the explicit one-time importer");
    }

    /// Corrupt values under either reserved key are a read FAULT for the
    /// metadata view — never coalesced into "absent".
    #[test]
    fn persisted_session_metadata_view_fails_closed_on_corrupt_values() {
        let session_id = SessionId::new();

        let mut corrupt_metadata = serde_json::Map::new();
        corrupt_metadata.insert(SESSION_METADATA_KEY.to_string(), serde_json::json!(42));
        PersistedSessionMetadataView::try_from_metadata_map(session_id.clone(), &corrupt_metadata)
            .expect_err("corrupt session_metadata must fail the view decode closed");

        let mut corrupt_terminal = serde_json::Map::new();
        corrupt_terminal.insert(
            SESSION_LIFECYCLE_TERMINAL_KEY.to_string(),
            serde_json::json!("definitely-not-a-terminal"),
        );
        PersistedSessionMetadataView::try_from_metadata_map(session_id, &corrupt_terminal)
            .expect_err("corrupt lifecycle terminal must fail the view decode closed");
    }

    /// Absent reserved keys decode as typed absence through the view.
    #[test]
    fn persisted_session_metadata_view_reads_absent_facts_as_none() {
        let view = PersistedSessionMetadataView::try_from_metadata_map(
            SessionId::new(),
            &serde_json::Map::new(),
        )
        .expect("empty metadata map must decode");
        assert!(view.session_metadata.is_none());
        assert!(view.lifecycle_terminal.is_none());
        assert!(view.mob_member_binding().is_none());
    }

    // ========================================================================
    // Provider cache-breakpoint retention.
    //
    // Ruling under test: a provider-authored cache breakpoint is an
    // optimization artifact. When it stops binding to the committed
    // transcript it costs CACHING, never the turn. The fork proof path stays
    // fail-closed, and a fault in the transcript itself stays terminal.
    // ========================================================================

    fn anthropic_test_breakpoint(
        messages: &[Message],
        message_count: u64,
    ) -> crate::AuthoredCacheBreakpoint {
        let claim =
            crate::provider_cache_breakpoint_claim(crate::ProviderCacheBreakpointClaimRequest {
                provider: crate::Provider::Anthropic,
                model: "test-anthropic-model",
                messages,
                boundary: crate::CacheBreakpointBoundary::TranscriptAfter { message_count },
                ttl: crate::ProviderCacheTtl::ProviderDefault,
                rendered_prefix: br#"{"renderer_mode":"session-test"}"#,
                lowered_request_encoding: crate::LoweredRequestEncoding::AnthropicMessagesJson,
                lowered_request_body: br#"{"model":"test-anthropic-model"}"#,
            })
            .expect("test claim shape");
        crate::AuthoredCacheBreakpoint::from_provider_claim(claim)
    }

    fn session_with_one_message() -> Session {
        let mut session = Session::new();
        session.push(Message::User(UserMessage::text("hello".to_string())));
        session
    }

    /// A proof that still binds must be kept and must stay usable. Without
    /// this, "never fails a turn" would be satisfied by disabling caching.
    #[test]
    fn binding_cache_breakpoint_is_retained_and_stays_usable() {
        let mut session = session_with_one_message();
        let breakpoint = anthropic_test_breakpoint(session.messages(), 1);

        let retention = session
            .retain_authored_cache_breakpoints(std::slice::from_ref(&breakpoint))
            .expect("a binding proof must not error");

        assert!(
            !retention.is_degraded(),
            "a binding proof must not be discarded: {:?}",
            retention.discarded()
        );
        assert_eq!(retention.retained(), 1);
        // The strict read is the fork proof path: retained evidence is real,
        // revalidated evidence, not just a row left in metadata.
        assert_eq!(
            session
                .authored_cache_breakpoints()
                .expect("retained evidence must survive the strict read")
                .len(),
            1
        );
    }

    /// Root-cause shape A: the lowering anchored past the end of what the
    /// session actually committed (request-local injected context).
    #[test]
    fn anchor_outside_the_committed_transcript_is_discarded_not_fatal() {
        let mut session = session_with_one_message();
        let lowered = vec![
            Message::User(UserMessage::text("hello".to_string())),
            Message::User(UserMessage::text("request-local context".to_string())),
        ];
        let breakpoint = anthropic_test_breakpoint(&lowered, 2);

        let retention = session
            .retain_authored_cache_breakpoints(std::slice::from_ref(&breakpoint))
            .expect("an out-of-range anchor must cost caching, not the turn");

        assert_eq!(retention.retained(), 0);
        let [discard] = retention.discarded() else {
            panic!(
                "expected exactly one discard, got {:?}",
                retention.discarded()
            );
        };
        assert_eq!(
            discard.origin(),
            crate::CacheBreakpointDiscardOrigin::AuthoredThisTurn
        );
        assert!(
            matches!(
                discard.reason(),
                crate::CacheBreakpointDiscardReason::BoundaryOutsideCommittedTranscript {
                    message_count: 2,
                    message_len: 1,
                }
            ),
            "unexpected reason: {:?}",
            discard.reason()
        );
    }

    /// Root-cause shape B: the boundary is in range but the committed prefix
    /// beneath it is no longer the prefix the provider lowered.
    #[test]
    fn moved_prefix_is_discarded_not_fatal() {
        let mut session = session_with_one_message();
        let moved = vec![Message::User(UserMessage::text(
            "a different prefix".to_string(),
        ))];
        let breakpoint = anthropic_test_breakpoint(&moved, 1);

        let retention = session
            .retain_authored_cache_breakpoints(std::slice::from_ref(&breakpoint))
            .expect("a moved prefix must cost caching, not the turn");

        assert_eq!(retention.retained(), 0);
        let [discard] = retention.discarded() else {
            panic!(
                "expected exactly one discard, got {:?}",
                retention.discarded()
            );
        };
        assert!(matches!(
            discard.reason(),
            crate::CacheBreakpointDiscardReason::CanonicalPrefixMoved
        ));
        let identity = discard.identity().expect("a decoded proof has an identity");
        assert_eq!(identity.model, "test-anthropic-model");
        assert_eq!(identity.provider, crate::Provider::Anthropic);
    }

    /// The field wedge: evidence persisted by an earlier turn stops binding,
    /// and every later turn dies on it because the strict re-read runs
    /// UPSTREAM of the only write that could clear it. The turn must survive,
    /// and the wedge must clear itself.
    #[test]
    fn stale_persisted_proof_is_pruned_and_cannot_wedge_later_turns() {
        let mut session = session_with_one_message();
        let stale = anthropic_test_breakpoint(
            &[Message::User(UserMessage::text("older prefix".to_string()))],
            1,
        );
        session.set_metadata_unchecked_for_test(
            SESSION_AUTHORED_CACHE_BREAKPOINTS_KEY,
            serde_json::to_value(vec![stale]).expect("stale row serializes"),
        );

        // Pre-condition: this is exactly the poisoned state the field hit.
        assert!(
            session.authored_cache_breakpoints().is_err(),
            "test setup must reproduce the poisoned strict read"
        );

        let fresh = anthropic_test_breakpoint(session.messages(), 1);
        let retention = session
            .retain_authored_cache_breakpoints(std::slice::from_ref(&fresh))
            .expect("inherited poison must not fail a completed turn");

        assert_eq!(
            retention.retained(),
            1,
            "this turn's own binding proof must survive the stale row"
        );
        let [discard] = retention.discarded() else {
            panic!(
                "expected exactly one discard, got {:?}",
                retention.discarded()
            );
        };
        assert_eq!(
            discard.origin(),
            crate::CacheBreakpointDiscardOrigin::PersistedEvidence,
            "origin must name this as inherited, not a this-turn disagreement"
        );

        // The wedge is gone: the next turn starts from healthy evidence.
        assert_eq!(
            session
                .authored_cache_breakpoints()
                .expect("the stale row must be pruned, clearing the wedge")
                .len(),
            1
        );
    }

    /// Only the turn-commit door was loosened. The fork proof path still
    /// refuses to infer cache inheritance from evidence that stopped binding.
    #[test]
    fn fork_read_still_fails_closed_on_a_moved_prefix() {
        let mut session = session_with_one_message();
        let stale = anthropic_test_breakpoint(
            &[Message::User(UserMessage::text("older prefix".to_string()))],
            1,
        );
        session.set_metadata_unchecked_for_test(
            SESSION_AUTHORED_CACHE_BREAKPOINTS_KEY,
            serde_json::to_value(vec![stale]).expect("stale row serializes"),
        );

        assert!(matches!(
            session.authored_cache_breakpoints(),
            Err(crate::CacheBreakpointEvidenceError::CanonicalPrefixMismatch)
        ));
        assert!(
            session.validated_source_cache_breakpoints().is_err(),
            "fork proof capabilities must not be minted from stale evidence"
        );
    }

    /// The discriminator itself: which faults describe the ARTIFACT (drop)
    /// and which describe the TRANSCRIPT being bound against (stay terminal).
    #[test]
    fn transcript_faults_stay_terminal_while_artifact_faults_drop() {
        use crate::provider_evidence::CacheBreakpointEvidenceError as Error;
        use crate::provider_evidence::classify_cache_breakpoint_binding_failure as classify;

        assert!(classify(Error::CanonicalPrefixMismatch).is_ok());
        assert!(
            classify(Error::BoundaryOutOfRange {
                message_count: 9,
                message_len: 2,
            })
            .is_ok()
        );
        assert!(classify(Error::RenderedPrefixMalformed).is_ok());
        assert!(classify(Error::ProviderEncodingMismatch).is_ok());

        // `CanonicalEncodingFailed` is the ONLY fault that describes the
        // transcript we are binding against: it would fail identically for
        // every boundary, and for a transcript carrying no evidence at all.
        // Dropping it would hide a corrupt transcript behind a cache warning.
        assert!(
            classify(Error::CanonicalEncodingFailed {
                detail: "boom".to_string(),
            })
            .is_err()
        );
        // Our own durable write failing is not a stale artifact either.
        assert!(
            classify(Error::PersistedEvidenceMalformed {
                detail: "boom".to_string(),
            })
            .is_err()
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod deferred_tool_failure_tests {
    use super::*;
    use crate::types::{AssistantBlock, AssistantMessageId, BlockAssistantMessage, StopReason};

    // Byte-exact released v0.8.50 authority, commit
    // acb56f7842215294d83fa3f1877cd7c14d294619, source blob
    // dfd6e1600c3b626b0428d9bbe22e3a59cb28d229. This is only the historical
    // envelope-version oracle, not an old binary or a full old Session reader.
    // The text fixture is historical input, not current codegen output.
    #[allow(dead_code)]
    mod released_v0_8_50_version_authority {
        include!("../tests/fixtures/v0_8_50_session_persistence_version_authority.rs.txt");
    }

    // Byte-exact released v0.9.3 authority, commit
    // d21cd3ef1d0fdefa43f826464802702149decdee, source blob
    // a9ea68e192147edd11d779bd8f004add7fde22d6: the newest released reader,
    // which the CHANGELOG's downgrade limit names.
    #[allow(dead_code)]
    mod released_v0_9_3_version_authority {
        include!("../tests/fixtures/v0_9_3_session_persistence_version_authority.rs.txt");
    }

    // Byte-exact released v0.9.4 authority, commit
    // e91835c5fea0170d0dfc1d297d70269234fd4a16, source blob
    // 845ba539ac70e8bc670b343df78a8dbbdd59e455: the newest released reader.
    #[allow(dead_code)]
    mod released_v0_9_4_version_authority {
        include!("../tests/fixtures/v0_9_4_session_persistence_version_authority.rs.txt");
    }

    /// The released 0.9.4 version authority admits stored input state v3 to
    /// v7. A row this binary writes without a requeue-across-stop fact is
    /// stamped at the v7 baseline, so 0.9.4 still reads it; a row carrying a
    /// stop mark is v8, which this gate refuses with its typed version error
    /// instead of misreading the mark. A v8 row that ended `RequeueExpired`
    /// never reaches this gate in 0.9.4: its decode fails first, on the abandon
    /// reason 0.9.4 does not know (meerkat-runtime's
    /// `a_released_v0_9_4_reader_fails_closed_on_both_requeue_facts`).
    #[test]
    fn released_v0_9_4_version_gate_reads_baseline_rows_and_refuses_v8_typed() {
        use crate::generated::session_persistence_version_authority as current;
        assert_eq!(
            released_v0_9_4_version_authority::restore_stored_input_state_version(
                current::stored_input_state_version_for_row(false)
            ),
            Ok(7)
        );
        let refusal = released_v0_9_4_version_authority::restore_stored_input_state_version(
            current::stored_input_state_version_for_row(true),
        )
        .expect_err("0.9.4 refuses a v8 row");
        assert!(
            refusal.to_string().contains(
                "generated session persistence version authority rejected StoredInputState"
            ),
            "{refusal}"
        );
    }

    /// The released 0.9.3 authority admits stored input state v3 to v6 and
    /// rejects a current row: once a 0.9.4 binary has written an input row,
    /// a 0.9.3 binary cannot reopen it.
    #[test]
    fn released_v0_9_3_reader_rejects_current_stored_input_state() {
        use crate::generated::session_persistence_version_authority as current;
        assert!(
            released_v0_9_3_version_authority::restore_stored_input_state_version(
                current::stored_input_state_version()
            )
            .is_err()
        );
        for supported in [3, 4, 5, 6] {
            assert_eq!(
                released_v0_9_3_version_authority::restore_stored_input_state_version(supported),
                Ok(6)
            );
        }
    }

    /// The released 0.8.50 authority, which admits only stored input state v3
    /// to v5, rejects a current row; the current authority still admits every
    /// supported older form, the v6 rows 0.9.0 to 0.9.3 wrote and the v7 rows
    /// 0.9.4 wrote included. An
    /// older binary may reject a newer row's content before reaching this
    /// version check, so no specific error is promised.
    #[test]
    fn released_reader_rejects_current_stored_input_state_and_current_admits_older_rows() {
        use crate::generated::session_persistence_version_authority as current;
        assert_eq!(current::stored_input_state_version(), 8);
        assert!(
            released_v0_8_50_version_authority::restore_stored_input_state_version(
                current::stored_input_state_version()
            )
            .is_err()
        );
        for supported in [3, 4, 5, 6, 7, 8] {
            assert_eq!(
                current::restore_stored_input_state_version(supported),
                Ok(8)
            );
        }
    }

    fn released_v3_reader_accepts_version(bytes: &[u8]) -> bool {
        #[derive(Deserialize)]
        struct EnvelopeVersion {
            version: u32,
        }
        let envelope: EnvelopeVersion = serde_json::from_slice(bytes).unwrap();
        released_v0_8_50_version_authority::restore_session_envelope_version(envelope.version)
            .is_ok()
    }

    /// The PostTool hook infrastructure kind survives the durable callback
    /// staging record with its exact typed hook error.
    #[test]
    fn post_tool_hook_infrastructure_kind_round_trips_in_the_staging_record() {
        let (session, failure) =
            pending_failure_with(DeferredToolBatchFailureKind::PostToolHookInfrastructure(
                DeferredHookInfrastructureFailure::LaunchRefused {
                    hook_id: crate::hooks::HookId::new("post-tool-guard"),
                    reason: crate::hooks::HookFailureReason::Timeout { timeout_ms: 7 },
                },
            ));
        let restored: Session =
            serde_json::from_value(serde_json::to_value(&session).unwrap()).unwrap();
        let restored_failure = restored
            .pending_callback_tool_batch()
            .unwrap()
            .unwrap()
            .deferred_failure
            .expect("deferred failure retained");
        assert_eq!(restored_failure, failure);
        let DeferredToolBatchFailureKind::PostToolHookInfrastructure(hook) = &restored_failure.kind
        else {
            panic!("kind changed in the staging record");
        };
        assert!(matches!(
            hook.to_agent_error(),
            crate::error::AgentError::HookLaunchRefused {
                ref hook_id,
                reason: crate::hooks::HookFailureReason::Timeout { timeout_ms: 7 },
            } if hook_id == &crate::hooks::HookId::new("post-tool-guard")
        ));
    }

    fn pending_failure() -> (Session, DeferredToolBatchFailure) {
        pending_failure_with(DeferredToolBatchFailureKind::OperationObservationUnavailable)
    }

    fn pending_failure_with(
        kind: DeferredToolBatchFailureKind,
    ) -> (Session, DeferredToolBatchFailure) {
        let run_id = RunId::new();
        let mut assistant = BlockAssistantMessage::new(
            ["failed", "callback"]
                .into_iter()
                .map(|id| AssistantBlock::ToolUse {
                    id: id.into(),
                    name: id.into(),
                    args: serde_json::value::RawValue::from_string("{}".into()).unwrap(),
                    meta: None,
                })
                .collect(),
            StopReason::ToolUse,
        )
        .with_assistant_message_id(AssistantMessageId::mint());
        assistant.identity = assistant.identity.with_run_id(run_id.clone());
        let failure = DeferredToolBatchFailure {
            kind,
            source_run_id: run_id.clone(),
            assistant_message_id: assistant.assistant_message_id,
            tool_use_order: vec!["failed".into(), "callback".into()],
        };
        let mut session = Session::new();
        session.push(Message::BlockAssistant(assistant));
        session
            .stage_pending_callback_tool_batch(PendingCallbackToolBatch {
                run_id,
                tool_use_order: failure.tool_use_order.clone(),
                pending_tool_use_ids: vec!["callback".into()],
                callback_settlement_failures: BTreeMap::new(),
                completed_results: vec![ToolResult::new(
                    "failed".into(),
                    "fixed infrastructure result".into(),
                    true,
                )],
                session_effects: Vec::new(),
                async_ops: vec![crate::ops::AsyncOpRef::barrier(
                    crate::ops::OperationId::new(),
                )],
                deferred_failure: Some(failure.clone()),
            })
            .unwrap();
        (session, failure)
    }

    fn applied_failure() -> (Session, DeferredToolBatchFailure) {
        let (session, failure) = pending_failure();
        let mut session: Session =
            serde_json::from_value(serde_json::to_value(session).unwrap()).unwrap();
        assert_eq!(
            session
                .pending_callback_tool_batch()
                .unwrap()
                .unwrap()
                .deferred_failure,
            Some(failure.clone())
        );
        let ResolvedPendingCallbackToolResults::Pending {
            batch,
            ordered_results,
        } = session
            .resolve_pending_callback_tool_results(vec![ToolResult::new(
                "callback".into(),
                "answered".into(),
                false,
            )])
            .unwrap()
        else {
            panic!("expected existing callback owner");
        };
        session
            .commit_pending_callback_tool_results(&batch, ordered_results, Vec::new())
            .unwrap();
        let session = serde_json::from_value(serde_json::to_value(session).unwrap()).unwrap();
        (session, failure)
    }

    fn assert_saved_failure_rejects_released_reader(
        session: Session,
        failure: DeferredToolBatchFailure,
    ) {
        let bytes = session.to_persisted_bytes().expect("real Session writer");
        let restored = Session::from_persisted_bytes(&bytes).expect("current reader");
        assert_eq!(restored.id(), session.id());
        assert_eq!(restored.messages(), session.messages());
        assert_eq!(
            restored.callback_tool_batch_state().unwrap(),
            session.callback_tool_batch_state().unwrap(),
            "saving cannot strip the exact callback state or retained failure"
        );
        match restored.callback_tool_batch_state().unwrap().unwrap() {
            CallbackToolBatchState::Pending { batch } => {
                assert_eq!(batch.deferred_failure, Some(failure));
            }
            CallbackToolBatchState::Applied { .. } => {
                assert_eq!(
                    restored
                        .deferred_callback_continuation()
                        .unwrap()
                        .unwrap()
                        .failure,
                    failure
                );
            }
        }

        // A synthetic v3 positive control proves this historical oracle is
        // usable. Only the version is changed; the actual saved batch remains
        // present, demonstrating why an older version fence is insufficient.
        let mut v3_control: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        v3_control["version"] = serde_json::json!(3);
        assert!(released_v3_reader_accepts_version(
            &serde_json::to_vec(&v3_control).unwrap()
        ));
        assert!(
            !released_v3_reader_accepts_version(&bytes),
            "newly saved fenced work must be rejected by the released v3-only authority"
        );
    }

    #[test]
    fn persisted_pending_failure_rejects_released_v3_reader() {
        let (session, failure) = pending_failure();
        assert_saved_failure_rejects_released_reader(session, failure);
    }

    #[test]
    fn persisted_applied_failure_rejects_released_v3_reader() {
        let (session, failure) = applied_failure();
        assert_saved_failure_rejects_released_reader(session, failure);
    }

    #[test]
    fn v3_pending_and_applied_callback_facts_survive_upgrade() {
        for applied in [false, true] {
            for retained_failure in [false, true] {
                let (session, failure) = if applied {
                    applied_failure()
                } else {
                    pending_failure()
                };
                let mut expected = session.callback_tool_batch_state().unwrap().unwrap();
                let mut fixture: serde_json::Value =
                    serde_json::from_slice(&session.to_persisted_bytes().unwrap()).unwrap();
                // Synthetic backward-read input, not a released capture. The
                // v3 envelope is fixed independently of the current writer.
                fixture["version"] = serde_json::json!(3);
                if !retained_failure {
                    let state = &mut fixture["metadata"][SESSION_PENDING_CALLBACK_BATCH_KEY];
                    let record = if applied { state } else { &mut state["batch"] };
                    record.as_object_mut().unwrap().remove("deferred_failure");
                    match &mut expected {
                        CallbackToolBatchState::Pending { batch } => batch.deferred_failure = None,
                        CallbackToolBatchState::Applied {
                            deferred_failure, ..
                        } => {
                            *deferred_failure = None;
                        }
                    }
                }
                let fixture = serde_json::to_vec(&fixture).unwrap();
                assert!(released_v3_reader_accepts_version(&fixture));
                let mut restored = Session::from_persisted_bytes(&fixture)
                    .expect("supported v3 state must remain readable");
                assert_eq!(restored.id(), session.id());
                assert_eq!(restored.messages(), session.messages());
                assert_eq!(
                    restored.callback_tool_batch_state().unwrap(),
                    Some(expected)
                );

                let incoming = ToolResult::new("callback".into(), "answered".into(), false);
                assert_eq!(
                    restored
                        .classify_callback_result_ingress(std::slice::from_ref(&incoming))
                        .unwrap(),
                    if applied {
                        CallbackResultIngress::AlreadyApplied
                    } else {
                        CallbackResultIngress::Pending {
                            pending_tool_use_ids: vec!["callback".into()],
                        }
                    }
                );
                if !applied {
                    let ResolvedPendingCallbackToolResults::Pending {
                        batch,
                        ordered_results,
                    } = restored
                        .resolve_pending_callback_tool_results(vec![incoming])
                        .unwrap()
                    else {
                        panic!("v3 pending batch must resolve through its existing owner");
                    };
                    assert_eq!(
                        ordered_results
                            .iter()
                            .map(|result| result.tool_use_id.as_str())
                            .collect::<Vec<_>>(),
                        vec!["failed", "callback"]
                    );
                    assert_eq!(
                        ordered_results[0].text_content(),
                        "fixed infrastructure result"
                    );
                    assert!(ordered_results[0].is_error);
                    assert_eq!(ordered_results[1].text_content(), "answered");
                    assert!(!ordered_results[1].is_error);
                    restored
                        .commit_pending_callback_tool_results(&batch, ordered_results, Vec::new())
                        .unwrap();
                }
                assert_eq!(
                    restored
                        .deferred_callback_continuation()
                        .unwrap()
                        .map(|value| value.failure),
                    retained_failure.then_some(failure),
                    "missing historical failure means None; a present failure must survive"
                );
                let rewritten = restored.to_persisted_bytes().unwrap();
                let reopened = Session::from_persisted_bytes(&rewritten).unwrap();
                assert_eq!(
                    reopened.callback_tool_batch_state().unwrap(),
                    restored.callback_tool_batch_state().unwrap()
                );
                assert!(
                    !released_v3_reader_accepts_version(&rewritten),
                    "upgraded callback state must not be written back into the unsafe old envelope"
                );
            }
        }
    }

    #[test]
    fn unknown_present_failure_kind_cannot_settle_pending_or_applied_callback() {
        for applied in [false, true] {
            for legacy_v3 in [false, true] {
                let (session, _) = if applied {
                    applied_failure()
                } else {
                    pending_failure()
                };
                let mut corrupt: serde_json::Value =
                    serde_json::from_slice(&session.to_persisted_bytes().unwrap()).unwrap();
                if legacy_v3 {
                    corrupt["version"] = serde_json::json!(3);
                }
                let state = &mut corrupt["metadata"][SESSION_PENDING_CALLBACK_BATCH_KEY];
                let record = if applied { state } else { &mut state["batch"] };
                record["deferred_failure"]["kind"] = serde_json::json!("unknown_future_failure");
                let bytes = serde_json::to_vec(&corrupt).unwrap();
                let Ok(restored) = Session::from_persisted_bytes(&bytes) else {
                    // Rejecting at the envelope boundary is also safe.
                    continue;
                };
                let before = restored.to_persisted_bytes().unwrap();
                restored
                    .classify_callback_result_ingress(&[ToolResult::new(
                        "callback".into(),
                        "answered".into(),
                        false,
                    )])
                    .expect_err("unknown failure cannot admit an otherwise exact callback result");
                assert!(restored.deferred_callback_continuation().is_err());
                assert_eq!(restored.to_persisted_bytes().unwrap(), before);
            }
        }
    }

    #[test]
    fn observation_infrastructure_callback_marker_roundtrips_without_process_state() {
        let (mut session, failure) = applied_failure();
        let continuation = session.deferred_callback_continuation().unwrap().unwrap();
        assert_eq!(continuation.failure, failure);
        assert_eq!(continuation.async_ops.len(), 1);
        session.apply_pending_callback_resume_effects().unwrap();
        let restored: Session =
            serde_json::from_value(serde_json::to_value(session).unwrap()).unwrap();
        assert_eq!(
            restored
                .deferred_callback_continuation()
                .unwrap()
                .unwrap()
                .failure,
            failure,
            "post-tool bookkeeping does not itself settle an engine failure"
        );
    }

    #[test]
    fn observation_infrastructure_applied_suffix_retains_exact_marker_after_interruption() {
        let (mut session, failure) = applied_failure();
        let Some(mut receipt) = session.callback_tool_batch_state().unwrap() else {
            panic!("fixture Applied receipt");
        };
        let CallbackToolBatchState::Applied {
            post_tool_messages, ..
        } = &mut receipt
        else {
            panic!("fixture Applied receipt");
        };
        post_tool_messages.push(Message::BlockAssistant(
            BlockAssistantMessage::new(
                vec![AssistantBlock::Text {
                    text: "completed sibling effect".into(),
                    meta: None,
                }],
                StopReason::EndTurn,
            )
            .with_assistant_message_id(AssistantMessageId::mint()),
        ));
        session.set_metadata_unchecked(
            SESSION_PENDING_CALLBACK_BATCH_KEY,
            serde_json::to_value(receipt).unwrap(),
        );
        assert_eq!(
            session
                .deferred_callback_continuation()
                .unwrap()
                .unwrap()
                .failure,
            failure
        );
        session.apply_pending_callback_resume_effects().unwrap();
        assert_eq!(session.messages().len(), 3);
        // Simulate cancellation after effect publication and reconstruction of
        // the existing owner. The recorded suffix, not a process field, binds it.
        let mut restored: Session =
            serde_json::from_value(serde_json::to_value(session).unwrap()).unwrap();
        assert_eq!(
            restored
                .deferred_callback_continuation()
                .unwrap()
                .unwrap()
                .failure,
            failure
        );
        assert!(
            restored
                .apply_pending_callback_resume_effects()
                .unwrap()
                .is_empty()
        );
        assert_eq!(restored.messages().len(), 3, "no duplicate effect on retry");
        restored.push(Message::BlockAssistant(BlockAssistantMessage::new(
            vec![AssistantBlock::Text {
                text: "unrelated later work".into(),
                meta: None,
            }],
            StopReason::EndTurn,
        )));
        assert!(
            restored.deferred_callback_continuation().unwrap().is_none(),
            "no scan through unrelated history"
        );
    }

    #[test]
    fn observation_infrastructure_callback_clear_requires_exact_receipt() {
        let (mut session, failure) = applied_failure();
        let mut other = failure.clone();
        other.source_run_id = RunId::new();
        session.complete_deferred_callback_failure(&other).unwrap();
        assert_eq!(
            session
                .deferred_callback_continuation()
                .unwrap()
                .unwrap()
                .failure,
            failure
        );
        other = failure.clone();
        other.assistant_message_id = Some(AssistantMessageId::mint());
        session.complete_deferred_callback_failure(&other).unwrap();
        assert!(session.deferred_callback_continuation().unwrap().is_some());
        other = failure.clone();
        other.tool_use_order.reverse();
        session.complete_deferred_callback_failure(&other).unwrap();
        assert!(session.deferred_callback_continuation().unwrap().is_some());
        session
            .complete_deferred_callback_failure(&failure)
            .unwrap();
        assert!(session.deferred_callback_continuation().unwrap().is_none());
        assert_eq!(
            session.messages().len(),
            2,
            "historical results are retained"
        );
    }

    #[test]
    fn observation_infrastructure_old_callback_receipt_cannot_bind_independent_work() {
        let (mut session, failure) = applied_failure();
        // Reuse provider call IDs deliberately: only the exact source run and
        // assistant occurrence may associate the pending failure.
        let mut new_assistant = match &session.messages()[0] {
            Message::BlockAssistant(message) => message.clone(),
            _ => panic!("fixture assistant"),
        };
        new_assistant.identity = new_assistant.identity.with_run_id(RunId::new());
        new_assistant.assistant_message_id = Some(AssistantMessageId::mint());
        session.push(Message::BlockAssistant(new_assistant));
        session.push(Message::tool_results(vec![
            ToolResult::new("failed".into(), "new result".into(), false),
            ToolResult::new("callback".into(), "new result".into(), false),
        ]));
        assert!(session.deferred_callback_continuation().unwrap().is_none());
        let Some(CallbackToolBatchState::Applied {
            deferred_failure, ..
        }) = session.callback_tool_batch_state().unwrap()
        else {
            panic!("retained historical receipt");
        };
        assert_eq!(
            deferred_failure,
            Some(failure),
            "unrelated work cannot clear old evidence"
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod compaction_cadence_transcript_facts_tests {
    use super::*;
    use crate::compact::{
        AnsweredRequestInput, SESSION_COMPACTION_CADENCE_KEY, SessionCompactionCadence,
    };
    use crate::types::{SystemMessage, UserMessage};

    /// A cadence that holds the two facts about one exact transcript (the
    /// last answered request's input count and a context refusal) beside
    /// its boundary history.
    fn cadence_with_transcript_facts() -> SessionCompactionCadence {
        SessionCompactionCadence {
            session_boundary_index: 7,
            last_compaction_boundary_index: Some(2),
            last_compaction_attempt_boundary_index: Some(4),
            last_context_refusal_boundary_index: Some(6),
            last_rewrite_history_tokens: Some(1_200),
            last_answered_request: Some(AnsweredRequestInput {
                presented_tokens: 90_000,
                transcript_rows: 3,
                provider: "anthropic".to_string(),
                model: "model-a".to_string(),
            }),
        }
    }

    /// The same cadence without the two facts.
    fn cadence_without_transcript_facts() -> SessionCompactionCadence {
        SessionCompactionCadence {
            last_context_refusal_boundary_index: None,
            last_answered_request: None,
            ..cadence_with_transcript_facts()
        }
    }

    fn record_transcript_facts(session: &mut Session) {
        session.set_metadata(
            SESSION_COMPACTION_CADENCE_KEY,
            serde_json::to_value(cadence_with_transcript_facts()).unwrap(),
        );
    }

    fn session_with_transcript_facts() -> Session {
        let mut session = Session::new();
        session.push(Message::System(SystemMessage::new("system prompt")));
        session.push(Message::User(UserMessage::text("first".to_string())));
        session.push(Message::User(UserMessage::text("second".to_string())));
        session.push(Message::User(UserMessage::text("third".to_string())));
        record_transcript_facts(&mut session);
        session
    }

    fn cadence(session: &Session) -> SessionCompactionCadence {
        serde_json::from_value(session.metadata()[SESSION_COMPACTION_CADENCE_KEY].clone()).unwrap()
    }

    /// A fork at a point is another transcript: the source's input count
    /// and its context refusal do not belong to it, so the fork keeps the
    /// rest of the cadence without them, whichever constructor builds it. A
    /// whole-session fork keeps the transcript, and the facts with it.
    #[test]
    fn a_fork_at_a_point_drops_the_input_anchor_and_the_context_refusal() {
        let source = session_with_transcript_facts();
        assert_eq!(
            cadence(&source.fork_at(2)),
            cadence_without_transcript_facts()
        );
        assert_eq!(
            cadence(&source.fork_at_complete_boundary(4).unwrap()),
            cadence_without_transcript_facts()
        );
        let replacing = source
            .fork_replacing(
                2,
                TranscriptReplacement::Message {
                    message: Message::User(UserMessage::text("edited".to_string())),
                },
            )
            .unwrap();
        assert_eq!(cadence(&replacing), cadence_without_transcript_facts());
        assert_eq!(
            cadence(&source.fork()),
            cadence_with_transcript_facts(),
            "a whole-session fork keeps the transcript the facts were recorded on"
        );
        assert_eq!(
            cadence(&source),
            cadence_with_transcript_facts(),
            "the source keeps its cadence"
        );
    }

    /// A host transcript edit (a rewrite, a revision restore, a system
    /// prompt update) leaves a transcript the input count did not count and
    /// the refusal was not recorded on: each commit drops both facts and
    /// keeps the rest of the cadence.
    #[test]
    fn host_transcript_edits_drop_the_input_anchor_and_the_context_refusal() {
        let mut session = session_with_transcript_facts();
        let commit = session
            .commit_transcript_rewrite(
                TranscriptRewriteSelection::MessageRange { start: 3, end: 4 },
                vec![Message::User(UserMessage::text("rewritten".to_string()))],
                TranscriptRewriteReason::new("unit-test"),
                Some("unit-test".to_string()),
                None,
            )
            .unwrap();
        assert_eq!(
            cadence(&session),
            cadence_without_transcript_facts(),
            "a rewrite drops them"
        );

        record_transcript_facts(&mut session);
        let rows = session
            .retained_transcript_revision_rows(&commit.parent_revision)
            .unwrap()
            .expect("the parent revision is retained");
        session
            .commit_transcript_revision_restore(
                rows,
                TranscriptRewriteReason::new("unit-test"),
                Some("unit-test".to_string()),
                None,
            )
            .unwrap();
        assert_eq!(
            cadence(&session),
            cadence_without_transcript_facts(),
            "a revision restore drops them"
        );

        record_transcript_facts(&mut session);
        session
            .update_system_prompt(SystemPromptUpdateRequest {
                key: crate::types::SystemPromptKey::new("main").unwrap(),
                expected_version: None,
                target_message_index: Some(0),
                content: "a new system prompt".to_string(),
                actor: Some("unit-test".to_string()),
                expected_parent_revision: None,
            })
            .unwrap();
        assert_eq!(
            cadence(&session),
            cadence_without_transcript_facts(),
            "a system prompt update drops them"
        );
    }
}
