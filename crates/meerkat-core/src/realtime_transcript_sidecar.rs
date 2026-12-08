//! Authenticated realtime-transcript component sidecar.
//!
//! [`SessionRealtimeTranscriptState`] remains the in-memory reducer projection
//! used by live-channel code and the exceptional WholeBlob envelope. A
//! HeadCanonical session persists the typed operations that produced that
//! projection instead:
//!
//! - ordinary provider observations use the existing
//!   [`RealtimeTranscriptEvent`] value unchanged;
//! - the bounded pending-user-content recovery slot has explicit stage/clear
//!   records;
//! - [`RealtimeTranscriptSidecarRecord::SnapshotV1`] is reserved for the
//!   one-time 0.8.10 activation and explicit rewrite/recovery rebases.
//!
//! Exact record bytes are folded into the shared component-event prefix as
//! they are produced. Therefore an ordinary boundary only serializes, hashes,
//! and carries events since the acknowledged predecessor.

use crate::generated::session_document::RealtimeUserContentBlobStageDisposition;
use crate::realtime_transcript::{
    PendingRealtimeUserContentBlob, RealtimeTranscriptEvent, RealtimeUserContentApplyOutcome,
};
use crate::realtime_transcript_revision::{
    self, RealtimeTranscriptApplyCommit, RealtimeTranscriptShellError,
    SessionRealtimeTranscriptState,
};
use crate::session_component_sidecar::{
    ComponentEventPrefixAuthority, PreparedComponentEventSuffix, SerializedComponentEvent,
    SessionComponentKind, VerifiedComponentEventSequence,
};
use crate::types::SessionId;
use std::sync::Arc;

/// Schema of canonical realtime component-event bytes.
pub const REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V1: u16 = 1;
pub const REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V2: u16 = 2;
pub const REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V3: u16 = 3;
/// Schema 4 adds [`RealtimeTranscriptEvent::AssistantTurnFailed`] (#1883). A
/// reader that predates it refuses the whole sidecar rather than replay a
/// failed response as anything else.
pub const REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V4: u16 = 4;

/// Exceptional operation that authorizes a full realtime projection reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RealtimeTranscriptSnapshotReasonV1 {
    /// One-time conversion of the supported 0.8.10 inline projection.
    Activation0_8_10,
    /// Explicit typed transcript rewrite.
    TranscriptRewrite,
    /// Machine-authorized recovery/proved-history projection replacement.
    RecoveryRebase,
}

/// One typed mutation of the realtime-transcript reducer projection.
///
/// The enum is intentionally closed. Adding a variant requires a new component
/// event schema; old readers must never reinterpret an unfamiliar operation.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RealtimeTranscriptSidecarRecord {
    /// Full, machine-validated projection used only at an explicit rebase.
    SnapshotV1 {
        reason: RealtimeTranscriptSnapshotReasonV1,
        /// Exact sequence at which this reset is placed. Replay refuses a
        /// snapshot moved to any other prefix, even if its payload is valid.
        base_event_count: u64,
        state: SessionRealtimeTranscriptState,
    },
    /// Ordinary provider observation. The domain event is the durable record;
    /// there is no parallel persistence DTO.
    EventV1 { event: RealtimeTranscriptEvent },
    /// Channel-attributed input; older readers reject schema 2 explicitly.
    ChannelEventV2 {
        channel_id: crate::LiveChannelId,
        event: RealtimeTranscriptEvent,
    },
    ObservationEventV3 {
        channel_id: Option<crate::LiveChannelId>,
        event: RealtimeTranscriptEvent,
    },
    /// Install the bounded image-blob recovery anchor.
    PendingUserContentBlobStagedV1 {
        pending: PendingRealtimeUserContentBlob,
    },
    /// Clear one exact invalid recovery anchor after generated authority
    /// classifies the supplied request relative to that occupied slot.
    PendingUserContentBlobClearedV1 {
        expected_pending: PendingRealtimeUserContentBlob,
        request: Option<PendingRealtimeUserContentBlob>,
    },
}

/// Failure to prepare, replay, or acknowledge the realtime component sidecar.
#[derive(Debug, thiserror::Error)]
pub enum RealtimeTranscriptSidecarError {
    #[error("realtime component event serialization failed: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("realtime component reducer rejected durable event: {0}")]
    Reducer(#[from] RealtimeTranscriptShellError),
    #[error("realtime component prefix is invalid: {0}")]
    Prefix(String),
    #[error("realtime component sidecar is incoherent: {0}")]
    Incoherent(String),
}

/// Full reducer projection plus the small authenticated persistence state.
///
/// This is boxed by [`crate::Session`] so sessions that never use realtime
/// still pay one pointer. Session clones share the accumulated projection
/// through `Arc`; the HeadCanonical prepare/commit path touches only the
/// bounded pending suffix.
#[derive(Debug, Clone)]
pub(crate) struct SessionRealtimeTranscriptProjection {
    /// Shared immutable projection. Ordinary `Session` clones remain O(1);
    /// the single actor-owned writer mutates through `Arc::make_mut`.
    state: Arc<SessionRealtimeTranscriptState>,
    /// Whether WholeBlob serialization must carry the full projection.
    present: bool,
    acknowledged_prefix: ComponentEventPrefixAuthority,
    pending_events: Vec<SerializedComponentEvent>,
}

/// Fully validated and serialized exceptional projection rebase.
///
/// Preparing can fail; applying cannot. Session rewrite code prepares this
/// before mutating transcript/history authority and installs it only after
/// every other fallible step has succeeded.
pub(crate) struct PreparedRealtimeTranscriptRebase {
    state: SessionRealtimeTranscriptState,
    event: SerializedComponentEvent,
}

impl SessionRealtimeTranscriptProjection {
    pub(crate) fn empty(session_id: &SessionId) -> Self {
        Self {
            state: Arc::new(SessionRealtimeTranscriptState::default()),
            present: false,
            acknowledged_prefix: ComponentEventPrefixAuthority::empty(
                session_id.clone(),
                SessionComponentKind::Realtime,
            ),
            pending_events: Vec::new(),
        }
    }

    /// Decode the 0.8.10 inline metadata projection and park its exact
    /// SnapshotV1 activation event. Nothing is acknowledged until the
    /// HeadCanonical activation transaction commits.
    pub(crate) fn from_inline_snapshot(
        session_id: &SessionId,
        state: SessionRealtimeTranscriptState,
    ) -> Result<Self, RealtimeTranscriptSidecarError> {
        let state = realtime_transcript_revision::restore_realtime_transcript_state(state)?;
        let snapshot = RealtimeTranscriptSidecarRecord::SnapshotV1 {
            reason: RealtimeTranscriptSnapshotReasonV1::Activation0_8_10,
            base_event_count: 0,
            state: state.clone(),
        };
        let pending_event = serialize_record(&snapshot)?;
        Ok(Self {
            state: Arc::new(state),
            present: true,
            acknowledged_prefix: ComponentEventPrefixAuthority::empty(
                session_id.clone(),
                SessionComponentKind::Realtime,
            ),
            pending_events: vec![pending_event],
        })
    }

    #[must_use]
    pub(crate) fn state(&self) -> &SessionRealtimeTranscriptState {
        self.state.as_ref()
    }

    #[must_use]
    pub(crate) fn whole_blob_projection(&self) -> Option<&SessionRealtimeTranscriptState> {
        self.present.then_some(self.state.as_ref())
    }

    #[must_use]
    pub(crate) fn acknowledged_prefix(&self) -> &ComponentEventPrefixAuthority {
        &self.acknowledged_prefix
    }

    #[must_use]
    pub(crate) fn is_pristine(&self) -> bool {
        !self.present
            && self.acknowledged_prefix.event_count() == 0
            && self.pending_events.is_empty()
    }

    pub(crate) fn successor_prefix(
        &self,
    ) -> Result<ComponentEventPrefixAuthority, RealtimeTranscriptSidecarError> {
        self.acknowledged_prefix
            .extend_serialized_events(&self.pending_events)
            .map_err(|error| RealtimeTranscriptSidecarError::Prefix(error.to_string()))
    }

    pub(crate) fn prepare_suffix(
        &self,
    ) -> Result<Option<PreparedComponentEventSuffix>, RealtimeTranscriptSidecarError> {
        if self.pending_events.is_empty() {
            return Ok(None);
        }
        PreparedComponentEventSuffix::prepare(
            self.acknowledged_prefix.clone(),
            self.pending_events.clone(),
        )
        .map(Some)
        .map_err(|error| RealtimeTranscriptSidecarError::Prefix(error.to_string()))
    }

    /// Restore a HeadCanonical projection only after the store has verified
    /// exact row contiguity, canonical bytes, and the expected prefix root.
    pub(crate) fn from_verified_sequence(
        session_id: &SessionId,
        sequence: &VerifiedComponentEventSequence,
    ) -> Result<Self, RealtimeTranscriptSidecarError> {
        if sequence.session_id() != session_id
            || sequence.component() != SessionComponentKind::Realtime
            || sequence.base_seq() != 0
        {
            return Err(RealtimeTranscriptSidecarError::Incoherent(
                "verified realtime sequence has the wrong session, component, or base".to_string(),
            ));
        }
        // The proof-bearing sequence is the only durable ingress to the
        // component reducer; raw store rows cannot reach this closure.
        let state = sequence.replay(
            SessionRealtimeTranscriptState::default(),
            |state, sequence, event| {
                let schema = event.schema_version();
                if !matches!(
                    schema,
                    REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V1
                        | REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V2
                        | REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V3
                        | REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V4
                ) {
                    return Err(RealtimeTranscriptSidecarError::Incoherent(format!(
                        "unsupported realtime event schema {schema}"
                    )));
                }
                let record = event
                    .decode_payload::<RealtimeTranscriptSidecarRecord>(schema)
                    .map_err(|error| RealtimeTranscriptSidecarError::Prefix(error.to_string()))?;
                if record_schema(&record) != schema {
                    return Err(RealtimeTranscriptSidecarError::Incoherent(
                        "realtime event variant does not match schema".to_string(),
                    ));
                }
                apply_record(state, sequence, record)
            },
        )?;
        let state = realtime_transcript_revision::restore_realtime_transcript_state(state)?;
        Ok(Self {
            state: Arc::new(state),
            present: sequence.successor().event_count() > 0,
            acknowledged_prefix: sequence.successor().clone(),
            pending_events: Vec::new(),
        })
    }

    /// Advance the in-memory prefix only after the exact prepared successor is
    /// acknowledged durable.
    pub(crate) fn acknowledge_suffix(
        &mut self,
        prepared: &PreparedComponentEventSuffix,
        committed: &ComponentEventPrefixAuthority,
    ) -> Result<(), RealtimeTranscriptSidecarError> {
        if self.pending_events.is_empty()
            && prepared.component() == SessionComponentKind::Realtime
            && prepared.successor() == committed
            && &self.acknowledged_prefix == committed
        {
            // Reply-loss retry after the exact successor was already adopted.
            // The successor root cryptographically binds the prepared bytes.
            return Ok(());
        }
        if prepared.component() != SessionComponentKind::Realtime
            || prepared.predecessor() != &self.acknowledged_prefix
            || prepared.events() != self.pending_events.as_slice()
            || prepared.successor() != committed
        {
            return Err(RealtimeTranscriptSidecarError::Incoherent(
                "realtime component acknowledgement does not match the parked exact suffix"
                    .to_string(),
            ));
        }
        self.acknowledged_prefix = committed.clone();
        self.pending_events.clear();
        Ok(())
    }

    /// Apply one ordinary provider event and retain its canonical bytes.
    ///
    /// The event is serialized before reducer mutation, so serialization
    /// failure cannot leave an unpersistable in-memory successor.
    pub(crate) fn apply_event(
        &mut self,
        event: RealtimeTranscriptEvent,
    ) -> Result<(RealtimeTranscriptApplyCommit, bool), RealtimeTranscriptSidecarError> {
        self.apply_event_from_channel(event, None)
    }

    pub(crate) fn apply_event_from_channel(
        &mut self,
        event: RealtimeTranscriptEvent,
        channel_id: Option<crate::LiveChannelId>,
    ) -> Result<(RealtimeTranscriptApplyCommit, bool), RealtimeTranscriptSidecarError> {
        let record = if event.context_observation_id().is_some() {
            RealtimeTranscriptSidecarRecord::ObservationEventV3 {
                channel_id: channel_id.clone(),
                event: event.clone(),
            }
        } else {
            match &channel_id {
                Some(channel_id) => RealtimeTranscriptSidecarRecord::ChannelEventV2 {
                    channel_id: channel_id.clone(),
                    event: event.clone(),
                },
                None => RealtimeTranscriptSidecarRecord::EventV1 {
                    event: event.clone(),
                },
            }
        };
        let serialized = serialize_record(&record)?;
        let commit = realtime_transcript_revision::apply_realtime_transcript_event_from_channel(
            Arc::make_mut(&mut self.state),
            event,
            channel_id,
        )?;
        let rejected = user_content_event_rejected(&commit);
        if !rejected {
            self.present = true;
            self.pending_events.push(serialized);
        }
        Ok((commit, !rejected))
    }

    /// Stage the bounded recovery anchor. Exact retries do not mint duplicate
    /// sidecar events.
    pub(crate) fn stage_pending_user_content_blob(
        &mut self,
        pending: PendingRealtimeUserContentBlob,
    ) -> Result<RealtimeUserContentBlobStageDisposition, RealtimeTranscriptSidecarError> {
        let record = RealtimeTranscriptSidecarRecord::PendingUserContentBlobStagedV1 {
            pending: pending.clone(),
        };
        let serialized = serialize_record(&record)?;
        let disposition = realtime_transcript_revision::stage_pending_realtime_user_content_blob(
            Arc::make_mut(&mut self.state),
            pending,
        )?;
        if disposition == RealtimeUserContentBlobStageDisposition::StageNew {
            self.present = true;
            self.pending_events.push(serialized);
        }
        Ok(disposition)
    }

    /// Clear the exact occupied recovery anchor. The record carries both the
    /// slot being removed and the request-relative fact the generated
    /// authority consumed, so replay cannot clear a different value.
    pub(crate) fn clear_invalid_pending_user_content_blob(
        &mut self,
        request: Option<&PendingRealtimeUserContentBlob>,
    ) -> Result<(), RealtimeTranscriptSidecarError> {
        let expected_pending =
            realtime_transcript_revision::pending_realtime_user_content_blob(self.state.as_ref())
                .ok_or_else(|| {
                RealtimeTranscriptSidecarError::Incoherent(
                    "authorized pending-blob clear observed an empty slot".to_string(),
                )
            })?;
        let record = RealtimeTranscriptSidecarRecord::PendingUserContentBlobClearedV1 {
            expected_pending,
            request: request.cloned(),
        };
        let serialized = serialize_record(&record)?;
        realtime_transcript_revision::clear_invalid_pending_realtime_user_content_blob(
            Arc::make_mut(&mut self.state),
            request,
        )?;
        self.present = true;
        self.pending_events.push(serialized);
        Ok(())
    }

    /// Replace the reducer projection after an explicit transcript rewrite or
    /// machine-authorized recovery rebase.
    pub(crate) fn prepare_rebase_snapshot(
        &self,
        state: SessionRealtimeTranscriptState,
        reason: RealtimeTranscriptSnapshotReasonV1,
    ) -> Result<PreparedRealtimeTranscriptRebase, RealtimeTranscriptSidecarError> {
        let state = realtime_transcript_revision::restore_realtime_transcript_state(state)?;
        let base_event_count = self.successor_prefix()?.event_count();
        let record = RealtimeTranscriptSidecarRecord::SnapshotV1 {
            reason,
            base_event_count,
            state: state.clone(),
        };
        let event = serialize_record(&record)?;
        Ok(PreparedRealtimeTranscriptRebase { state, event })
    }

    pub(crate) fn apply_prepared_rebase(&mut self, prepared: PreparedRealtimeTranscriptRebase) {
        self.state = Arc::new(prepared.state);
        self.present = true;
        self.pending_events.push(prepared.event);
    }
}

fn serialize_record(
    record: &RealtimeTranscriptSidecarRecord,
) -> Result<SerializedComponentEvent, RealtimeTranscriptSidecarError> {
    SerializedComponentEvent::canonical_json(record_schema(record), record)
        .map_err(|error| RealtimeTranscriptSidecarError::Prefix(error.to_string()))
}

fn record_schema(record: &RealtimeTranscriptSidecarRecord) -> u16 {
    if record_carries_failed_turn(record) {
        return REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V4;
    }
    match record {
        RealtimeTranscriptSidecarRecord::ObservationEventV3 { .. } => {
            REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V3
        }
        RealtimeTranscriptSidecarRecord::SnapshotV1 { state, .. }
            if state.has_context_observations() =>
        {
            REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V3
        }
        RealtimeTranscriptSidecarRecord::ChannelEventV2 { .. } => {
            REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V2
        }
        RealtimeTranscriptSidecarRecord::SnapshotV1 { state, .. }
            if state.has_channel_origins() =>
        {
            REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V2
        }
        _ => REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V1,
    }
}

fn record_carries_failed_turn(record: &RealtimeTranscriptSidecarRecord) -> bool {
    match record {
        RealtimeTranscriptSidecarRecord::EventV1 { event }
        | RealtimeTranscriptSidecarRecord::ChannelEventV2 { event, .. }
        | RealtimeTranscriptSidecarRecord::ObservationEventV3 { event, .. } => matches!(
            event.payload(),
            RealtimeTranscriptEvent::AssistantTurnFailed { .. }
        ),
        RealtimeTranscriptSidecarRecord::SnapshotV1 { .. }
        | RealtimeTranscriptSidecarRecord::PendingUserContentBlobStagedV1 { .. }
        | RealtimeTranscriptSidecarRecord::PendingUserContentBlobClearedV1 { .. } => false,
    }
}

fn apply_record(
    state: &mut SessionRealtimeTranscriptState,
    sequence: u64,
    record: RealtimeTranscriptSidecarRecord,
) -> Result<(), RealtimeTranscriptSidecarError> {
    match record {
        RealtimeTranscriptSidecarRecord::SnapshotV1 {
            reason,
            base_event_count,
            state: snapshot,
        } => {
            if base_event_count != sequence {
                return Err(RealtimeTranscriptSidecarError::Incoherent(format!(
                    "realtime snapshot declares base event {base_event_count} but occupies sequence {sequence}"
                )));
            }
            if reason == RealtimeTranscriptSnapshotReasonV1::Activation0_8_10 && sequence != 0 {
                return Err(RealtimeTranscriptSidecarError::Incoherent(
                    "0.8.10 realtime activation snapshot must be the first component event"
                        .to_string(),
                ));
            }
            *state = realtime_transcript_revision::restore_realtime_transcript_state(snapshot)?;
        }
        RealtimeTranscriptSidecarRecord::EventV1 { event } => {
            if event.context_observation_id().is_some() {
                return Err(RealtimeTranscriptSidecarError::Incoherent(
                    "schema V1 cannot carry observation provenance".into(),
                ));
            }
            let commit =
                realtime_transcript_revision::apply_realtime_transcript_event(state, event)?;
            if user_content_event_rejected(&commit) {
                return Err(RealtimeTranscriptSidecarError::Incoherent(
                    "durable realtime event is one the producer reducer rejects".to_string(),
                ));
            }
        }
        RealtimeTranscriptSidecarRecord::ChannelEventV2 { channel_id, event } => {
            if event.context_observation_id().is_some() {
                return Err(RealtimeTranscriptSidecarError::Incoherent(
                    "schema V2 cannot carry observation provenance".into(),
                ));
            }
            let commit =
                realtime_transcript_revision::apply_realtime_transcript_event_from_channel(
                    state,
                    event,
                    Some(channel_id),
                )?;
            if user_content_event_rejected(&commit) {
                return Err(RealtimeTranscriptSidecarError::Incoherent(
                    "durable channel realtime event was rejected".to_string(),
                ));
            }
        }
        RealtimeTranscriptSidecarRecord::ObservationEventV3 { channel_id, event } => {
            if event.context_observation_id().is_none() {
                return Err(RealtimeTranscriptSidecarError::Incoherent(
                    "schema V3 observation event has no provenance identifier".into(),
                ));
            }
            let commit =
                realtime_transcript_revision::apply_realtime_transcript_event_from_channel(
                    state, event, channel_id,
                )?;
            if user_content_event_rejected(&commit) {
                return Err(RealtimeTranscriptSidecarError::Incoherent(
                    "durable observed event was rejected".into(),
                ));
            }
        }
        RealtimeTranscriptSidecarRecord::PendingUserContentBlobStagedV1 { pending } => {
            let disposition =
                realtime_transcript_revision::stage_pending_realtime_user_content_blob(
                    state, pending,
                )?;
            if disposition != RealtimeUserContentBlobStageDisposition::StageNew {
                return Err(RealtimeTranscriptSidecarError::Incoherent(
                    "durable pending-blob stage does not create a new exact slot".to_string(),
                ));
            }
        }
        RealtimeTranscriptSidecarRecord::PendingUserContentBlobClearedV1 {
            expected_pending,
            request,
        } => {
            if realtime_transcript_revision::pending_realtime_user_content_blob(state)
                != Some(expected_pending)
            {
                return Err(RealtimeTranscriptSidecarError::Incoherent(
                    "durable pending-blob clear does not name the occupied exact slot".to_string(),
                ));
            }
            realtime_transcript_revision::clear_invalid_pending_realtime_user_content_blob(
                state,
                request.as_ref(),
            )?;
        }
    }
    Ok(())
}

fn user_content_event_rejected(commit: &RealtimeTranscriptApplyCommit) -> bool {
    matches!(
        commit.outcome.user_content.as_ref(),
        Some(
            RealtimeUserContentApplyOutcome::RejectedInvalidIdentity { .. }
                | RealtimeUserContentApplyOutcome::RejectedUnmaterializedPredecessor { .. }
                | RealtimeUserContentApplyOutcome::RejectedConflict { .. }
        )
    )
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::realtime_transcript::RealtimeTranscriptRole;
    use crate::session_component_sidecar::{
        StoredComponentEventRow, VerifiedComponentEventSequence,
    };

    fn acknowledge_pending(projection: &mut SessionRealtimeTranscriptProjection) {
        let prepared = projection
            .prepare_suffix()
            .expect("prepare")
            .expect("non-empty suffix");
        let successor = prepared.successor().clone();
        projection
            .acknowledge_suffix(&prepared, &successor)
            .expect("acknowledge exact suffix");
    }

    fn verified_sequence(
        prefix: ComponentEventPrefixAuthority,
        events: &[SerializedComponentEvent],
    ) -> VerifiedComponentEventSequence {
        let rows = events
            .iter()
            .enumerate()
            .map(|(offset, event)| {
                StoredComponentEventRow::new(offset as u64, event.bytes().to_vec())
            })
            .collect();
        VerifiedComponentEventSequence::verify_full(prefix, rows).expect("verify full")
    }

    fn pending_blob(key: &str, item_id: &str) -> PendingRealtimeUserContentBlob {
        let media_type = "image/png".to_string();
        PendingRealtimeUserContentBlob {
            idempotency_key: key.to_string(),
            item_id: item_id.to_string(),
            previous_item_id: None,
            content_index: 0,
            blob_id: crate::blob::content_blob_id(&media_type, "sidecar-test-image"),
            media_type,
        }
    }

    #[test]
    fn discarded_delta_duplicate_is_persisted_and_verified_replayed() {
        let session_id = SessionId::new();
        let delta = RealtimeTranscriptEvent::AssistantTextDelta {
            response_id: "discarded-response".into(),
            delta_id: "same-delta".into(),
            item_id: "discarded-item".into(),
            previous_item_id: None,
            content_index: 0,
            delta: "discarded text".into(),
        };
        let mut producer = SessionRealtimeTranscriptProjection::empty(&session_id);
        producer.apply_event(delta.clone()).expect("initial delta");
        producer
            .apply_event(RealtimeTranscriptEvent::AssistantTurnFailed {
                response_id: "discarded-response".into(),
            })
            .expect("discard response");
        let before = serde_json::to_value(producer.state()).expect("state before duplicate");

        // Construct the exact three durable records before checking the live
        // append path. Running this regression with the pre-fix authority
        // fails at verified replay of the third record, demonstrating the
        // rollback incompatibility (the row format itself is unchanged).
        let mut events = producer.pending_events.clone();
        assert_eq!(events.len(), 2);
        events.push(
            serialize_record(&RealtimeTranscriptSidecarRecord::EventV1 {
                event: delta.clone(),
            })
            .expect("duplicate record"),
        );
        let prefix = producer
            .acknowledged_prefix
            .extend_serialized_events(&events)
            .expect("durable prefix");
        let sequence = verified_sequence(prefix, &events);
        let replayed =
            SessionRealtimeTranscriptProjection::from_verified_sequence(&session_id, &sequence)
                .expect("same-version verified replay accepts the persisted discarded duplicate");
        assert_eq!(
            serde_json::to_value(replayed.state()).expect("replayed state"),
            before
        );
        assert_eq!(replayed.acknowledged_prefix().event_count(), 3);

        let (commit, persisted) = producer.apply_event(delta).expect("duplicate is a no-op");
        assert!(persisted, "accepted duplicates are recorded by the sidecar");
        assert!(commit.messages.is_empty());
        assert_eq!(commit.outcome, Default::default());
        assert_eq!(
            producer.pending_events, events,
            "the producer appends exactly the replayed record"
        );
        assert_eq!(
            serde_json::to_value(producer.state()).expect("producer state"),
            before
        );
    }

    #[test]
    fn channel_origin_survives_verified_sidecar_replay_until_deferred_materialization() {
        let session_id = SessionId::new();
        let channel = crate::LiveChannelId::new("channel-for-pending-user");
        let mut producer = SessionRealtimeTranscriptProjection::empty(&session_id);
        let (pending, _) = producer
            .apply_event_from_channel(
                RealtimeTranscriptEvent::UserTranscriptFinal {
                    item_id: "later-user".to_string(),
                    previous_item_id: Some("earlier-user".to_string()),
                    content_index: 0,
                    text: "held text".to_string(),
                },
                Some(channel.clone()),
            )
            .expect("record pending origin");
        assert!(pending.messages.is_empty());
        let suffix = producer
            .prepare_suffix()
            .expect("prepare attributed suffix")
            .expect("attributed events are pending");
        assert_eq!(
            suffix.events()[0].schema_version(),
            REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V2
        );
        assert!(
            suffix.events()[0]
                .decode_payload::<RealtimeTranscriptSidecarRecord>(
                    REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V1,
                )
                .is_err(),
            "an old schema reader must reject attributed event bytes"
        );
        let verified = verified_sequence(suffix.successor().clone(), suffix.events());
        let mut restored =
            SessionRealtimeTranscriptProjection::from_verified_sequence(&session_id, &verified)
                .expect("replay attributed sidecar");
        let (released, _) = restored
            .apply_event(RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "earlier-user".to_string(),
                previous_item_id: None,
                content_index: 0,
                text: "unscoped predecessor".to_string(),
            })
            .expect("release the deferred user item");
        assert_eq!(released.messages.len(), 2);
        assert!(released.messages[0].source_channel.is_none());
        assert_eq!(released.messages[1].source_channel.as_ref(), Some(&channel));
        assert!(
            released
                .messages
                .iter()
                .all(|row| row.context_observation_id.is_none()),
            "V1/V2 rows carry NoClaim, never an inferred ordinal"
        );
    }

    #[test]
    fn observation_v3_survives_replay_and_deferred_user_materialization() {
        let session_id = SessionId::new();
        let channel = crate::LiveChannelId::new("observed-user");
        let observation = crate::LiveContextObservationId::new("lease-scope", channel.clone());
        let mut producer = SessionRealtimeTranscriptProjection::empty(&session_id);
        let (pending, _) = producer
            .apply_event(
                RealtimeTranscriptEvent::UserTranscriptFinal {
                    item_id: "later".into(),
                    previous_item_id: Some("before".into()),
                    content_index: 0,
                    text: "pre-cut correction".into(),
                }
                .with_context_observation(Some(observation.clone())),
            )
            .expect("record opaque source before deferred materialization");
        assert!(pending.messages.is_empty());
        let suffix = producer.prepare_suffix().expect("prepare").expect("suffix");
        assert_eq!(
            suffix.events()[0].schema_version(),
            REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V3
        );
        assert!(
            suffix.events()[0]
                .decode_payload::<RealtimeTranscriptSidecarRecord>(
                    REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V2
                )
                .is_err()
        );
        let verified = verified_sequence(suffix.successor().clone(), suffix.events());
        let mut restored =
            SessionRealtimeTranscriptProjection::from_verified_sequence(&session_id, &verified)
                .expect("V3 replay");
        let (released, _) = restored
            .apply_event(RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "before".into(),
                previous_item_id: None,
                content_index: 0,
                text: "legacy prerequisite".into(),
            })
            .expect("release after external ACK cut without knowing it in Core");
        assert!(released.messages[0].context_observation_id.is_none());
        assert_eq!(
            released.messages[1].context_observation_id.as_ref(),
            Some(&observation)
        );
        assert_eq!(released.messages[1].source_channel.as_ref(), Some(&channel));
    }

    #[test]
    fn observed_assistant_snapshot_retains_source_through_deferred_replay() {
        let session_id = SessionId::new();
        let channel = crate::LiveChannelId::new("observed-assistant");
        let observation = crate::LiveContextObservationId::new("scope", channel.clone());
        let interaction_id = crate::InteractionId::new();
        let mut producer = SessionRealtimeTranscriptProjection::empty(&session_id);
        for event in [
            RealtimeTranscriptEvent::ContextObservationBound {
                channel_id: channel.clone(),
                item_id: "assistant".into(),
                observation_id: observation.clone(),
            },
            RealtimeTranscriptEvent::ItemObserved {
                item_id: "assistant".into(),
                previous_item_id: Some("before".into()),
                role: RealtimeTranscriptRole::Assistant,
                response_id: Some("response".into()),
            },
            RealtimeTranscriptEvent::AssistantPlaybackTargetAdmitted {
                channel_id: channel.to_string(),
                interaction_id,
                response_id: "response".into(),
                item_id: "assistant".into(),
                content_index: 0,
            },
            RealtimeTranscriptEvent::AssistantUnmeasuredSnapshotCommitted {
                channel_id: channel.to_string(),
                interaction_id,
                response_id: "response".into(),
                item_id: "assistant".into(),
                content_index: 0,
                text: "observed speech".into(),
                evidence: crate::LiveAssistantPlaybackEvidence::ProviderManagedUnmeasured(
                    "observed speech".into(),
                ),
            },
        ] {
            assert!(
                producer
                    .apply_event(event)
                    .expect("stage assistant source")
                    .0
                    .messages
                    .is_empty()
            );
        }
        let suffix = producer.prepare_suffix().expect("prepare").expect("suffix");
        let verified = verified_sequence(suffix.successor().clone(), suffix.events());
        let mut restored =
            SessionRealtimeTranscriptProjection::from_verified_sequence(&session_id, &verified)
                .expect("replay assistant source");
        let (released, _) = restored
            .apply_event(RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "before".into(),
                previous_item_id: None,
                content_index: 0,
                text: "prerequisite".into(),
            })
            .expect("release deferred assistant");
        assert_eq!(released.messages.len(), 2);
        assert_eq!(
            released.messages[1].context_observation_id.as_ref(),
            Some(&observation)
        );
        assert!(
            matches!(&released.messages[1].message, crate::Message::BlockAssistant(message)
            if message.stop_reason.is_none() && matches!(&message.blocks[0],
                crate::AssistantBlock::Transcript { source: crate::TranscriptSource::SpokenUnmeasured, .. }))
        );
    }

    #[test]
    fn legacy_sidecar_records_cannot_smuggle_observation_claims() {
        let channel = crate::LiveChannelId::new("legacy");
        let event = RealtimeTranscriptEvent::UserTranscriptFinal {
            item_id: "user".into(),
            previous_item_id: None,
            content_index: 0,
            text: "data".into(),
        }
        .with_context_observation(Some(crate::LiveContextObservationId::new(
            "scope",
            channel.clone(),
        )));
        for record in [
            RealtimeTranscriptSidecarRecord::EventV1 {
                event: event.clone(),
            },
            RealtimeTranscriptSidecarRecord::ChannelEventV2 {
                channel_id: channel,
                event,
            },
        ] {
            assert!(
                apply_record(&mut SessionRealtimeTranscriptState::default(), 0, record).is_err()
            );
        }
    }

    #[test]
    fn opaque_item_binding_rejects_reassignment_and_legacy_relabeling() {
        let channel = crate::LiveChannelId::new("binding");
        let id = crate::LiveContextObservationId::new("scope", channel.clone());
        let other = crate::LiveContextObservationId::new("scope", channel.clone());
        let mut projection = SessionRealtimeTranscriptProjection::empty(&SessionId::new());
        let bind = |item: &str, observation_id| RealtimeTranscriptEvent::ContextObservationBound {
            channel_id: channel.clone(),
            item_id: item.into(),
            observation_id,
        };
        projection
            .apply_event(bind("tracked", id.clone()))
            .expect("first binding");
        projection
            .apply_event(bind("tracked", id.clone()))
            .expect("same binding replay");
        assert!(
            projection
                .apply_event(bind("tracked", other.clone()))
                .is_err()
        );
        let (commit, _) = projection
            .apply_event(RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "tracked".into(),
                previous_item_id: None,
                content_index: 0,
                text: "data".into(),
            })
            .expect("materialize original source");
        assert_eq!(
            commit.messages[0].context_observation_id.as_ref(),
            Some(&id)
        );
        projection
            .apply_event(RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "legacy".into(),
                previous_item_id: None,
                content_index: 0,
                text: "legacy".into(),
            })
            .expect("legacy materialization");
        assert!(
            projection.apply_event(bind("legacy", other)).is_err(),
            "NoClaim cannot be retroactively upgraded"
        );
    }

    #[test]
    fn assistant_target_and_provenance_are_one_atomic_event() {
        let mut session = crate::Session::with_id(SessionId::new());
        let channel = crate::LiveChannelId::new("atomic-target");
        let interaction = crate::InteractionId::new();
        let id = crate::LiveContextObservationId::new("scope", channel.clone());
        let target = session
            .admit_live_assistant_playback_target_with_context_observation(
                &channel,
                interaction,
                "response",
                "item",
                0,
                Some(id.clone()),
            )
            .expect("atomic admission");
        assert_eq!(target.context_observation_id(), Some(&id));
        assert!(session.messages().is_empty());
        let before = serde_json::to_vec(&session).expect("before");
        assert!(
            session
                .admit_live_assistant_playback_target_with_context_observation(
                    &channel,
                    interaction,
                    "response",
                    "item",
                    0,
                    Some(crate::LiveContextObservationId::new(
                        "scope",
                        channel.clone()
                    )),
                )
                .is_err(),
            "replay cannot replace source identity"
        );
        assert_eq!(serde_json::to_vec(&session).expect("after"), before);
        let replay = session
            .admit_live_assistant_playback_target_with_context_observation(
                &channel,
                interaction,
                "response",
                "item",
                0,
                Some(id.clone()),
            )
            .expect("exact replay");
        assert_eq!(replay.context_observation_id(), Some(&id));
    }

    #[test]
    fn rejected_target_does_not_leave_a_new_provenance_binding() {
        let channel = crate::LiveChannelId::new("atomic-rejection");
        let mut projection = SessionRealtimeTranscriptProjection::empty(&SessionId::new());
        let target = RealtimeTranscriptEvent::AssistantPlaybackTargetAdmitted {
            channel_id: channel.to_string(),
            interaction_id: crate::InteractionId::new(),
            response_id: "response".into(),
            item_id: "item".into(),
            content_index: 0,
        };
        projection
            .apply_event(target.clone())
            .expect("legacy target");
        assert!(!projection.state().has_context_observations());
        assert!(
            projection
                .apply_event(target.with_context_observation(Some(
                    crate::LiveContextObservationId::new("scope", channel),
                )))
                .is_err(),
            "an exposed NoClaim target cannot be retroactively stamped"
        );
        assert!(
            !projection.state().has_context_observations(),
            "failed compound event rolls back its new metadata"
        );
    }

    #[test]
    fn canonical_origin_roundtrips_opaque_id_and_keeps_legacy_none() {
        let session_id = SessionId::new();
        let channel = crate::LiveChannelId::new("origin");
        let observation = crate::LiveContextObservationId::new("scope", channel.clone());
        let mut session = crate::Session::with_id(session_id.clone());
        session.append_realtime_transcript_event(
            RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "user".into(),
                previous_item_id: None,
                content_index: 0,
                text: "source".into(),
            }
            .with_context_observation(Some(observation.clone())),
        );
        let bytes = serde_json::to_vec(&session).expect("serialize");
        let restored: crate::Session = serde_json::from_slice(&bytes).expect("restore");
        let crate::Message::User(user) = &restored.messages()[0] else {
            panic!("user row")
        };
        let origin = user.identity.realtime_origin.as_ref().expect("origin");
        assert!(origin.matches(&session_id, &channel, 1));
        assert_eq!(origin.context_observation_id(), Some(&observation));
        let legacy: crate::types::RealtimeMessageOrigin =
            serde_json::from_value(serde_json::json!({
                "session_id": session_id, "channel_id": channel, "canonical_row_sequence": 1
            }))
            .expect("legacy origin");
        assert!(legacy.context_observation_id().is_none());
    }

    #[test]
    fn distinct_assistant_observations_do_not_coalesce_across_source_items() {
        let channel = crate::LiveChannelId::new("assistant-items");
        for tracked in [false, true] {
            let mut projection = SessionRealtimeTranscriptProjection::empty(&SessionId::new());
            let first = crate::LiveContextObservationId::new("scope", channel.clone());
            let second = crate::LiveContextObservationId::new("scope", channel.clone());
            for (item, text, id) in [
                ("a", "first", first.clone()),
                ("b", "second", second.clone()),
            ] {
                projection
                    .apply_event(
                        RealtimeTranscriptEvent::AssistantTranscriptDelta {
                            response_id: "same-response".into(),
                            delta_id: item.into(),
                            item_id: item.into(),
                            previous_item_id: None,
                            content_index: 0,
                            delta: text.into(),
                        }
                        .with_context_observation(tracked.then_some(id)),
                    )
                    .expect("delta");
            }
            let (commit, _) = projection
                .apply_event(RealtimeTranscriptEvent::AssistantTurnCompleted {
                    response_id: "same-response".into(),
                    stop_reason: crate::StopReason::EndTurn,
                    usage: crate::TurnUsage::host_declared(
                        crate::Provider::OpenAI,
                        "test",
                        crate::Usage::default(),
                    ),
                })
                .expect("materialize");
            if tracked {
                assert_eq!(commit.messages.len(), 2);
                assert_eq!(
                    commit.messages[0].context_observation_id.as_ref(),
                    Some(&first)
                );
                assert_eq!(
                    commit.messages[1].context_observation_id.as_ref(),
                    Some(&second)
                );
            } else {
                assert_eq!(commit.messages.len(), 1, "legacy grouping is unchanged");
                assert!(commit.messages[0].context_observation_id.is_none());
            }
        }
    }

    #[test]
    fn ordinary_event_suffix_contains_only_new_typed_event() {
        let session_id = SessionId::new();
        let mut projection = SessionRealtimeTranscriptProjection::from_inline_snapshot(
            &session_id,
            SessionRealtimeTranscriptState::default(),
        )
        .expect("activation snapshot");
        acknowledge_pending(&mut projection);

        let _ = projection
            .apply_event(RealtimeTranscriptEvent::ItemObserved {
                item_id: "item-1".to_string(),
                previous_item_id: None,
                role: RealtimeTranscriptRole::User,
                response_id: None,
            })
            .expect("apply ordinary event");
        let suffix = projection
            .prepare_suffix()
            .expect("prepare")
            .expect("one event");
        assert_eq!(suffix.base_seq(), 1);
        assert_eq!(suffix.events().len(), 1);
        assert!(matches!(
            suffix.events()[0]
                .decode_payload::<RealtimeTranscriptSidecarRecord>(
                    REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V1
                )
                .expect("decode"),
            RealtimeTranscriptSidecarRecord::EventV1 {
                event: RealtimeTranscriptEvent::ItemObserved { .. }
            }
        ));
    }

    #[test]
    fn verified_exact_rows_rebuild_projection_and_prefix() {
        let session_id = SessionId::new();
        let mut producer = SessionRealtimeTranscriptProjection::from_inline_snapshot(
            &session_id,
            SessionRealtimeTranscriptState::default(),
        )
        .expect("activation snapshot");
        let _ = producer
            .apply_event(RealtimeTranscriptEvent::ItemObserved {
                item_id: "item-1".to_string(),
                previous_item_id: None,
                role: RealtimeTranscriptRole::User,
                response_id: None,
            })
            .expect("event");
        let prepared = producer.prepare_suffix().expect("prepare").expect("suffix");
        let verified = verified_sequence(prepared.successor().clone(), prepared.events());
        let restored =
            SessionRealtimeTranscriptProjection::from_verified_sequence(&session_id, &verified)
                .expect("restore");
        assert_eq!(
            restored.acknowledged_prefix(),
            prepared.successor(),
            "materialization must retain the exact proved root"
        );
        assert!(
            restored.prepare_suffix().expect("prepare").is_none(),
            "materialized durable rows leave no pending suffix"
        );
    }

    #[test]
    fn exact_pending_blob_retry_does_not_append_duplicate_event() {
        let session_id = SessionId::new();
        let mut projection = SessionRealtimeTranscriptProjection::empty(&session_id);
        let pending = pending_blob("image-key", "item-image");
        assert_eq!(
            projection
                .stage_pending_user_content_blob(pending.clone())
                .expect("stage"),
            RealtimeUserContentBlobStageDisposition::StageNew
        );
        assert_eq!(
            projection
                .stage_pending_user_content_blob(pending)
                .expect("reuse"),
            RealtimeUserContentBlobStageDisposition::ReuseExact
        );
        let suffix = projection
            .prepare_suffix()
            .expect("prepare")
            .expect("stage event");
        assert_eq!(suffix.events().len(), 1);
    }

    #[test]
    fn exact_acknowledgement_retry_is_idempotent_but_different_retry_fails() {
        let session_id = SessionId::new();
        let mut projection = SessionRealtimeTranscriptProjection::empty(&session_id);
        let _ = projection
            .apply_event(RealtimeTranscriptEvent::ItemObserved {
                item_id: "item-1".to_string(),
                previous_item_id: None,
                role: RealtimeTranscriptRole::User,
                response_id: None,
            })
            .expect("event");
        let prepared = projection
            .prepare_suffix()
            .expect("prepare")
            .expect("suffix");
        let committed = prepared.successor().clone();
        projection
            .acknowledge_suffix(&prepared, &committed)
            .expect("first acknowledgement");
        projection
            .acknowledge_suffix(&prepared, &committed)
            .expect("reply-loss retry of exact acknowledgement");

        let different =
            ComponentEventPrefixAuthority::empty(session_id, SessionComponentKind::Realtime);
        assert!(
            projection
                .acknowledge_suffix(&prepared, &different)
                .is_err(),
            "a different committed successor must not be laundered as a retry"
        );
    }

    #[test]
    fn failed_turn_round_trips_under_schema_v4() {
        let session_id = SessionId::new();
        let mut producer = SessionRealtimeTranscriptProjection::empty(&session_id);
        let _ = producer
            .apply_event(RealtimeTranscriptEvent::AssistantTranscriptDelta {
                response_id: "resp_failed".to_string(),
                delta_id: "delta_failed".to_string(),
                item_id: "item_failed".to_string(),
                previous_item_id: None,
                content_index: 0,
                delta: "partial speech".to_string(),
            })
            .expect("stage speech");
        let _ = producer
            .apply_event(RealtimeTranscriptEvent::AssistantTurnFailed {
                response_id: "resp_failed".to_string(),
            })
            .expect("record the failure");
        let suffix = producer.prepare_suffix().expect("prepare").expect("suffix");
        assert_eq!(
            suffix.events()[0].schema_version(),
            REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V1
        );
        assert_eq!(
            suffix.events()[1].schema_version(),
            REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V4
        );
        assert!(
            suffix.events()[1]
                .decode_payload::<RealtimeTranscriptSidecarRecord>(
                    REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V3
                )
                .is_err(),
            "a schema 3 reader must refuse a failed-turn record"
        );
        let verified = verified_sequence(suffix.successor().clone(), suffix.events());
        let restored =
            SessionRealtimeTranscriptProjection::from_verified_sequence(&session_id, &verified)
                .expect("schema 4 replay");
        assert!(
            realtime_transcript_revision::in_flight_realtime_assistant_response_ids(
                restored.state()
            )
            .is_empty(),
            "the replayed failure still discards the response"
        );
    }

    /// #1883: a failed response discards what it staged and removes no
    /// completion, so the row a playback snapshot already committed for it
    /// stays, and the state restores both live and from its replay. A failed
    /// response that also removed the completion would leave that row
    /// without the completion it was materialized from, and restore would
    /// refuse the state.
    #[test]
    fn a_failed_response_keeps_the_row_its_playback_snapshot_committed() {
        let session_id = SessionId::new();
        let channel_id = "snapshot-then-failure".to_string();
        let interaction_id = crate::InteractionId::new();
        let mut producer = SessionRealtimeTranscriptProjection::empty(&session_id);
        for event in [
            RealtimeTranscriptEvent::AssistantTranscriptDelta {
                response_id: "resp_failed".to_string(),
                delta_id: "delta_failed".to_string(),
                item_id: "item_failed".to_string(),
                previous_item_id: None,
                content_index: 0,
                delta: "the first part, and then more".to_string(),
            },
            RealtimeTranscriptEvent::AssistantPlaybackTargetAdmitted {
                channel_id: channel_id.clone(),
                interaction_id,
                response_id: "resp_failed".to_string(),
                item_id: "item_failed".to_string(),
                content_index: 0,
            },
            RealtimeTranscriptEvent::AssistantPlaybackSnapshotCommitted {
                channel_id: channel_id.clone(),
                interaction_id,
                response_id: "resp_failed".to_string(),
                item_id: "item_failed".to_string(),
                content_index: 0,
                text: "the first part".to_string(),
                evidence: crate::LiveAssistantPlaybackEvidence::CallerConfirmedSnapshot(
                    "the first part".to_string(),
                ),
            },
            RealtimeTranscriptEvent::AssistantPlaybackTargetResolved {
                channel_id,
                interaction_id,
                response_id: "resp_failed".to_string(),
                item_id: "item_failed".to_string(),
                content_index: 0,
            },
            RealtimeTranscriptEvent::AssistantTurnFailed {
                response_id: "resp_failed".to_string(),
            },
        ] {
            let _ = producer.apply_event(event).expect("apply");
        }
        let committed_row = |state: &SessionRealtimeTranscriptState| {
            let state = serde_json::to_value(state).expect("serialize the transcript state");
            let item = &state["items"]["item_failed"];
            item["materialized"] == serde_json::json!(true)
                && item["content_segments"]["0"] == serde_json::json!("the first part")
        };
        assert!(committed_row(producer.state()), "the snapshot row stays");
        realtime_transcript_revision::restore_realtime_transcript_state(producer.state().clone())
            .expect("the state with the failed response restores");
        let suffix = producer.prepare_suffix().expect("prepare").expect("suffix");
        let verified = verified_sequence(suffix.successor().clone(), suffix.events());
        let restored =
            SessionRealtimeTranscriptProjection::from_verified_sequence(&session_id, &verified)
                .expect("the replay restores");
        assert!(
            committed_row(restored.state()),
            "the replayed snapshot row stays"
        );
    }

    #[test]
    fn failed_turn_stamped_with_schema_v3_is_refused() {
        let session_id = SessionId::new();
        let mis_stamped = SerializedComponentEvent::canonical_json(
            REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V3,
            &RealtimeTranscriptSidecarRecord::EventV1 {
                event: RealtimeTranscriptEvent::AssistantTurnFailed {
                    response_id: "resp_failed".to_string(),
                },
            },
        )
        .expect("serialize a mis-stamped record");
        let crafted = PreparedComponentEventSuffix::prepare(
            ComponentEventPrefixAuthority::empty(
                session_id.clone(),
                SessionComponentKind::Realtime,
            ),
            vec![mis_stamped],
        )
        .expect("syntactically valid sequence");
        let verified = verified_sequence(crafted.successor().clone(), crafted.events());
        let refused =
            SessionRealtimeTranscriptProjection::from_verified_sequence(&session_id, &verified);
        assert!(
            matches!(
                refused,
                Err(RealtimeTranscriptSidecarError::Incoherent(ref message))
                    if message.contains("does not match schema")
            ),
            "{refused:?}"
        );
    }

    /// A realtime projection with a staged spoken assistant transcript: its
    /// item keys the text by content index.
    fn state_with_staged_text(session_id: &SessionId) -> SessionRealtimeTranscriptState {
        let mut live = SessionRealtimeTranscriptProjection::empty(session_id);
        let _ = live
            .apply_event(RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "user".to_string(),
                previous_item_id: None,
                content_index: 0,
                text: "hello".to_string(),
            })
            .expect("user turn");
        let _ = live
            .apply_event(RealtimeTranscriptEvent::AssistantTranscriptDelta {
                response_id: "resp".to_string(),
                delta_id: "delta-1".to_string(),
                item_id: "assistant".to_string(),
                previous_item_id: Some("user".to_string()),
                content_index: 0,
                delta: "partial answer".to_string(),
            })
            .expect("staged assistant text");
        let state = live.state().clone();
        assert_eq!(
            realtime_transcript_revision::realtime_assistant_segment_text(
                &state,
                "resp",
                "assistant",
                0
            )
            .as_deref(),
            Some("partial answer")
        );
        state
    }

    /// A snapshot record carries the whole projection, whose items key their
    /// content segments by `u32`. The record is an internally tagged enum, so
    /// replay decodes it through serde's buffered content, where JSON object
    /// keys stay strings. An activation snapshot and a rewrite rebase that
    /// carry staged text both replay, and the text survives.
    #[test]
    fn snapshots_with_text_segments_survive_verified_replay() {
        let session_id = SessionId::new();
        let state = state_with_staged_text(&session_id);
        let mut producer =
            SessionRealtimeTranscriptProjection::from_inline_snapshot(&session_id, state.clone())
                .expect("activation");
        let rebase = producer
            .prepare_rebase_snapshot(state, RealtimeTranscriptSnapshotReasonV1::TranscriptRewrite)
            .expect("rewrite rebase");
        producer.apply_prepared_rebase(rebase);
        let suffix = producer.prepare_suffix().expect("prepare").expect("suffix");
        assert_eq!(suffix.events().len(), 2, "the activation and the rebase");
        let verified = verified_sequence(suffix.successor().clone(), suffix.events());
        let restored =
            SessionRealtimeTranscriptProjection::from_verified_sequence(&session_id, &verified)
                .expect("replay both snapshots");
        assert_eq!(
            realtime_transcript_revision::realtime_assistant_segment_text(
                restored.state(),
                "resp",
                "assistant",
                0
            )
            .as_deref(),
            Some("partial answer")
        );
    }

    /// A snapshot's segment keys decode only in the exact decimal form the
    /// writer produces, so a decoded projection serializes back to the same
    /// bytes.
    #[test]
    fn snapshot_segment_keys_decode_only_in_their_written_form() {
        let session_id = SessionId::new();
        let record = RealtimeTranscriptSidecarRecord::SnapshotV1 {
            reason: RealtimeTranscriptSnapshotReasonV1::TranscriptRewrite,
            base_event_count: 0,
            state: state_with_staged_text(&session_id),
        };
        let written = serde_json::to_value(&record).expect("serialize the record");
        let decoded: RealtimeTranscriptSidecarRecord =
            serde_json::from_value(written.clone()).expect("the written keys decode");
        assert_eq!(
            serde_json::to_value(&decoded).expect("serialize again"),
            written
        );
        let mut renamed = written;
        let segments = renamed["state"]["items"]["assistant"]["content_segments"]
            .as_object_mut()
            .expect("the item's content segments");
        let text = segments.remove("0").expect("segment 0");
        segments.insert("00".to_string(), text);
        assert!(
            serde_json::from_value::<RealtimeTranscriptSidecarRecord>(renamed).is_err(),
            "a key in any other form is refused"
        );
    }

    /// A snapshot event whose item holds all three content-index maps; the
    /// text map's keys sort differently as numbers and as strings. Replay
    /// decodes the stored event's payload through the record's tagged form
    /// (serde's buffered content), and so does a decode straight from text:
    /// both keep every key and value, and serialize back to the exact
    /// canonical event bytes that were stored.
    #[test]
    fn a_snapshot_event_keeps_every_content_index_map_through_its_tagged_decode() {
        const PAYLOAD: &str = concat!(
            r#"{"base_event_count":0,"reason":"transcript_rewrite","state":{"#,
            r#""assistant_completions":{},"first_seen_order":["held"],"items":{"held":{"#,
            r#""content_segments":{"12":"twelfth","2":"second"},"lane":"display","#,
            r#""materialized":false,"previous_item_id":"earlier","ready":false,"#,
            r#""response_id":null,"role":"user","skipped":false,"#,
            r#""user_content_segment_fingerprints":{"0":"fingerprint-0","10":"fingerprint-10"},"#,
            r#""user_content_segments":{"0":[{"blob_id":"#,
            r#""sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","#,
            r#""media_type":"image/png","source":"blob","type":"image"}]}}},"#,
            r#""seen_delta_ids":[]},"type":"snapshot_v1"}"#
        );
        let stored = format!(r#"{{"payload":{PAYLOAD},"schema_version":1}}"#);
        let event = SerializedComponentEvent::from_canonical_bytes(stored.clone().into_bytes())
            .expect("the stored bytes are a canonical event");
        let replayed: RealtimeTranscriptSidecarRecord = event
            .decode_payload(REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V1)
            .expect("the replay decode keeps every content-index key");
        let from_text: RealtimeTranscriptSidecarRecord =
            serde_json::from_str(PAYLOAD).expect("a decode from text keeps them too");
        for decoded in [&replayed, &from_text] {
            let rewritten = SerializedComponentEvent::canonical_json(
                REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V1,
                decoded,
            )
            .expect("serialize the decoded record");
            assert_eq!(
                std::str::from_utf8(rewritten.bytes()).expect("utf-8 event"),
                stored
            );
        }
    }

    #[test]
    fn activation_snapshot_moved_from_sequence_zero_is_rejected() {
        let session_id = SessionId::new();
        let activation = SessionRealtimeTranscriptProjection::from_inline_snapshot(
            &session_id,
            SessionRealtimeTranscriptState::default(),
        )
        .expect("activation");
        let activation_event = activation
            .prepare_suffix()
            .expect("prepare activation")
            .expect("activation suffix")
            .events()[0]
            .clone();

        let mut ordinary = SessionRealtimeTranscriptProjection::empty(&session_id);
        let _ = ordinary
            .apply_event(RealtimeTranscriptEvent::ItemObserved {
                item_id: "item-1".to_string(),
                previous_item_id: None,
                role: RealtimeTranscriptRole::User,
                response_id: None,
            })
            .expect("ordinary event");
        let ordinary_event = ordinary
            .prepare_suffix()
            .expect("prepare ordinary")
            .expect("ordinary suffix")
            .events()[0]
            .clone();
        let moved = PreparedComponentEventSuffix::prepare(
            ComponentEventPrefixAuthority::empty(
                session_id.clone(),
                SessionComponentKind::Realtime,
            ),
            vec![ordinary_event, activation_event],
        )
        .expect("syntactically valid moved sequence");
        let verified = verified_sequence(moved.successor().clone(), moved.events());
        assert!(
            SessionRealtimeTranscriptProjection::from_verified_sequence(&session_id, &verified)
                .is_err(),
            "replay must reject an activation reset moved behind an ordinary event"
        );
    }
}
