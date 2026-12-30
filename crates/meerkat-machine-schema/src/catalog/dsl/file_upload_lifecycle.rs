//! Canonical phase of one file upload, including the life of its published
//! revision. The phase is the entire recoverable state of this machine.
//!
//! The file store contract binds each input to an authenticated upload,
//! attempt and operation. It checks byte counts, quotas and replay identity.
//! Verification is durable intent to freeze those bytes. Its outcomes are
//! Publish (verified digest and current head) or Reject (definitive failure).
//! An interrupted verification stays recoverable via Verify.
//!
//! A replay always preserves the snapshot, even after the content is gone.
//! Only phase changes and enabledness belong here. The store realizes each
//! admitted step in the same transaction as its phase snapshot.

use meerkat_machine_dsl::machine;

machine! {
    machine FileUploadLifecycleMachine {
        version: 1,
        rust: "self" / "catalog::dsl::file_upload_lifecycle",

        state {
            lifecycle_phase: UploadPhase,
        }

        init(New) {}

        // Every recorded phase admits a matching reservation replay. Even a
        // tombstone can return its original upload id without reopening it.
        terminal []

        phase UploadPhase {
            New,
            Staging,
            Verifying,
            Committed,
            Cancelled,
            Expired,
            Deleted,
        }

        input UploadEvent {
            Reserve,
            Append,
            Restart,
            Verify,
            Publish,
            Cancel,
            Expire,
            Reject,
            Delete,
        }

        effect UploadEffect {
            Applied,
            Replayed,
        }

        disposition Applied => local seam SurfaceResultAlignment,
        disposition Replayed => local seam SurfaceResultAlignment,

        transition BeginUpload {
            on input Reserve
            guard { self.lifecycle_phase == Phase::New }
            update {}
            to Staging
            emit Applied
        }

        transition ReplayReservation {
            per_phase [Staging, Verifying, Committed, Cancelled, Expired, Deleted]
            on input Reserve
            update {}
            to Staging
            emit Replayed
        }

        transition AppendChunk {
            on input Append
            guard { self.lifecycle_phase == Phase::Staging }
            update {}
            to Staging
            emit Applied
        }

        transition RestartUpload {
            on input Restart
            guard { self.lifecycle_phase == Phase::Staging }
            update {}
            to Staging
            emit Applied
        }

        transition BeginVerification {
            on input Verify
            guard { self.lifecycle_phase == Phase::Staging }
            update {}
            to Verifying
            emit Applied
        }

        transition ResumeVerification {
            on input Verify
            guard { self.lifecycle_phase == Phase::Verifying }
            update {}
            to Verifying
            emit Replayed
        }

        transition PublishRevision {
            on input Publish
            guard { self.lifecycle_phase == Phase::Verifying }
            update {}
            to Committed
            emit Applied
        }

        transition ReplayReceipt {
            on input Verify
            guard { self.lifecycle_phase == Phase::Committed }
            update {}
            to Committed
            emit Replayed
        }

        transition CancelStaging {
            on input Cancel
            guard { self.lifecycle_phase == Phase::Staging }
            update {}
            to Cancelled
            emit Applied
        }

        transition CancelVerifying {
            on input Cancel
            guard { self.lifecycle_phase == Phase::Verifying }
            update {}
            to Cancelled
            emit Applied
        }

        transition ReplayCancellation {
            on input Cancel
            guard { self.lifecycle_phase == Phase::Cancelled }
            update {}
            to Cancelled
            emit Replayed
        }

        transition RejectVerification {
            on input Reject
            guard { self.lifecycle_phase == Phase::Verifying }
            update {}
            to Cancelled
            emit Applied
        }

        transition ExpireStaging {
            on input Expire
            guard { self.lifecycle_phase == Phase::Staging }
            update {}
            to Expired
            emit Applied
        }

        transition ExpireVerifying {
            on input Expire
            guard { self.lifecycle_phase == Phase::Verifying }
            update {}
            to Expired
            emit Applied
        }

        transition ExpireCommitted {
            on input Expire
            guard { self.lifecycle_phase == Phase::Committed }
            update {}
            to Expired
            emit Applied
        }

        transition DeleteRevision {
            on input Delete
            guard { self.lifecycle_phase == Phase::Committed }
            update {}
            to Deleted
            emit Applied
        }
    }
}

impl serde::Serialize for UploadPhase {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(match self {
            Self::New => "new",
            Self::Staging => "staging",
            Self::Verifying => "verifying",
            Self::Committed => "committed",
            Self::Cancelled => "cancelled",
            Self::Expired => "expired",
            Self::Deleted => "deleted",
        })
    }
}

impl<'de> serde::Deserialize<'de> for UploadPhase {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = <String as serde::Deserialize>::deserialize(deserializer)?;
        match value.as_str() {
            "new" => Ok(Self::New),
            "staging" => Ok(Self::Staging),
            "verifying" => Ok(Self::Verifying),
            "committed" => Ok(Self::Committed),
            "cancelled" => Ok(Self::Cancelled),
            "expired" => Ok(Self::Expired),
            "deleted" => Ok(Self::Deleted),
            _ => Err(serde::de::Error::custom("invalid upload phase")),
        }
    }
}
