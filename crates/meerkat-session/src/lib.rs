//! meerkat-session — Session service orchestration for Meerkat.
//!
//! This crate provides `EphemeralSessionService` (always available) and,
//! behind feature gates, `PersistentSessionService` and `DefaultCompactor`.
//!
//! # Features
//!
//! - `session-store`: Enables `PersistentSessionService`.
//! - `session-compaction`: Enables `DefaultCompactor` and `CompactionConfig`.

// On wasm32, use tokio_with_wasm as a drop-in replacement for tokio.
#[cfg(target_arch = "wasm32")]
pub mod tokio {
    pub use meerkat_core::time_compat::wasm as time;
    pub use meerkat_core::tokio::spawn;
    pub use meerkat_core::tokio::task;
    pub use tokio_with_wasm::alias::*;
}

pub mod ephemeral;
pub(crate) mod generated;
mod live_durable_source;
mod live_transcript_authority;
pub mod maintenance;
mod owed_compaction;
#[cfg(feature = "runtime-machine")]
pub mod predecessor_settlement;
pub mod staged_registry;
pub(crate) mod turn_admission;

#[cfg(feature = "session-compaction")]
pub mod compactor;

#[cfg(feature = "session-compaction")]
pub mod handover;

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub mod event_store;

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub mod persistent;

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub mod projector;

pub use ephemeral::{
    EphemeralSessionService, LiveActorEventSubscription, LiveBridgePreparedSessionOperation,
    LiveBridgeSessionOperationRequest, LiveBridgeSessionOperationTerminalReceiver,
    LiveChannelClosedNotPublished, LiveSessionActorRegistry, LiveSessionActorWitness,
    LiveSessionActorWitnessSlot, McpAttemptGuardSource, RemovedActorExitsRead,
    RuntimeContextAdmissionGuard, SessionActivityWatch, SessionAgent, SessionAgentBuilder,
    SessionSnapshot, StagedPromptLiveOpenDelivery, TryPinControllerError, TurnBoundaryHeld,
};
pub use live_durable_source::LiveDurableSourceObservation;
pub use live_transcript_authority::LiveAssistantPlaybackObservationResult;
pub use owed_compaction::{OwedCompactionSettlement, SettledCompactionProjection};
#[cfg(feature = "runtime-machine")]
pub use predecessor_settlement::{ColdPredecessorSettleError, ColdPredecessorSettleRefusal};
pub use staged_registry::{AdmissionOutcome, MaterializationStatus, StagedSessionRegistry};

/// Metadata key under which a session's document holds its labels.
///
/// The labels a create names are the session's own. The session service
/// hands them to the session's build as one of its initial metadata entries
/// under this key, so the document holds them before the session's task
/// starts and every save carries them: the catalog entry of a save, the list
/// and a read of the stored session answer them. A later build that names
/// labels gives the session those in place of the ones it had; a build that
/// names none leaves the document's as they are. A fork child starts without
/// its source's.
///
/// A build may carry an entry of its own under this key among its initial
/// metadata entries. The labels a create names take that entry's place.
/// Under a create that names none the build's entry stands: the builder
/// writes it into the document, and the session's live read answers it.
pub const SESSION_LABELS_KEY: &str = "session_labels";

/// The labels `metadata` holds under [`SESSION_LABELS_KEY`]: none when the
/// key is absent, and otherwise what [`labels_from_entry`] reads of its
/// value.
pub(crate) fn labels_from_metadata(
    metadata: &serde_json::Map<String, serde_json::Value>,
) -> std::collections::BTreeMap<String, String> {
    metadata
        .get(SESSION_LABELS_KEY)
        .map(labels_from_entry)
        .unwrap_or_default()
}

/// The labels a value stored under [`SESSION_LABELS_KEY`] holds: none, with
/// a warning in the log, when it is not a map of strings.
pub(crate) fn labels_from_entry(
    value: &serde_json::Value,
) -> std::collections::BTreeMap<String, String> {
    match serde_json::from_value(value.clone()) {
        Ok(labels) => labels,
        Err(error) => {
            tracing::warn!(
                key = SESSION_LABELS_KEY,
                error = %error,
                "failed to deserialize session labels from metadata"
            );
            std::collections::BTreeMap::new()
        }
    }
}

/// Type alias for the raw broadcast receiver used by event subscriptions.
/// Exported for WASM surface which needs synchronous `try_recv()`.
pub type BroadcastEventReceiver =
    tokio::sync::broadcast::Receiver<meerkat_core::EventEnvelope<meerkat_core::AgentEvent>>;

#[cfg(feature = "session-compaction")]
pub use compactor::DefaultCompactor;

#[cfg(feature = "session-compaction")]
pub use handover::CompactionHandoverDispatcher;

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub use persistent::{
    ColdAttachSettlement, CommittedBoundaryRecovery, CommittedBoundaryResumePreparationReceipt,
    DEFAULT_WHOLE_BLOB_BODY_CACHE_BYTES, DurableSessionForkWithProvenance, ForkInstructionPolicies,
    LiveChannelProjectionBoundaryHold, LiveContextCommittedBoundary, LiveResyncRelease,
    LiveSessionActorTurnBoundaryLease, LiveSessionExport, LiveStalenessPosition,
    MachineCommittedLiveTurnFailure, MachineServiceTurnCommitProtocol,
    MachineSessionArchiveProtocol, PendingLiveResync, PersistentSessionService,
    PreparedActorSessionSeed, PreparedCommittedBoundaryResume,
    PreparedCommittedBoundaryResumeMaterialization, PreparedCommittedBoundaryResumeUnavailable,
    RealtimeOpenSnapshot, RealtimeRefreshSnapshot,
};

// Skill registration (inventory + meerkat-skills not available on wasm32)
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
inventory::submit! {
    meerkat_skills::SkillRegistration {
        id: "session-management",
        name: "Session Management",
        description: "Session persistence, resume patterns, event store replay, compaction tuning",
        scope: meerkat_core::skills::SkillScope::Builtin,
        requires_capabilities: &["session_store"],
        body: include_str!("../skills/session-management/SKILL.md"),
        extensions: &[],
    }
}

// Capability registrations (inventory not available on wasm32)
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
inventory::submit! {
    meerkat_capabilities::CapabilityRegistration {
        id: meerkat_capabilities::CapabilityId::SessionStore,
        description: "PersistentSessionService, SessionProjector",
        scope: meerkat_capabilities::CapabilityScope::Universal,
        requires_feature: Some("session-store"),
        prerequisites: &[],
        status_resolver: None,
    }
}

#[cfg(all(feature = "session-compaction", not(target_arch = "wasm32")))]
inventory::submit! {
    meerkat_capabilities::CapabilityRegistration {
        id: meerkat_capabilities::CapabilityId::SessionCompaction,
        description: "DefaultCompactor: auto-compact at token threshold, LLM summary, history rebuild",
        scope: meerkat_capabilities::CapabilityScope::Universal,
        requires_feature: Some("session-compaction"),
        prerequisites: &[],
        status_resolver: None,
    }
}

/// Convert a [`meerkat_core::service::SessionControlError`] into the public
/// [`meerkat_core::service::SessionError`] surface: session-tier causes pass
/// through unchanged; control-tier causes surface as typed `Unsupported`.
///
/// Single shared owner for the ephemeral and persistent services (the
/// persistent twin previously carried a private copy).
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub(crate) fn control_error_into_session_error(
    err: meerkat_core::service::SessionControlError,
) -> meerkat_core::service::SessionError {
    match err {
        meerkat_core::service::SessionControlError::Session(session_err) => session_err,
        meerkat_core::service::SessionControlError::Authorization(error) => {
            meerkat_core::SessionError::Agent(error.into())
        }
        other => meerkat_core::service::SessionError::Unsupported(other.to_string()),
    }
}
