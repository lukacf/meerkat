# FileUploadLifecycleMachine

_Generated from the Rust machine catalog. Do not edit by hand._

- Version: `1`
- Rust owner: `self` / `catalog::dsl::file_upload_lifecycle`

## State
- Phase enum: `New | Staging | Verifying | Committed | Cancelled | Expired | Deleted`

## Inputs
- `Reserve`
- `Append`
- `Restart`
- `Verify`
- `Publish`
- `Cancel`
- `Expire`
- `Reject`
- `Delete`

## Signals

## Effects
- `Applied`
- `Replayed`

## Invariants

## Transitions
### `BeginUpload`
- From: `New`
- On: `Reserve`()
- Emits: `Applied`
- To: `Staging`

### `ReplayReservationStaging`
- From: `Staging`
- On: `Reserve`()
- Emits: `Replayed`
- To: `Staging`

### `ReplayReservationVerifying`
- From: `Verifying`
- On: `Reserve`()
- Emits: `Replayed`
- To: `Verifying`

### `ReplayReservationCommitted`
- From: `Committed`
- On: `Reserve`()
- Emits: `Replayed`
- To: `Committed`

### `ReplayReservationCancelled`
- From: `Cancelled`
- On: `Reserve`()
- Emits: `Replayed`
- To: `Cancelled`

### `ReplayReservationExpired`
- From: `Expired`
- On: `Reserve`()
- Emits: `Replayed`
- To: `Expired`

### `ReplayReservationDeleted`
- From: `Deleted`
- On: `Reserve`()
- Emits: `Replayed`
- To: `Deleted`

### `AppendChunk`
- From: `Staging`
- On: `Append`()
- Emits: `Applied`
- To: `Staging`

### `RestartUpload`
- From: `Staging`
- On: `Restart`()
- Emits: `Applied`
- To: `Staging`

### `BeginVerification`
- From: `Staging`
- On: `Verify`()
- Emits: `Applied`
- To: `Verifying`

### `ResumeVerification`
- From: `Verifying`
- On: `Verify`()
- Emits: `Replayed`
- To: `Verifying`

### `PublishRevision`
- From: `Verifying`
- On: `Publish`()
- Emits: `Applied`
- To: `Committed`

### `ReplayReceipt`
- From: `Committed`
- On: `Verify`()
- Emits: `Replayed`
- To: `Committed`

### `CancelStaging`
- From: `Staging`
- On: `Cancel`()
- Emits: `Applied`
- To: `Cancelled`

### `CancelVerifying`
- From: `Verifying`
- On: `Cancel`()
- Emits: `Applied`
- To: `Cancelled`

### `ReplayCancellation`
- From: `Cancelled`
- On: `Cancel`()
- Emits: `Replayed`
- To: `Cancelled`

### `RejectVerification`
- From: `Verifying`
- On: `Reject`()
- Emits: `Applied`
- To: `Cancelled`

### `ExpireStaging`
- From: `Staging`
- On: `Expire`()
- Emits: `Applied`
- To: `Expired`

### `ExpireVerifying`
- From: `Verifying`
- On: `Expire`()
- Emits: `Applied`
- To: `Expired`

### `ExpireCommitted`
- From: `Committed`
- On: `Expire`()
- Emits: `Applied`
- To: `Expired`

### `DeleteRevision`
- From: `Committed`
- On: `Delete`()
- Emits: `Applied`
- To: `Deleted`

## Coverage
### Code Anchors
- `file_upload_lifecycle` (machine `FileUploadLifecycleMachine`): `crates/meerkat-files/src/lifecycle.rs` — FileUploadLifecycleMachine owns one upload's phase. advance restores its persisted snapshot and applies exactly one typed storage event.

### Scenarios
- `file_upload_publication` — A reserved upload accepts chunks and restart until verification freezes the bytes. A matching retry resumes verification or replays the committed revision.
- `file_upload_cleanup` — Cancellation, failed verification, expiry and deletion close access. Replaying a reservation keeps the original identity in every recorded phase.
