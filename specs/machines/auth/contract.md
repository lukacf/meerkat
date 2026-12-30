# AuthMachine

_Generated from the Rust machine catalog. Do not edit by hand._

- Version: `1`
- Rust owner: `self` / `catalog::dsl::auth_machine`

## State
- Phase enum: `Valid | Expiring | Expired | Refreshing | ReauthRequired | Released`
- `expires_at`: `Option<u64>`
- `last_refresh`: `Option<u64>`
- `refresh_attempt`: `u64`
- `credential_present`: `Bool`
- `credential_generation`: `u64`
- `credential_published_at_millis`: `Option<u64>`
- `credential_material_fingerprint`: `Option<String>`
- `oauth_browser_flow_ids`: `Set<String>`
- `oauth_browser_flow_providers`: `Map<String, String>`
- `oauth_browser_flow_redirect_uris`: `Map<String, String>`
- `oauth_browser_flow_expires_at_millis`: `Map<String, u64>`
- `oauth_device_flow_ids`: `Set<String>`
- `oauth_device_flow_providers`: `Map<String, String>`
- `oauth_device_flow_expires_at_millis`: `Map<String, u64>`
- `oauth_device_poll_ids`: `Set<String>`
- `oauth_outstanding_flow_count`: `u64`
- `release_draining`: `Bool`
- `adopted_marker_generation`: `Option<u64>`
- `released_publication_at_millis`: `Option<u64>`

## Inputs
- `Acquire`(expires_at_ts: Option<u64>, credential_published_at_millis: u64, credential_material_fingerprint: Option<String>)
- `MarkExpiring`
- `ObserveCredentialFreshness`(now_ts: u64, refresh_window_secs: u64)
- `BeginRefresh`
- `CompleteRefresh`(new_expires_at: Option<u64>, now_ts: u64, credential_published_at_millis: u64)
- `RefreshFailed`(disposition: RefreshFailureDisposition)
- `MarkReauthRequired`
- `ClearCredentialLifecycle`
- `ReleaseCredentialLifecycle`
- `BeginRelease`
- `Release`
- `AdmitOAuthBrowserFlow`(flow_id: String, provider: String, redirect_uri: String, expires_at_millis: u64, max_outstanding_flows: u64, observed_global_outstanding_flows: u64)
- `VerifyOAuthBrowserFlow`(flow_id: String, provider: String, redirect_uri: String, now_millis: u64)
- `ConsumeOAuthBrowserFlow`(flow_id: String, provider: String, redirect_uri: String, now_millis: u64)
- `ExpireOAuthBrowserFlow`(flow_id: String)
- `AdmitOAuthDeviceFlow`(flow_id: String, provider: String, expires_at_millis: u64, max_outstanding_flows: u64, observed_global_outstanding_flows: u64)
- `ConfirmOAuthDurableAdmission`(observed_global_outstanding_flows: u64, max_outstanding_flows: u64)
- `VerifyOAuthDeviceFlow`(flow_id: String, provider: String, now_millis: u64)
- `BeginOAuthDevicePoll`(flow_id: String, provider: String, now_millis: u64)
- `FinishOAuthDevicePoll`(flow_id: String)
- `ConsumeOAuthDeviceFlow`(flow_id: String, provider: String, now_millis: u64)
- `ExpireOAuthDeviceFlow`(flow_id: String)
- `MarkPublicationRefused`(refused_credential_generation: u64, refused_credential_material_fingerprint: Option<String>)

## Runtime-Internal Inputs
- `RestoreAuthoritySnapshot`(lifecycle_phase: AuthLifecyclePhase, expires_at: Option<u64>, last_refresh: Option<u64>, refresh_attempt: u64, credential_present: Bool, credential_generation: u64, credential_published_at_millis: Option<u64>)
- `RestoreCredentialLifecycleSnapshot`(lifecycle_phase: Option<AuthLifecyclePhase>, expires_at: Option<u64>, last_refresh: Option<u64>, refresh_attempt: u64, credential_present: Bool, credential_generation: u64, credential_published_at_millis: Option<u64>, restored_oauth_membership_observed: Bool, adopted_marker_generation: Option<u64>, released_publication_at_millis: Option<u64>)
- `RestoreOAuthBrowserFlow`(flow_id: String, provider: Option<String>, redirect_uri: Option<String>, expires_at_millis: Option<u64>)
- `RestoreOAuthDeviceFlow`(flow_id: String, provider: Option<String>, expires_at_millis: Option<u64>)
- `RestoreOAuthDevicePoll`(flow_id: String)
- `ResolveRefreshFailureDisposition`(http_status: Option<u64>, oauth_error_code: Option<String>, local_credential_unusable: Bool)
- `ResolveCredentialUseAdmission`(intent: CredentialUseIntent)
- `ResolveOAuthLoginCredentialDisposition`(credential_present: Bool, force_refresh: Bool, refresh_allowed: Bool)
- `ResolveSourceCredentialPublication`(credential_material_fingerprint: String)
- `ResolveStoredPublicationAdoption`(stored_published_at_millis: u64)
- `ResolveFallbackResumeAdmission`

## CI Profile Samples
The CI profile samples `RestoreAuthoritySnapshot`.`last_refresh` as `{None}`, `RestoreAuthoritySnapshot`.`refresh_attempt` as `{0}`, `RestoreCredentialLifecycleSnapshot`.`last_refresh` as `{None}` and `RestoreCredentialLifecycleSnapshot`.`refresh_attempt` as `{0}`; the Deep profile and every composition explore each field's whole domain.

## Signals

## Effects
- `EmitLifecycleEvent`(new_state: AuthLifecyclePhase, expires_at: Option<u64>, credential_generation: u64, credential_published_at_millis: Option<u64>)
- `WakeRefreshLoop`
- `RefreshFailureDispositionResolved`(disposition: RefreshFailureDisposition)
- `CredentialUseAdmissionResolved`(disposition: CredentialUseDisposition)
- `CancelOAuthFlowsForRelease`(browser_flow_ids: Set<String>, device_flow_ids: Set<String>)
- `SourceCredentialPublicationResolved`(disposition: SourceCredentialPublicationDisposition)
- `StoredPublicationAdoptionResolved`(disposition: StoredPublicationAdoptionDisposition)
- `FallbackResumeAdmissionResolved`(disposition: FallbackResumeAdmissionDisposition)

## Invariants
- `oauth_flow_membership_consistent`
- `released_oauth_membership_drained`
- `released_not_release_draining`
- `adopted_marker_generation_below_credential_generation`
- `released_publication_only_without_credential`

## Transitions
### `Acquire`
- From: `Valid`, `Refreshing`, `ReauthRequired`, `Released`
- On: `Acquire`(expires_at_ts, credential_published_at_millis, credential_material_fingerprint)
- Guards:
  - `credential_material_publishable`
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `MarkExpiring`
- From: `Valid`
- On: `MarkExpiring`()
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `ObserveCredentialFreshnessValid`
- From: `Valid`
- On: `ObserveCredentialFreshness`(now_ts, refresh_window_secs)
- Guards:
  - `credential_not_in_refresh_window`
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `ObserveCredentialFreshnessExpiringFromValid`
- From: `Valid`
- On: `ObserveCredentialFreshness`(now_ts, refresh_window_secs)
- Guards:
  - `credential_in_refresh_window`
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `ObserveCredentialFreshnessExpiredFromValid`
- From: `Valid`
- On: `ObserveCredentialFreshness`(now_ts, refresh_window_secs)
- Guards:
  - `credential_expired`
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `ObserveCredentialFreshnessExpiring`
- From: `Expiring`
- On: `ObserveCredentialFreshness`(now_ts, refresh_window_secs)
- Guards:
  - `credential_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `ObserveCredentialFreshnessExpiredFromExpiring`
- From: `Expiring`
- On: `ObserveCredentialFreshness`(now_ts, refresh_window_secs)
- Guards:
  - `credential_expired`
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `ObserveCredentialFreshnessExpired`
- From: `Expired`
- On: `ObserveCredentialFreshness`(now_ts, refresh_window_secs)
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `ObserveCredentialFreshnessRefreshing`
- From: `Refreshing`
- On: `ObserveCredentialFreshness`(now_ts, refresh_window_secs)
- Emits: `EmitLifecycleEvent`
- To: `Refreshing`

### `ObserveCredentialFreshnessReauthRequired`
- From: `ReauthRequired`
- On: `ObserveCredentialFreshness`(now_ts, refresh_window_secs)
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `ObserveCredentialFreshnessReleased`
- From: `Released`
- On: `ObserveCredentialFreshness`(now_ts, refresh_window_secs)
- Emits: `EmitLifecycleEvent`
- To: `Released`

### `BeginRefreshFromValid`
- From: `Valid`
- On: `BeginRefresh`()
- Emits: `EmitLifecycleEvent`, `WakeRefreshLoop`
- To: `Refreshing`

### `BeginRefreshFromExpiring`
- From: `Expiring`
- On: `BeginRefresh`()
- Emits: `EmitLifecycleEvent`, `WakeRefreshLoop`
- To: `Refreshing`

### `BeginRefreshFromExpired`
- From: `Expired`
- On: `BeginRefresh`()
- Emits: `EmitLifecycleEvent`, `WakeRefreshLoop`
- To: `Refreshing`

### `CompleteRefresh`
- From: `Refreshing`
- On: `CompleteRefresh`(new_expires_at, now_ts, credential_published_at_millis)
- Guards:
  - `new_credential_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `ResolveRefreshFailureDispositionTransientRefreshing`
- From: `Refreshing`
- On: `ResolveRefreshFailureDisposition`(http_status, oauth_error_code, local_credential_unusable)
- Guards:
  - `refresh_failure_observation_transient`
- Emits: `RefreshFailureDispositionResolved`
- To: `Refreshing`

### `ResolveRefreshFailureDispositionPermanentRefreshing`
- From: `Refreshing`
- On: `ResolveRefreshFailureDisposition`(http_status, oauth_error_code, local_credential_unusable)
- Guards:
  - `refresh_failure_observation_permanent`
- Emits: `RefreshFailureDispositionResolved`
- To: `Refreshing`

### `RefreshFailedTransient`
- From: `Refreshing`
- On: `RefreshFailed`(disposition)
- Guards:
  - `refresh_failure_disposition_transient`
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `RefreshFailedPermanent`
- From: `Refreshing`
- On: `RefreshFailed`(disposition)
- Guards:
  - `refresh_failure_disposition_reauth_required`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `MarkReauthRequiredFromValid`
- From: `Valid`
- On: `MarkReauthRequired`()
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `MarkReauthRequiredFromExpiring`
- From: `Expiring`
- On: `MarkReauthRequired`()
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `MarkReauthRequiredFromExpired`
- From: `Expired`
- On: `MarkReauthRequired`()
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `MarkReauthRequiredFromRefreshing`
- From: `Refreshing`
- On: `MarkReauthRequired`()
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `ClearCredentialLifecycle`
- From: `Valid`, `Expiring`, `Expired`, `Refreshing`, `ReauthRequired`, `Released`
- On: `ClearCredentialLifecycle`()
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `ReleaseCredentialLifecycleWithOAuth`
- From: `Valid`, `Expiring`, `Expired`, `Refreshing`, `ReauthRequired`, `Released`
- On: `ReleaseCredentialLifecycle`()
- Guards:
  - `oauth_membership_present`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `ReleaseCredentialLifecycleWithoutOAuth`
- From: `Valid`, `Expiring`, `Expired`, `Refreshing`, `ReauthRequired`, `Released`
- On: `ReleaseCredentialLifecycle`()
- Guards:
  - `oauth_membership_absent`
- Emits: `EmitLifecycleEvent`
- To: `Released`

### `BeginReleaseDrainingOAuthFlowsValid`
- From: `Valid`
- On: `BeginRelease`()
- Guards:
  - `oauth_membership_present`
- Emits: `CancelOAuthFlowsForRelease`
- To: `Valid`

### `BeginReleaseDrainingOAuthFlowsExpiring`
- From: `Expiring`
- On: `BeginRelease`()
- Guards:
  - `oauth_membership_present`
- Emits: `CancelOAuthFlowsForRelease`
- To: `Expiring`

### `BeginReleaseDrainingOAuthFlowsExpired`
- From: `Expired`
- On: `BeginRelease`()
- Guards:
  - `oauth_membership_present`
- Emits: `CancelOAuthFlowsForRelease`
- To: `Expired`

### `BeginReleaseDrainingOAuthFlowsRefreshing`
- From: `Refreshing`
- On: `BeginRelease`()
- Guards:
  - `oauth_membership_present`
- Emits: `CancelOAuthFlowsForRelease`
- To: `Refreshing`

### `BeginReleaseDrainingOAuthFlowsReauthRequired`
- From: `ReauthRequired`
- On: `BeginRelease`()
- Guards:
  - `oauth_membership_present`
- Emits: `CancelOAuthFlowsForRelease`
- To: `ReauthRequired`

### `BeginReleaseWithoutOAuthFlowsValid`
- From: `Valid`
- On: `BeginRelease`()
- Guards:
  - `oauth_membership_absent`
- To: `Valid`

### `BeginReleaseWithoutOAuthFlowsExpiring`
- From: `Expiring`
- On: `BeginRelease`()
- Guards:
  - `oauth_membership_absent`
- To: `Expiring`

### `BeginReleaseWithoutOAuthFlowsExpired`
- From: `Expired`
- On: `BeginRelease`()
- Guards:
  - `oauth_membership_absent`
- To: `Expired`

### `BeginReleaseWithoutOAuthFlowsRefreshing`
- From: `Refreshing`
- On: `BeginRelease`()
- Guards:
  - `oauth_membership_absent`
- To: `Refreshing`

### `BeginReleaseWithoutOAuthFlowsReauthRequired`
- From: `ReauthRequired`
- On: `BeginRelease`()
- Guards:
  - `oauth_membership_absent`
- To: `ReauthRequired`

### `BeginReleaseReleased`
- From: `Released`
- On: `BeginRelease`()
- To: `Released`

### `Release`
- From: `Valid`, `Expiring`, `Expired`, `Refreshing`, `ReauthRequired`, `Released`
- On: `Release`()
- Guards:
  - `oauth_release_drained`
- Emits: `EmitLifecycleEvent`
- To: `Released`

### `RestoreCredentialLifecycleSnapshotValid`
- From: `Valid`, `Expiring`, `Expired`, `Refreshing`, `ReauthRequired`, `Released`
- On: `RestoreCredentialLifecycleSnapshot`(lifecycle_phase, expires_at, last_refresh, refresh_attempt, credential_present, credential_generation, credential_published_at_millis, restored_oauth_membership_observed, adopted_marker_generation, released_publication_at_millis)
- Guards:
  - ``
  - `restore_adopted_marker_generation_below_generation`
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `RestoreCredentialLifecycleSnapshotExpiring`
- From: `Valid`, `Expiring`, `Expired`, `Refreshing`, `ReauthRequired`, `Released`
- On: `RestoreCredentialLifecycleSnapshot`(lifecycle_phase, expires_at, last_refresh, refresh_attempt, credential_present, credential_generation, credential_published_at_millis, restored_oauth_membership_observed, adopted_marker_generation, released_publication_at_millis)
- Guards:
  - ``
  - `restore_adopted_marker_generation_below_generation`
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `RestoreCredentialLifecycleSnapshotRefreshing`
- From: `Valid`, `Expiring`, `Expired`, `Refreshing`, `ReauthRequired`, `Released`
- On: `RestoreCredentialLifecycleSnapshot`(lifecycle_phase, expires_at, last_refresh, refresh_attempt, credential_present, credential_generation, credential_published_at_millis, restored_oauth_membership_observed, adopted_marker_generation, released_publication_at_millis)
- Guards:
  - ``
  - `restore_adopted_marker_generation_below_generation`
- Emits: `EmitLifecycleEvent`
- To: `Refreshing`

### `RestoreCredentialLifecycleSnapshotExpired`
- From: `Valid`, `Expiring`, `Expired`, `Refreshing`, `ReauthRequired`, `Released`
- On: `RestoreCredentialLifecycleSnapshot`(lifecycle_phase, expires_at, last_refresh, refresh_attempt, credential_present, credential_generation, credential_published_at_millis, restored_oauth_membership_observed, adopted_marker_generation, released_publication_at_millis)
- Guards:
  - ``
  - `restore_adopted_marker_generation_below_generation`
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `RestoreCredentialLifecycleSnapshotReauthRequired`
- From: `Valid`, `Expiring`, `Expired`, `Refreshing`, `ReauthRequired`, `Released`
- On: `RestoreCredentialLifecycleSnapshot`(lifecycle_phase, expires_at, last_refresh, refresh_attempt, credential_present, credential_generation, credential_published_at_millis, restored_oauth_membership_observed, adopted_marker_generation, released_publication_at_millis)
- Guards:
  - ``
  - `restore_adopted_marker_generation_below_generation`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `RestoreCredentialLifecycleSnapshotNoCredentialWithOAuth`
- From: `Valid`, `Expiring`, `Expired`, `Refreshing`, `ReauthRequired`, `Released`
- On: `RestoreCredentialLifecycleSnapshot`(lifecycle_phase, expires_at, last_refresh, refresh_attempt, credential_present, credential_generation, credential_published_at_millis, restored_oauth_membership_observed, adopted_marker_generation, released_publication_at_millis)
- Guards:
  - `restore_snapshot_has_no_credential`
  - `restore_oauth_membership_present`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `RestoreCredentialLifecycleSnapshotNoCredentialWithoutOAuth`
- From: `Valid`, `Expiring`, `Expired`, `Refreshing`, `ReauthRequired`, `Released`
- On: `RestoreCredentialLifecycleSnapshot`(lifecycle_phase, expires_at, last_refresh, refresh_attempt, credential_present, credential_generation, credential_published_at_millis, restored_oauth_membership_observed, adopted_marker_generation, released_publication_at_millis)
- Guards:
  - `restore_snapshot_has_no_credential`
  - `restore_oauth_membership_absent`
- Emits: `EmitLifecycleEvent`
- To: `Released`

### `RestoreAuthoritySnapshotValid`
- From: `Valid`, `Expiring`, `Expired`, `Refreshing`, `ReauthRequired`, `Released`
- On: `RestoreAuthoritySnapshot`(lifecycle_phase, expires_at, last_refresh, refresh_attempt, credential_present, credential_generation, credential_published_at_millis)
- Guards:
  - ``
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `RestoreAuthoritySnapshotExpiring`
- From: `Valid`, `Expiring`, `Expired`, `Refreshing`, `ReauthRequired`, `Released`
- On: `RestoreAuthoritySnapshot`(lifecycle_phase, expires_at, last_refresh, refresh_attempt, credential_present, credential_generation, credential_published_at_millis)
- Guards:
  - ``
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `RestoreAuthoritySnapshotRefreshing`
- From: `Valid`, `Expiring`, `Expired`, `Refreshing`, `ReauthRequired`, `Released`
- On: `RestoreAuthoritySnapshot`(lifecycle_phase, expires_at, last_refresh, refresh_attempt, credential_present, credential_generation, credential_published_at_millis)
- Guards:
  - ``
- Emits: `EmitLifecycleEvent`
- To: `Refreshing`

### `RestoreAuthoritySnapshotExpired`
- From: `Valid`, `Expiring`, `Expired`, `Refreshing`, `ReauthRequired`, `Released`
- On: `RestoreAuthoritySnapshot`(lifecycle_phase, expires_at, last_refresh, refresh_attempt, credential_present, credential_generation, credential_published_at_millis)
- Guards:
  - ``
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `RestoreAuthoritySnapshotReauthRequired`
- From: `Valid`, `Expiring`, `Expired`, `Refreshing`, `ReauthRequired`, `Released`
- On: `RestoreAuthoritySnapshot`(lifecycle_phase, expires_at, last_refresh, refresh_attempt, credential_present, credential_generation, credential_published_at_millis)
- Guards:
  - ``
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `RestoreAuthoritySnapshotReleased`
- From: `Valid`, `Expiring`, `Expired`, `Refreshing`, `ReauthRequired`, `Released`
- On: `RestoreAuthoritySnapshot`(lifecycle_phase, expires_at, last_refresh, refresh_attempt, credential_present, credential_generation, credential_published_at_millis)
- Guards:
  - ``
- Emits: `EmitLifecycleEvent`
- To: `Released`

### `RestoreOAuthBrowserFlowValid`
- From: `Valid`
- On: `RestoreOAuthBrowserFlow`(flow_id, provider, redirect_uri, expires_at_millis)
- Guards:
  - `not_release_draining`
  - `browser_restore_has_provider`
  - `browser_restore_has_redirect_uri`
  - `browser_restore_has_expiry`
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `RestoreOAuthBrowserFlowExpiring`
- From: `Expiring`
- On: `RestoreOAuthBrowserFlow`(flow_id, provider, redirect_uri, expires_at_millis)
- Guards:
  - `not_release_draining`
  - `browser_restore_has_provider`
  - `browser_restore_has_redirect_uri`
  - `browser_restore_has_expiry`
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `RestoreOAuthBrowserFlowExpired`
- From: `Expired`
- On: `RestoreOAuthBrowserFlow`(flow_id, provider, redirect_uri, expires_at_millis)
- Guards:
  - `not_release_draining`
  - `browser_restore_has_provider`
  - `browser_restore_has_redirect_uri`
  - `browser_restore_has_expiry`
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `RestoreOAuthBrowserFlowRefreshing`
- From: `Refreshing`
- On: `RestoreOAuthBrowserFlow`(flow_id, provider, redirect_uri, expires_at_millis)
- Guards:
  - `not_release_draining`
  - `browser_restore_has_provider`
  - `browser_restore_has_redirect_uri`
  - `browser_restore_has_expiry`
- Emits: `EmitLifecycleEvent`
- To: `Refreshing`

### `RestoreOAuthBrowserFlowReauthRequired`
- From: `ReauthRequired`
- On: `RestoreOAuthBrowserFlow`(flow_id, provider, redirect_uri, expires_at_millis)
- Guards:
  - `not_release_draining`
  - `browser_restore_has_provider`
  - `browser_restore_has_redirect_uri`
  - `browser_restore_has_expiry`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `RestoreOAuthDeviceFlowValid`
- From: `Valid`
- On: `RestoreOAuthDeviceFlow`(flow_id, provider, expires_at_millis)
- Guards:
  - `not_release_draining`
  - `device_restore_has_provider`
  - `device_restore_has_expiry`
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `RestoreOAuthDeviceFlowExpiring`
- From: `Expiring`
- On: `RestoreOAuthDeviceFlow`(flow_id, provider, expires_at_millis)
- Guards:
  - `not_release_draining`
  - `device_restore_has_provider`
  - `device_restore_has_expiry`
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `RestoreOAuthDeviceFlowExpired`
- From: `Expired`
- On: `RestoreOAuthDeviceFlow`(flow_id, provider, expires_at_millis)
- Guards:
  - `not_release_draining`
  - `device_restore_has_provider`
  - `device_restore_has_expiry`
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `RestoreOAuthDeviceFlowRefreshing`
- From: `Refreshing`
- On: `RestoreOAuthDeviceFlow`(flow_id, provider, expires_at_millis)
- Guards:
  - `not_release_draining`
  - `device_restore_has_provider`
  - `device_restore_has_expiry`
- Emits: `EmitLifecycleEvent`
- To: `Refreshing`

### `RestoreOAuthDeviceFlowReauthRequired`
- From: `ReauthRequired`
- On: `RestoreOAuthDeviceFlow`(flow_id, provider, expires_at_millis)
- Guards:
  - `not_release_draining`
  - `device_restore_has_provider`
  - `device_restore_has_expiry`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `RestoreOAuthDevicePollValid`
- From: `Valid`
- On: `RestoreOAuthDevicePoll`(flow_id)
- Guards:
  - `not_release_draining`
  - `device_flow_present_for_poll_restore`
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `RestoreOAuthDevicePollExpiring`
- From: `Expiring`
- On: `RestoreOAuthDevicePoll`(flow_id)
- Guards:
  - `not_release_draining`
  - `device_flow_present_for_poll_restore`
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `RestoreOAuthDevicePollExpired`
- From: `Expired`
- On: `RestoreOAuthDevicePoll`(flow_id)
- Guards:
  - `not_release_draining`
  - `device_flow_present_for_poll_restore`
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `RestoreOAuthDevicePollRefreshing`
- From: `Refreshing`
- On: `RestoreOAuthDevicePoll`(flow_id)
- Guards:
  - `not_release_draining`
  - `device_flow_present_for_poll_restore`
- Emits: `EmitLifecycleEvent`
- To: `Refreshing`

### `RestoreOAuthDevicePollReauthRequired`
- From: `ReauthRequired`
- On: `RestoreOAuthDevicePoll`(flow_id)
- Guards:
  - `not_release_draining`
  - `device_flow_present_for_poll_restore`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `AdmitOAuthBrowserFlowValid`
- From: `Valid`
- On: `AdmitOAuthBrowserFlow`(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
- Guards:
  - `not_release_draining`
  - `browser_flow_absent`
  - `oauth_capacity_available`
  - `oauth_global_capacity_available`
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `AdmitOAuthBrowserFlowExpiring`
- From: `Expiring`
- On: `AdmitOAuthBrowserFlow`(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
- Guards:
  - `not_release_draining`
  - `browser_flow_absent`
  - `oauth_capacity_available`
  - `oauth_global_capacity_available`
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `AdmitOAuthBrowserFlowExpired`
- From: `Expired`
- On: `AdmitOAuthBrowserFlow`(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
- Guards:
  - `not_release_draining`
  - `browser_flow_absent`
  - `oauth_capacity_available`
  - `oauth_global_capacity_available`
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `AdmitOAuthBrowserFlowRefreshing`
- From: `Refreshing`
- On: `AdmitOAuthBrowserFlow`(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
- Guards:
  - `not_release_draining`
  - `browser_flow_absent`
  - `oauth_capacity_available`
  - `oauth_global_capacity_available`
- Emits: `EmitLifecycleEvent`
- To: `Refreshing`

### `AdmitOAuthBrowserFlowReauthRequired`
- From: `ReauthRequired`
- On: `AdmitOAuthBrowserFlow`(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
- Guards:
  - `not_release_draining`
  - `browser_flow_absent`
  - `oauth_capacity_available`
  - `oauth_global_capacity_available`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `ReopenReleasedForOAuthBrowserFlowAdmission`
- From: `Released`
- On: `AdmitOAuthBrowserFlow`(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
- Guards:
  - `released_without_credential`
  - `released_without_oauth_membership`
  - `oauth_capacity_available`
  - `oauth_global_capacity_available`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `VerifyOAuthBrowserFlowValid`
- From: `Valid`
- On: `VerifyOAuthBrowserFlow`(flow_id, provider, redirect_uri, now_millis)
- Guards:
  - `browser_flow_present`
  - `browser_flow_provider_matches`
  - `browser_flow_redirect_uri_matches`
  - `browser_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `VerifyOAuthBrowserFlowExpiring`
- From: `Expiring`
- On: `VerifyOAuthBrowserFlow`(flow_id, provider, redirect_uri, now_millis)
- Guards:
  - `browser_flow_present`
  - `browser_flow_provider_matches`
  - `browser_flow_redirect_uri_matches`
  - `browser_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `VerifyOAuthBrowserFlowExpired`
- From: `Expired`
- On: `VerifyOAuthBrowserFlow`(flow_id, provider, redirect_uri, now_millis)
- Guards:
  - `browser_flow_present`
  - `browser_flow_provider_matches`
  - `browser_flow_redirect_uri_matches`
  - `browser_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `VerifyOAuthBrowserFlowRefreshing`
- From: `Refreshing`
- On: `VerifyOAuthBrowserFlow`(flow_id, provider, redirect_uri, now_millis)
- Guards:
  - `browser_flow_present`
  - `browser_flow_provider_matches`
  - `browser_flow_redirect_uri_matches`
  - `browser_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `Refreshing`

### `VerifyOAuthBrowserFlowReauthRequired`
- From: `ReauthRequired`
- On: `VerifyOAuthBrowserFlow`(flow_id, provider, redirect_uri, now_millis)
- Guards:
  - `browser_flow_present`
  - `browser_flow_provider_matches`
  - `browser_flow_redirect_uri_matches`
  - `browser_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `ConsumeOAuthBrowserFlowValid`
- From: `Valid`
- On: `ConsumeOAuthBrowserFlow`(flow_id, provider, redirect_uri, now_millis)
- Guards:
  - `browser_flow_present`
  - `browser_flow_provider_matches`
  - `browser_flow_redirect_uri_matches`
  - `browser_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `ConsumeOAuthBrowserFlowExpiring`
- From: `Expiring`
- On: `ConsumeOAuthBrowserFlow`(flow_id, provider, redirect_uri, now_millis)
- Guards:
  - `browser_flow_present`
  - `browser_flow_provider_matches`
  - `browser_flow_redirect_uri_matches`
  - `browser_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `ConsumeOAuthBrowserFlowExpired`
- From: `Expired`
- On: `ConsumeOAuthBrowserFlow`(flow_id, provider, redirect_uri, now_millis)
- Guards:
  - `browser_flow_present`
  - `browser_flow_provider_matches`
  - `browser_flow_redirect_uri_matches`
  - `browser_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `ConsumeOAuthBrowserFlowRefreshing`
- From: `Refreshing`
- On: `ConsumeOAuthBrowserFlow`(flow_id, provider, redirect_uri, now_millis)
- Guards:
  - `browser_flow_present`
  - `browser_flow_provider_matches`
  - `browser_flow_redirect_uri_matches`
  - `browser_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `Refreshing`

### `ConsumeOAuthBrowserFlowReauthRequired`
- From: `ReauthRequired`
- On: `ConsumeOAuthBrowserFlow`(flow_id, provider, redirect_uri, now_millis)
- Guards:
  - `browser_flow_present`
  - `browser_flow_provider_matches`
  - `browser_flow_redirect_uri_matches`
  - `browser_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `ExpireOAuthBrowserFlowValid`
- From: `Valid`
- On: `ExpireOAuthBrowserFlow`(flow_id)
- Guards:
  - `browser_flow_present`
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `ExpireOAuthBrowserFlowExpiring`
- From: `Expiring`
- On: `ExpireOAuthBrowserFlow`(flow_id)
- Guards:
  - `browser_flow_present`
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `ExpireOAuthBrowserFlowExpired`
- From: `Expired`
- On: `ExpireOAuthBrowserFlow`(flow_id)
- Guards:
  - `browser_flow_present`
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `ExpireOAuthBrowserFlowRefreshing`
- From: `Refreshing`
- On: `ExpireOAuthBrowserFlow`(flow_id)
- Guards:
  - `browser_flow_present`
- Emits: `EmitLifecycleEvent`
- To: `Refreshing`

### `ExpireOAuthBrowserFlowReauthRequired`
- From: `ReauthRequired`
- On: `ExpireOAuthBrowserFlow`(flow_id)
- Guards:
  - `browser_flow_present`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `ExpireOAuthBrowserFlowAbsentValid`
- From: `Valid`
- On: `ExpireOAuthBrowserFlow`(flow_id)
- Guards:
  - `browser_flow_absent`
- To: `Valid`

### `ExpireOAuthBrowserFlowAbsentExpiring`
- From: `Expiring`
- On: `ExpireOAuthBrowserFlow`(flow_id)
- Guards:
  - `browser_flow_absent`
- To: `Expiring`

### `ExpireOAuthBrowserFlowAbsentExpired`
- From: `Expired`
- On: `ExpireOAuthBrowserFlow`(flow_id)
- Guards:
  - `browser_flow_absent`
- To: `Expired`

### `ExpireOAuthBrowserFlowAbsentRefreshing`
- From: `Refreshing`
- On: `ExpireOAuthBrowserFlow`(flow_id)
- Guards:
  - `browser_flow_absent`
- To: `Refreshing`

### `ExpireOAuthBrowserFlowAbsentReauthRequired`
- From: `ReauthRequired`
- On: `ExpireOAuthBrowserFlow`(flow_id)
- Guards:
  - `browser_flow_absent`
- To: `ReauthRequired`

### `ExpireOAuthBrowserFlowReleased`
- From: `Released`
- On: `ExpireOAuthBrowserFlow`(flow_id)
- To: `Released`

### `AdmitOAuthDeviceFlowValid`
- From: `Valid`
- On: `AdmitOAuthDeviceFlow`(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
- Guards:
  - `not_release_draining`
  - `device_flow_absent`
  - `oauth_capacity_available`
  - `oauth_global_capacity_available`
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `AdmitOAuthDeviceFlowExpiring`
- From: `Expiring`
- On: `AdmitOAuthDeviceFlow`(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
- Guards:
  - `not_release_draining`
  - `device_flow_absent`
  - `oauth_capacity_available`
  - `oauth_global_capacity_available`
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `AdmitOAuthDeviceFlowExpired`
- From: `Expired`
- On: `AdmitOAuthDeviceFlow`(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
- Guards:
  - `not_release_draining`
  - `device_flow_absent`
  - `oauth_capacity_available`
  - `oauth_global_capacity_available`
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `AdmitOAuthDeviceFlowRefreshing`
- From: `Refreshing`
- On: `AdmitOAuthDeviceFlow`(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
- Guards:
  - `not_release_draining`
  - `device_flow_absent`
  - `oauth_capacity_available`
  - `oauth_global_capacity_available`
- Emits: `EmitLifecycleEvent`
- To: `Refreshing`

### `AdmitOAuthDeviceFlowReauthRequired`
- From: `ReauthRequired`
- On: `AdmitOAuthDeviceFlow`(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
- Guards:
  - `not_release_draining`
  - `device_flow_absent`
  - `oauth_capacity_available`
  - `oauth_global_capacity_available`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `ReopenReleasedForOAuthDeviceFlowAdmission`
- From: `Released`
- On: `AdmitOAuthDeviceFlow`(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
- Guards:
  - `released_without_credential`
  - `released_without_oauth_membership`
  - `oauth_capacity_available`
  - `oauth_global_capacity_available`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `ConfirmOAuthDurableAdmissionValid`
- From: `Valid`
- On: `ConfirmOAuthDurableAdmission`(observed_global_outstanding_flows, max_outstanding_flows)
- Guards:
  - `oauth_global_capacity_available`
- To: `Valid`

### `ConfirmOAuthDurableAdmissionExpiring`
- From: `Expiring`
- On: `ConfirmOAuthDurableAdmission`(observed_global_outstanding_flows, max_outstanding_flows)
- Guards:
  - `oauth_global_capacity_available`
- To: `Expiring`

### `ConfirmOAuthDurableAdmissionExpired`
- From: `Expired`
- On: `ConfirmOAuthDurableAdmission`(observed_global_outstanding_flows, max_outstanding_flows)
- Guards:
  - `oauth_global_capacity_available`
- To: `Expired`

### `ConfirmOAuthDurableAdmissionRefreshing`
- From: `Refreshing`
- On: `ConfirmOAuthDurableAdmission`(observed_global_outstanding_flows, max_outstanding_flows)
- Guards:
  - `oauth_global_capacity_available`
- To: `Refreshing`

### `ConfirmOAuthDurableAdmissionReauthRequired`
- From: `ReauthRequired`
- On: `ConfirmOAuthDurableAdmission`(observed_global_outstanding_flows, max_outstanding_flows)
- Guards:
  - `oauth_global_capacity_available`
- To: `ReauthRequired`

### `ConfirmOAuthDurableAdmissionReleased`
- From: `Released`
- On: `ConfirmOAuthDurableAdmission`(observed_global_outstanding_flows, max_outstanding_flows)
- To: `Released`

### `VerifyOAuthDeviceFlowValid`
- From: `Valid`
- On: `VerifyOAuthDeviceFlow`(flow_id, provider, now_millis)
- Guards:
  - `device_flow_present`
  - `device_flow_provider_matches`
  - `device_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `VerifyOAuthDeviceFlowExpiring`
- From: `Expiring`
- On: `VerifyOAuthDeviceFlow`(flow_id, provider, now_millis)
- Guards:
  - `device_flow_present`
  - `device_flow_provider_matches`
  - `device_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `VerifyOAuthDeviceFlowExpired`
- From: `Expired`
- On: `VerifyOAuthDeviceFlow`(flow_id, provider, now_millis)
- Guards:
  - `device_flow_present`
  - `device_flow_provider_matches`
  - `device_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `VerifyOAuthDeviceFlowRefreshing`
- From: `Refreshing`
- On: `VerifyOAuthDeviceFlow`(flow_id, provider, now_millis)
- Guards:
  - `device_flow_present`
  - `device_flow_provider_matches`
  - `device_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `Refreshing`

### `VerifyOAuthDeviceFlowReauthRequired`
- From: `ReauthRequired`
- On: `VerifyOAuthDeviceFlow`(flow_id, provider, now_millis)
- Guards:
  - `device_flow_present`
  - `device_flow_provider_matches`
  - `device_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `BeginOAuthDevicePollValid`
- From: `Valid`
- On: `BeginOAuthDevicePoll`(flow_id, provider, now_millis)
- Guards:
  - `device_flow_present`
  - `device_flow_provider_matches`
  - `device_flow_not_expired`
  - `device_poll_absent`
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `BeginOAuthDevicePollExpiring`
- From: `Expiring`
- On: `BeginOAuthDevicePoll`(flow_id, provider, now_millis)
- Guards:
  - `device_flow_present`
  - `device_flow_provider_matches`
  - `device_flow_not_expired`
  - `device_poll_absent`
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `BeginOAuthDevicePollExpired`
- From: `Expired`
- On: `BeginOAuthDevicePoll`(flow_id, provider, now_millis)
- Guards:
  - `device_flow_present`
  - `device_flow_provider_matches`
  - `device_flow_not_expired`
  - `device_poll_absent`
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `BeginOAuthDevicePollRefreshing`
- From: `Refreshing`
- On: `BeginOAuthDevicePoll`(flow_id, provider, now_millis)
- Guards:
  - `device_flow_present`
  - `device_flow_provider_matches`
  - `device_flow_not_expired`
  - `device_poll_absent`
- Emits: `EmitLifecycleEvent`
- To: `Refreshing`

### `BeginOAuthDevicePollReauthRequired`
- From: `ReauthRequired`
- On: `BeginOAuthDevicePoll`(flow_id, provider, now_millis)
- Guards:
  - `device_flow_present`
  - `device_flow_provider_matches`
  - `device_flow_not_expired`
  - `device_poll_absent`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `FinishOAuthDevicePollValid`
- From: `Valid`
- On: `FinishOAuthDevicePoll`(flow_id)
- Guards:
  - `device_poll_present`
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `FinishOAuthDevicePollExpiring`
- From: `Expiring`
- On: `FinishOAuthDevicePoll`(flow_id)
- Guards:
  - `device_poll_present`
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `FinishOAuthDevicePollExpired`
- From: `Expired`
- On: `FinishOAuthDevicePoll`(flow_id)
- Guards:
  - `device_poll_present`
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `FinishOAuthDevicePollRefreshing`
- From: `Refreshing`
- On: `FinishOAuthDevicePoll`(flow_id)
- Guards:
  - `device_poll_present`
- Emits: `EmitLifecycleEvent`
- To: `Refreshing`

### `FinishOAuthDevicePollReauthRequired`
- From: `ReauthRequired`
- On: `FinishOAuthDevicePoll`(flow_id)
- Guards:
  - `device_poll_present`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `FinishOAuthDevicePollAbsentValid`
- From: `Valid`
- On: `FinishOAuthDevicePoll`(flow_id)
- Guards:
  - `device_poll_absent`
- To: `Valid`

### `FinishOAuthDevicePollAbsentExpiring`
- From: `Expiring`
- On: `FinishOAuthDevicePoll`(flow_id)
- Guards:
  - `device_poll_absent`
- To: `Expiring`

### `FinishOAuthDevicePollAbsentExpired`
- From: `Expired`
- On: `FinishOAuthDevicePoll`(flow_id)
- Guards:
  - `device_poll_absent`
- To: `Expired`

### `FinishOAuthDevicePollAbsentRefreshing`
- From: `Refreshing`
- On: `FinishOAuthDevicePoll`(flow_id)
- Guards:
  - `device_poll_absent`
- To: `Refreshing`

### `FinishOAuthDevicePollAbsentReauthRequired`
- From: `ReauthRequired`
- On: `FinishOAuthDevicePoll`(flow_id)
- Guards:
  - `device_poll_absent`
- To: `ReauthRequired`

### `FinishOAuthDevicePollReleased`
- From: `Released`
- On: `FinishOAuthDevicePoll`(flow_id)
- To: `Released`

### `ConsumeOAuthDeviceFlowValid`
- From: `Valid`
- On: `ConsumeOAuthDeviceFlow`(flow_id, provider, now_millis)
- Guards:
  - `device_flow_present`
  - `device_flow_provider_matches`
  - `device_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `ConsumeOAuthDeviceFlowExpiring`
- From: `Expiring`
- On: `ConsumeOAuthDeviceFlow`(flow_id, provider, now_millis)
- Guards:
  - `device_flow_present`
  - `device_flow_provider_matches`
  - `device_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `ConsumeOAuthDeviceFlowExpired`
- From: `Expired`
- On: `ConsumeOAuthDeviceFlow`(flow_id, provider, now_millis)
- Guards:
  - `device_flow_present`
  - `device_flow_provider_matches`
  - `device_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `ConsumeOAuthDeviceFlowRefreshing`
- From: `Refreshing`
- On: `ConsumeOAuthDeviceFlow`(flow_id, provider, now_millis)
- Guards:
  - `device_flow_present`
  - `device_flow_provider_matches`
  - `device_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `Refreshing`

### `ConsumeOAuthDeviceFlowReauthRequired`
- From: `ReauthRequired`
- On: `ConsumeOAuthDeviceFlow`(flow_id, provider, now_millis)
- Guards:
  - `device_flow_present`
  - `device_flow_provider_matches`
  - `device_flow_not_expired`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `ExpireOAuthDeviceFlowValid`
- From: `Valid`
- On: `ExpireOAuthDeviceFlow`(flow_id)
- Guards:
  - `device_flow_present`
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `ExpireOAuthDeviceFlowExpiring`
- From: `Expiring`
- On: `ExpireOAuthDeviceFlow`(flow_id)
- Guards:
  - `device_flow_present`
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `ExpireOAuthDeviceFlowExpired`
- From: `Expired`
- On: `ExpireOAuthDeviceFlow`(flow_id)
- Guards:
  - `device_flow_present`
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `ExpireOAuthDeviceFlowRefreshing`
- From: `Refreshing`
- On: `ExpireOAuthDeviceFlow`(flow_id)
- Guards:
  - `device_flow_present`
- Emits: `EmitLifecycleEvent`
- To: `Refreshing`

### `ExpireOAuthDeviceFlowReauthRequired`
- From: `ReauthRequired`
- On: `ExpireOAuthDeviceFlow`(flow_id)
- Guards:
  - `device_flow_present`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `ExpireOAuthDeviceFlowAbsentValid`
- From: `Valid`
- On: `ExpireOAuthDeviceFlow`(flow_id)
- Guards:
  - `device_flow_absent`
- To: `Valid`

### `ExpireOAuthDeviceFlowAbsentExpiring`
- From: `Expiring`
- On: `ExpireOAuthDeviceFlow`(flow_id)
- Guards:
  - `device_flow_absent`
- To: `Expiring`

### `ExpireOAuthDeviceFlowAbsentExpired`
- From: `Expired`
- On: `ExpireOAuthDeviceFlow`(flow_id)
- Guards:
  - `device_flow_absent`
- To: `Expired`

### `ExpireOAuthDeviceFlowAbsentRefreshing`
- From: `Refreshing`
- On: `ExpireOAuthDeviceFlow`(flow_id)
- Guards:
  - `device_flow_absent`
- To: `Refreshing`

### `ExpireOAuthDeviceFlowAbsentReauthRequired`
- From: `ReauthRequired`
- On: `ExpireOAuthDeviceFlow`(flow_id)
- Guards:
  - `device_flow_absent`
- To: `ReauthRequired`

### `ExpireOAuthDeviceFlowReleased`
- From: `Released`
- On: `ExpireOAuthDeviceFlow`(flow_id)
- To: `Released`

### `ResolveCredentialUseAdmissionValidUseAuthorizedValid`
- From: `Valid`
- On: `ResolveCredentialUseAdmission`(intent)
- Guards:
  - `valid_use_authorized`
- Emits: `CredentialUseAdmissionResolved`
- To: `Valid`

### `ResolveCredentialUseAdmissionValidHoldAuthorizedValid`
- From: `Valid`
- On: `ResolveCredentialUseAdmission`(intent)
- Guards:
  - `valid_hold_authorized`
- Emits: `CredentialUseAdmissionResolved`
- To: `Valid`

### `ResolveCredentialUseAdmissionValidBeginRefreshValid`
- From: `Valid`
- On: `ResolveCredentialUseAdmission`(intent)
- Guards:
  - `valid_begin_refresh`
- Emits: `CredentialUseAdmissionResolved`
- To: `Valid`

### `ResolveCredentialUseAdmissionValidNoCredentialValid`
- From: `Valid`
- On: `ResolveCredentialUseAdmission`(intent)
- Guards:
  - `valid_no_credential`
- Emits: `CredentialUseAdmissionResolved`
- To: `Valid`

### `ResolveCredentialUseAdmissionExpiringUseRefreshExpiring`
- From: `Expiring`
- On: `ResolveCredentialUseAdmission`(intent)
- Guards:
  - `expiring_use_refresh`
- Emits: `CredentialUseAdmissionResolved`
- To: `Expiring`

### `ResolveCredentialUseAdmissionExpiringHoldAuthorizedExpiring`
- From: `Expiring`
- On: `ResolveCredentialUseAdmission`(intent)
- Guards:
  - `expiring_hold_authorized`
- Emits: `CredentialUseAdmissionResolved`
- To: `Expiring`

### `ResolveCredentialUseAdmissionExpiringBeginRefreshExpiring`
- From: `Expiring`
- On: `ResolveCredentialUseAdmission`(intent)
- Guards:
  - `expiring_begin_refresh`
- Emits: `CredentialUseAdmissionResolved`
- To: `Expiring`

### `ResolveCredentialUseAdmissionExpiringNoCredentialExpiring`
- From: `Expiring`
- On: `ResolveCredentialUseAdmission`(intent)
- Guards:
  - `expiring_no_credential`
- Emits: `CredentialUseAdmissionResolved`
- To: `Expiring`

### `ResolveCredentialUseAdmissionExpiredUseRefreshExpired`
- From: `Expired`
- On: `ResolveCredentialUseAdmission`(intent)
- Guards:
  - `expired_use_refresh`
- Emits: `CredentialUseAdmissionResolved`
- To: `Expired`

### `ResolveCredentialUseAdmissionExpiredHoldRefreshExpired`
- From: `Expired`
- On: `ResolveCredentialUseAdmission`(intent)
- Guards:
  - `expired_hold_refresh`
- Emits: `CredentialUseAdmissionResolved`
- To: `Expired`

### `ResolveCredentialUseAdmissionExpiredBeginRefreshExpired`
- From: `Expired`
- On: `ResolveCredentialUseAdmission`(intent)
- Guards:
  - `expired_begin_refresh`
- Emits: `CredentialUseAdmissionResolved`
- To: `Expired`

### `ResolveCredentialUseAdmissionExpiredNoCredentialExpired`
- From: `Expired`
- On: `ResolveCredentialUseAdmission`(intent)
- Guards:
  - `expired_no_credential`
- Emits: `CredentialUseAdmissionResolved`
- To: `Expired`

### `ResolveCredentialUseAdmissionRefreshingUseRefreshRefreshing`
- From: `Refreshing`
- On: `ResolveCredentialUseAdmission`(intent)
- Guards:
  - `refreshing_use_refresh`
- Emits: `CredentialUseAdmissionResolved`
- To: `Refreshing`

### `ResolveCredentialUseAdmissionRefreshingHoldAuthorizedRefreshing`
- From: `Refreshing`
- On: `ResolveCredentialUseAdmission`(intent)
- Guards:
  - `refreshing_hold_authorized`
- Emits: `CredentialUseAdmissionResolved`
- To: `Refreshing`

### `ResolveCredentialUseAdmissionRefreshingBeginAlreadyRefreshingRefreshing`
- From: `Refreshing`
- On: `ResolveCredentialUseAdmission`(intent)
- Guards:
  - `refreshing_begin_already`
- Emits: `CredentialUseAdmissionResolved`
- To: `Refreshing`

### `ResolveCredentialUseAdmissionRefreshingNoCredentialUseOrHoldRefreshing`
- From: `Refreshing`
- On: `ResolveCredentialUseAdmission`(intent)
- Guards:
  - `refreshing_no_credential`
- Emits: `CredentialUseAdmissionResolved`
- To: `Refreshing`

### `ResolveCredentialUseAdmissionReauthRequiredReauthRequired`
- From: `ReauthRequired`
- On: `ResolveCredentialUseAdmission`(intent)
- Emits: `CredentialUseAdmissionResolved`
- To: `ReauthRequired`

### `ResolveCredentialUseAdmissionReleasedReleased`
- From: `Released`
- On: `ResolveCredentialUseAdmission`(intent)
- Emits: `CredentialUseAdmissionResolved`
- To: `Released`

### `ResolveOAuthLoginCredentialDispositionUseCachedValid`
- From: `Valid`
- On: `ResolveOAuthLoginCredentialDisposition`(credential_present, force_refresh, refresh_allowed)
- Guards:
  - `use_cached`
- Emits: `CredentialUseAdmissionResolved`
- To: `Valid`

### `ResolveOAuthLoginCredentialDispositionRefreshValidValid`
- From: `Valid`
- On: `ResolveOAuthLoginCredentialDisposition`(credential_present, force_refresh, refresh_allowed)
- Guards:
  - `needs_refresh_allowed`
- Emits: `CredentialUseAdmissionResolved`
- To: `Valid`

### `ResolveOAuthLoginCredentialDispositionRefreshDisallowedValidValid`
- From: `Valid`
- On: `ResolveOAuthLoginCredentialDisposition`(credential_present, force_refresh, refresh_allowed)
- Guards:
  - `needs_refresh_disallowed`
- Emits: `CredentialUseAdmissionResolved`
- To: `Valid`

### `ResolveOAuthLoginCredentialDispositionRefreshNonValidExpiring`
- From: `Expiring`
- On: `ResolveOAuthLoginCredentialDisposition`(credential_present, force_refresh, refresh_allowed)
- Guards:
  - `refresh_allowed`
- Emits: `CredentialUseAdmissionResolved`
- To: `Expiring`

### `ResolveOAuthLoginCredentialDispositionRefreshNonValidExpired`
- From: `Expired`
- On: `ResolveOAuthLoginCredentialDisposition`(credential_present, force_refresh, refresh_allowed)
- Guards:
  - `refresh_allowed`
- Emits: `CredentialUseAdmissionResolved`
- To: `Expired`

### `ResolveOAuthLoginCredentialDispositionRefreshNonValidRefreshing`
- From: `Refreshing`
- On: `ResolveOAuthLoginCredentialDisposition`(credential_present, force_refresh, refresh_allowed)
- Guards:
  - `refresh_allowed`
- Emits: `CredentialUseAdmissionResolved`
- To: `Refreshing`

### `ResolveOAuthLoginCredentialDispositionRefreshNonValidReauthRequired`
- From: `ReauthRequired`
- On: `ResolveOAuthLoginCredentialDisposition`(credential_present, force_refresh, refresh_allowed)
- Guards:
  - `refresh_allowed`
- Emits: `CredentialUseAdmissionResolved`
- To: `ReauthRequired`

### `ResolveOAuthLoginCredentialDispositionRefreshNonValidReleased`
- From: `Released`
- On: `ResolveOAuthLoginCredentialDisposition`(credential_present, force_refresh, refresh_allowed)
- Guards:
  - `refresh_allowed`
- Emits: `CredentialUseAdmissionResolved`
- To: `Released`

### `ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidExpiring`
- From: `Expiring`
- On: `ResolveOAuthLoginCredentialDisposition`(credential_present, force_refresh, refresh_allowed)
- Guards:
  - `refresh_disallowed`
- Emits: `CredentialUseAdmissionResolved`
- To: `Expiring`

### `ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidExpired`
- From: `Expired`
- On: `ResolveOAuthLoginCredentialDisposition`(credential_present, force_refresh, refresh_allowed)
- Guards:
  - `refresh_disallowed`
- Emits: `CredentialUseAdmissionResolved`
- To: `Expired`

### `ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidRefreshing`
- From: `Refreshing`
- On: `ResolveOAuthLoginCredentialDisposition`(credential_present, force_refresh, refresh_allowed)
- Guards:
  - `refresh_disallowed`
- Emits: `CredentialUseAdmissionResolved`
- To: `Refreshing`

### `ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidReauthRequired`
- From: `ReauthRequired`
- On: `ResolveOAuthLoginCredentialDisposition`(credential_present, force_refresh, refresh_allowed)
- Guards:
  - `refresh_disallowed`
- Emits: `CredentialUseAdmissionResolved`
- To: `ReauthRequired`

### `ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidReleased`
- From: `Released`
- On: `ResolveOAuthLoginCredentialDisposition`(credential_present, force_refresh, refresh_allowed)
- Guards:
  - `refresh_disallowed`
- Emits: `CredentialUseAdmissionResolved`
- To: `Released`

### `ResolveSourceCredentialPublicationNewMaterialValid`
- From: `Valid`
- On: `ResolveSourceCredentialPublication`(credential_material_fingerprint)
- Guards:
  - `source_credential_material_differs`
- Emits: `SourceCredentialPublicationResolved`
- To: `Valid`

### `ResolveSourceCredentialPublicationNewMaterialExpiring`
- From: `Expiring`
- On: `ResolveSourceCredentialPublication`(credential_material_fingerprint)
- Guards:
  - `source_credential_material_differs`
- Emits: `SourceCredentialPublicationResolved`
- To: `Expiring`

### `ResolveSourceCredentialPublicationNewMaterialExpired`
- From: `Expired`
- On: `ResolveSourceCredentialPublication`(credential_material_fingerprint)
- Guards:
  - `source_credential_material_differs`
- Emits: `SourceCredentialPublicationResolved`
- To: `Expired`

### `ResolveSourceCredentialPublicationNewMaterialRefreshing`
- From: `Refreshing`
- On: `ResolveSourceCredentialPublication`(credential_material_fingerprint)
- Guards:
  - `source_credential_material_differs`
- Emits: `SourceCredentialPublicationResolved`
- To: `Refreshing`

### `ResolveSourceCredentialPublicationNewMaterialReauthRequired`
- From: `ReauthRequired`
- On: `ResolveSourceCredentialPublication`(credential_material_fingerprint)
- Guards:
  - `source_credential_material_differs`
- Emits: `SourceCredentialPublicationResolved`
- To: `ReauthRequired`

### `ResolveSourceCredentialPublicationNewMaterialReleased`
- From: `Released`
- On: `ResolveSourceCredentialPublication`(credential_material_fingerprint)
- Guards:
  - `source_credential_material_differs`
- Emits: `SourceCredentialPublicationResolved`
- To: `Released`

### `ResolveSourceCredentialPublicationRenewalExpiring`
- From: `Expiring`
- On: `ResolveSourceCredentialPublication`(credential_material_fingerprint)
- Guards:
  - `source_credential_material_recorded`
- Emits: `SourceCredentialPublicationResolved`
- To: `Expiring`

### `ResolveSourceCredentialPublicationRenewalExpired`
- From: `Expired`
- On: `ResolveSourceCredentialPublication`(credential_material_fingerprint)
- Guards:
  - `source_credential_material_recorded`
- Emits: `SourceCredentialPublicationResolved`
- To: `Expired`

### `ResolveSourceCredentialPublicationAlreadyPublishedValid`
- From: `Valid`
- On: `ResolveSourceCredentialPublication`(credential_material_fingerprint)
- Guards:
  - `source_credential_material_recorded`
- Emits: `SourceCredentialPublicationResolved`
- To: `Valid`

### `ResolveSourceCredentialPublicationAlreadyPublishedRefreshing`
- From: `Refreshing`
- On: `ResolveSourceCredentialPublication`(credential_material_fingerprint)
- Guards:
  - `source_credential_material_recorded`
- Emits: `SourceCredentialPublicationResolved`
- To: `Refreshing`

### `ResolveSourceCredentialPublicationAlreadyPublishedReauthRequired`
- From: `ReauthRequired`
- On: `ResolveSourceCredentialPublication`(credential_material_fingerprint)
- Guards:
  - `source_credential_material_recorded`
- Emits: `SourceCredentialPublicationResolved`
- To: `ReauthRequired`

### `ResolveSourceCredentialPublicationAlreadyPublishedReleased`
- From: `Released`
- On: `ResolveSourceCredentialPublication`(credential_material_fingerprint)
- Guards:
  - `source_credential_material_recorded`
- Emits: `SourceCredentialPublicationResolved`
- To: `Released`

### `AcquireFromExpiring`
- From: `Expiring`
- On: `Acquire`(expires_at_ts, credential_published_at_millis, credential_material_fingerprint)
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `AcquireFromExpired`
- From: `Expired`
- On: `Acquire`(expires_at_ts, credential_published_at_millis, credential_material_fingerprint)
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `MarkPublicationRefusedFromValid`
- From: `Valid`
- On: `MarkPublicationRefused`(refused_credential_generation, refused_credential_material_fingerprint)
- Guards:
  - `refused_publication_current`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `MarkPublicationRefusedFromExpiring`
- From: `Expiring`
- On: `MarkPublicationRefused`(refused_credential_generation, refused_credential_material_fingerprint)
- Guards:
  - `refused_publication_current`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `MarkPublicationRefusedFromExpired`
- From: `Expired`
- On: `MarkPublicationRefused`(refused_credential_generation, refused_credential_material_fingerprint)
- Guards:
  - `refused_publication_current`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `MarkPublicationRefusedFromRefreshing`
- From: `Refreshing`
- On: `MarkPublicationRefused`(refused_credential_generation, refused_credential_material_fingerprint)
- Guards:
  - `refused_publication_current`
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `MarkPublicationRefusedSupersededValid`
- From: `Valid`
- On: `MarkPublicationRefused`(refused_credential_generation, refused_credential_material_fingerprint)
- Guards:
  - `refused_publication_superseded`
- Emits: `EmitLifecycleEvent`
- To: `Valid`

### `MarkPublicationRefusedSupersededExpiring`
- From: `Expiring`
- On: `MarkPublicationRefused`(refused_credential_generation, refused_credential_material_fingerprint)
- Guards:
  - `refused_publication_superseded`
- Emits: `EmitLifecycleEvent`
- To: `Expiring`

### `MarkPublicationRefusedSupersededExpired`
- From: `Expired`
- On: `MarkPublicationRefused`(refused_credential_generation, refused_credential_material_fingerprint)
- Guards:
  - `refused_publication_superseded`
- Emits: `EmitLifecycleEvent`
- To: `Expired`

### `MarkPublicationRefusedSupersededRefreshing`
- From: `Refreshing`
- On: `MarkPublicationRefused`(refused_credential_generation, refused_credential_material_fingerprint)
- Guards:
  - `refused_publication_superseded`
- Emits: `EmitLifecycleEvent`
- To: `Refreshing`

### `MarkPublicationRefusedWithdrawnReauthRequired`
- From: `ReauthRequired`
- On: `MarkPublicationRefused`(refused_credential_generation, refused_credential_material_fingerprint)
- Emits: `EmitLifecycleEvent`
- To: `ReauthRequired`

### `MarkPublicationRefusedWithdrawnReleased`
- From: `Released`
- On: `MarkPublicationRefused`(refused_credential_generation, refused_credential_material_fingerprint)
- Emits: `EmitLifecycleEvent`
- To: `Released`

### `ResolveStoredPublicationAdoptionTakeReauthRequired`
- From: `ReauthRequired`
- On: `ResolveStoredPublicationAdoption`(stored_published_at_millis)
- Guards:
  - `stored_publication_later_than_refused`
- Emits: `StoredPublicationAdoptionResolved`
- To: `ReauthRequired`

### `ResolveStoredPublicationAdoptionKeepRefusedReauthRequired`
- From: `ReauthRequired`
- On: `ResolveStoredPublicationAdoption`(stored_published_at_millis)
- Guards:
  - `stored_publication_not_later_than_refused`
- Emits: `StoredPublicationAdoptionResolved`
- To: `ReauthRequired`

### `ResolveStoredPublicationAdoptionKeepValid`
- From: `Valid`
- On: `ResolveStoredPublicationAdoption`(stored_published_at_millis)
- Emits: `StoredPublicationAdoptionResolved`
- To: `Valid`

### `ResolveStoredPublicationAdoptionKeepExpiring`
- From: `Expiring`
- On: `ResolveStoredPublicationAdoption`(stored_published_at_millis)
- Emits: `StoredPublicationAdoptionResolved`
- To: `Expiring`

### `ResolveStoredPublicationAdoptionKeepExpired`
- From: `Expired`
- On: `ResolveStoredPublicationAdoption`(stored_published_at_millis)
- Emits: `StoredPublicationAdoptionResolved`
- To: `Expired`

### `ResolveStoredPublicationAdoptionKeepRefreshing`
- From: `Refreshing`
- On: `ResolveStoredPublicationAdoption`(stored_published_at_millis)
- Emits: `StoredPublicationAdoptionResolved`
- To: `Refreshing`

### `ResolveStoredPublicationAdoptionKeepReleased`
- From: `Released`
- On: `ResolveStoredPublicationAdoption`(stored_published_at_millis)
- Emits: `StoredPublicationAdoptionResolved`
- To: `Released`

### `ResolveFallbackResumeAdmissionAdmitValid`
- From: `Valid`
- On: `ResolveFallbackResumeAdmission`()
- Guards:
  - `credential_present`
- Emits: `FallbackResumeAdmissionResolved`
- To: `Valid`

### `ResolveFallbackResumeAdmissionAdmitExpiring`
- From: `Expiring`
- On: `ResolveFallbackResumeAdmission`()
- Guards:
  - `credential_present`
- Emits: `FallbackResumeAdmissionResolved`
- To: `Expiring`

### `ResolveFallbackResumeAdmissionAdmitExpired`
- From: `Expired`
- On: `ResolveFallbackResumeAdmission`()
- Guards:
  - `credential_present`
- Emits: `FallbackResumeAdmissionResolved`
- To: `Expired`

### `ResolveFallbackResumeAdmissionAdmitRefreshing`
- From: `Refreshing`
- On: `ResolveFallbackResumeAdmission`()
- Guards:
  - `credential_present`
- Emits: `FallbackResumeAdmissionResolved`
- To: `Refreshing`

### `ResolveFallbackResumeAdmissionHoldNoCredentialValid`
- From: `Valid`
- On: `ResolveFallbackResumeAdmission`()
- Guards:
  - `no_credential`
- Emits: `FallbackResumeAdmissionResolved`
- To: `Valid`

### `ResolveFallbackResumeAdmissionHoldNoCredentialExpiring`
- From: `Expiring`
- On: `ResolveFallbackResumeAdmission`()
- Guards:
  - `no_credential`
- Emits: `FallbackResumeAdmissionResolved`
- To: `Expiring`

### `ResolveFallbackResumeAdmissionHoldNoCredentialExpired`
- From: `Expired`
- On: `ResolveFallbackResumeAdmission`()
- Guards:
  - `no_credential`
- Emits: `FallbackResumeAdmissionResolved`
- To: `Expired`

### `ResolveFallbackResumeAdmissionHoldNoCredentialRefreshing`
- From: `Refreshing`
- On: `ResolveFallbackResumeAdmission`()
- Guards:
  - `no_credential`
- Emits: `FallbackResumeAdmissionResolved`
- To: `Refreshing`

### `ResolveFallbackResumeAdmissionHoldNewSignInReauthRequired`
- From: `ReauthRequired`
- On: `ResolveFallbackResumeAdmission`()
- Emits: `FallbackResumeAdmissionResolved`
- To: `ReauthRequired`

### `ResolveFallbackResumeAdmissionHoldAbsentReleased`
- From: `Released`
- On: `ResolveFallbackResumeAdmission`()
- Emits: `FallbackResumeAdmissionResolved`
- To: `Released`

## Coverage
### Code Anchors
- `auth_lease_handle` (machine `AuthMachine`): `crates/meerkat-runtime/src/handles/auth_lease.rs` — per-binding AuthMachine registry; AuthLeaseHandle trait impl drives acquire, observe credential freshness, expiring, expired, refresh, reauth, publication refusal, release, source-credential publication, stored-publication adoption (the verdict and the restore of a refused lease it asks for), fallback-resume admission, lifecycle event, and wake loop DSL transitions through it
- `oauth_flow_handle` (machine `AuthMachine`): `crates/meerkat-runtime/src/handles/oauth_flow.rs` — per-binding AuthMachine-owned OAuth browser and device flow lifecycle authority for admit, verify, begin poll, finish poll, consume, expire, valid, expiring, expired, refreshing, and reauth required phases

### Scenarios
- `acquire_expire_refresh_complete` — lease transitions through valid, expiring, expired, refreshing, and back to valid on successful refresh
- `reauth_release_and_publication` — reauth required from valid/expiring/expired/refreshing, observe credential freshness for released state, release lease, emit lifecycle event, and wake refresh loop publication
- `oauth_browser_flow_lifecycle` — OAuth browser flow admit, verify, consume, and expire operations stay under the per-binding AuthMachine lifecycle authority
- `oauth_device_flow_lifecycle` — OAuth device flow admit, verify, begin poll, finish poll, consume, and expire operations stay under the per-binding AuthMachine lifecycle authority
- `publication_refusal` — a consumer's refusal names the publication it refuses by credential generation and recorded fingerprint: it withdraws the lease to reauth required only while the lease carries that publication, and a late refusal of an earlier or another value, or of a lease already refused or released, changes nothing
- `source_credential_publication` — a publisher that re-reads its credential value from a source asks for the publication verdict with the value's fingerprint and acquires only on publish: a new value publishes, the recorded value publishes again only when its declared freshness window ran out, and a refused or logged-out value is never published again
- `stored_publication_adoption` — a shell that read the credential's stored record asks whether the lease takes it, with the record's publication time, and restores the lease from the record only on take: a lease that requires a new sign-in for a credential it holds takes a record published strictly after that credential, and no other lease takes a record; the restore makes the record's time the lease's own, so a record is taken at most once; and every restore that gives a lease another publication than the last one it carried (the credential it holds, or the one it withdrew) advances the lease's generation, so a late refusal of the earlier publication names a superseded one
- `fallback_resume_admission` — a session that already runs on its model fallback target asks before each request whether the target's credential lets the request go on: a lease that holds a credential and requires no new sign-in is admitted while it is valid, expiring, expired or refreshing, so the request's own credential resolution uses or refreshes it; a lease that requires a new sign-in is held under that name; a lease that holds no credential and a released lease are held as absent; the verdict changes nothing
