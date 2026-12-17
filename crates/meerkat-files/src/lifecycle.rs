//! Production binding of the canonical FileUploadLifecycleMachine.
//! The file store persists the complete generated snapshot (one phase) in
//! the transaction that realizes each admitted step.

pub(crate) use meerkat_machine_schema::catalog::dsl::file_upload_lifecycle::{
    FileUploadLifecycleMachineAuthority, FileUploadLifecycleMachineMutator,
    FileUploadLifecycleMachineState, UploadEffect, UploadEvent, UploadPhase,
};

/// Recover a single upload and return the generated phase for this event.
/// A rejected step grants no write. A replay returns the unchanged snapshot.
pub(crate) fn advance(phase: UploadPhase, event: UploadEvent) -> Option<UploadPhase> {
    let mut owner =
        FileUploadLifecycleMachineAuthority::recover_from_state(FileUploadLifecycleMachineState {
            lifecycle_phase: phase,
        })
        .ok()?;
    let step = FileUploadLifecycleMachineMutator::apply(&mut owner, event).ok()?;
    match step.effects() {
        [UploadEffect::Applied] => Some(owner.state().lifecycle_phase),
        [UploadEffect::Replayed] if owner.state().lifecycle_phase == phase => Some(phase),
        _ => None,
    }
}

#[cfg(feature = "machine-schema-exports")]
pub fn file_upload_lifecycle_schema() -> meerkat_machine_schema::MachineSchema {
    meerkat_machine_schema::catalog::dsl::file_upload_lifecycle_schema_metadata()
        .attach_to(FileUploadLifecycleMachineState::schema())
}

#[cfg(test)]
mod tests {
    use super::{UploadEvent::*, UploadPhase::*, *};

    #[test]
    fn every_persisted_phase_round_trips_and_replays_its_reservation() -> serde_json::Result<()> {
        for phase in [Staging, Verifying, Committed, Cancelled, Expired, Deleted] {
            let recovered = serde_json::from_slice(&serde_json::to_vec(&phase)?)?;
            assert_eq!(recovered, phase);
            assert_eq!(advance(recovered, Reserve), Some(phase));
        }
        assert!(serde_json::from_str::<UploadPhase>(r#""unknown""#).is_err());
        Ok(())
    }

    #[test]
    fn only_frozen_bytes_can_publish_and_only_once() {
        assert_eq!(advance(New, Reserve), Some(Staging));
        assert_eq!(advance(Staging, Append), Some(Staging));
        assert_eq!(advance(Staging, Restart), Some(Staging));
        assert_eq!(advance(Staging, Verify), Some(Verifying));
        assert_eq!(advance(Verifying, Verify), Some(Verifying));
        assert_eq!(advance(Verifying, Publish), Some(Committed));
        assert_eq!(advance(Committed, Verify), Some(Committed));
        for phase in [New, Staging, Committed, Expired, Cancelled, Deleted] {
            assert_eq!(advance(phase, Publish), None);
        }
        for phase in [New, Verifying, Committed, Expired, Cancelled, Deleted] {
            assert_eq!(advance(phase, Restart), None);
            assert_eq!(advance(phase, Append), None);
        }
    }

    #[test]
    fn late_feedback_cannot_revive_a_closed_upload() {
        assert_eq!(advance(Staging, Cancel), Some(Cancelled));
        assert_eq!(advance(Verifying, Cancel), Some(Cancelled));
        assert_eq!(advance(Verifying, Reject), Some(Cancelled));
        assert_eq!(advance(Cancelled, Cancel), Some(Cancelled));
        assert_eq!(advance(Committed, Delete), Some(Deleted));
        for phase in [Staging, Verifying, Committed] {
            assert_eq!(advance(phase, Expire), Some(Expired));
        }
        for phase in [New, Cancelled, Deleted, Expired] {
            assert_eq!(advance(phase, Verify), None);
            assert_eq!(advance(phase, Expire), None);
        }
        for phase in [New, Deleted, Expired, Committed] {
            assert_eq!(advance(phase, Cancel), None);
        }
        for phase in [New, Staging, Verifying, Cancelled, Deleted, Expired] {
            assert_eq!(advance(phase, Delete), None);
        }
        for phase in [New, Staging, Committed, Cancelled, Deleted, Expired] {
            assert_eq!(advance(phase, Reject), None);
        }
    }
}
