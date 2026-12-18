# FileUploadLifecycleMachine Mapping Note

<!-- GENERATED_COVERAGE_START -->
## Generated Coverage
This section is generated from the Rust machine catalog. Do not edit it by hand.

### Machine
- `FileUploadLifecycleMachine`

### Code Anchors
- `file_upload_lifecycle` (machine `FileUploadLifecycleMachine`): `crates/meerkat-files/src/lifecycle.rs` — FileUploadLifecycleMachine owns one upload's phase. advance restores its persisted snapshot and applies exactly one typed storage event.

### Scenarios
- `file_upload_publication` — A reserved upload accepts chunks and restart until verification freezes the bytes. A matching retry resumes verification or replays the committed revision.
- `file_upload_cleanup` — Cancellation, failed verification, expiry and deletion close access. Replaying a reservation keeps the original identity in every recorded phase.

### Transitions
- `BeginUpload`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_publication`
- `ReplayReservationStaging`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_cleanup`
- `ReplayReservationVerifying`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_cleanup`
- `ReplayReservationCommitted`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_cleanup`
- `ReplayReservationCancelled`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_cleanup`
- `ReplayReservationExpired`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_cleanup`
- `ReplayReservationDeleted`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_cleanup`
- `AppendChunk`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_publication`
- `RestartUpload`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_publication`
- `BeginVerification`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_publication`
- `ResumeVerification`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_publication`
- `PublishRevision`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_publication`
- `ReplayReceipt`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_publication`
- `CancelStaging`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_cleanup`
- `CancelVerifying`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_cleanup`
- `ReplayCancellation`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_cleanup`
- `RejectVerification`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_cleanup`
- `ExpireStaging`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_cleanup`
- `ExpireVerifying`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_cleanup`
- `ExpireCommitted`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_cleanup`
- `DeleteRevision`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_cleanup`

### Effects
- `Applied`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_publication`, `file_upload_cleanup`
- `Replayed`
  - anchors: `file_upload_lifecycle`
  - scenarios: `file_upload_publication`, `file_upload_cleanup`

### Invariants
- `(none)`


<!-- GENERATED_COVERAGE_END -->
