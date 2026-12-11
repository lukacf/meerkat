---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Acquire " \o IF ((0..2) # {} /\ (OptionStringValues) # {} /\ (OptionU64Values) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:MarkExpiring " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveCredentialFreshness " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:BeginRefresh " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:CompleteRefresh " \o IF ((0..2) # {} /\ (OptionU64Values) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RefreshFailed " \o IF ((RefreshFailureDispositionValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:MarkReauthRequired " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClearCredentialLifecycle " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ReleaseCredentialLifecycle " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:BeginRelease " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Release " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RestoreAuthoritySnapshot " \o IF ((0..2) # {} /\ (AuthLifecyclePhaseValues) # {} /\ (BOOLEAN) # {} /\ (InputSamples_RestoreAuthoritySnapshot_last_refresh) # {} /\ (InputSamples_RestoreAuthoritySnapshot_refresh_attempt) # {} /\ (OptionU64Values) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RestoreCredentialLifecycleSnapshot " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (InputSamples_RestoreCredentialLifecycleSnapshot_last_refresh) # {} /\ (InputSamples_RestoreCredentialLifecycleSnapshot_refresh_attempt) # {} /\ (OptionAuthLifecyclePhaseValues) # {} /\ (OptionU64Values) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RestoreOAuthBrowserFlow " \o IF ((OptionStringValues) # {} /\ (OptionU64Values) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RestoreOAuthDeviceFlow " \o IF ((OptionStringValues) # {} /\ (OptionU64Values) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RestoreOAuthDevicePoll " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AdmitOAuthBrowserFlow " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:VerifyOAuthBrowserFlow " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ConsumeOAuthBrowserFlow " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ExpireOAuthBrowserFlow " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AdmitOAuthDeviceFlow " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ConfirmOAuthDurableAdmission " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:VerifyOAuthDeviceFlow " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:BeginOAuthDevicePoll " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:FinishOAuthDevicePoll " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ConsumeOAuthDeviceFlow " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ExpireOAuthDeviceFlow " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRefreshFailureDisposition " \o IF ((BOOLEAN) # {} /\ (OptionStringValues) # {} /\ (OptionU64Values) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveCredentialUseAdmission " \o IF ((CredentialUseIntentValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveOAuthLoginCredentialDisposition " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveSourceCredentialPublication " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:MarkPublicationRefused " \o IF ((0..2) # {} /\ (OptionStringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveStoredPublicationAdoption " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveFallbackResumeAdmission " \o IF (TRUE) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_Acquire(arg_credential_material_fingerprint) ==
    /\ phase = "Valid" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released"
    /\ (IF (arg_credential_material_fingerprint = None) THEN TRUE ELSE (credential_material_fingerprint # arg_credential_material_fingerprint))

GuardEnabled_MarkExpiring ==
    /\ phase = "Valid"

GuardEnabled_ObserveCredentialFreshnessValid(now_ts, refresh_window_secs) ==
    /\ phase = "Valid"
    /\ (IF (expires_at = None) THEN TRUE ELSE ((now_ts < (IF "value" \in DOMAIN expires_at THEN expires_at["value"] ELSE None)) /\ ((now_ts + refresh_window_secs) <= (IF "value" \in DOMAIN expires_at THEN expires_at["value"] ELSE None))))

GuardEnabled_ObserveCredentialFreshnessExpiringFromValid(now_ts, refresh_window_secs) ==
    /\ phase = "Valid"
    /\ (IF (expires_at = None) THEN FALSE ELSE ((now_ts < (IF "value" \in DOMAIN expires_at THEN expires_at["value"] ELSE None)) /\ ((IF "value" \in DOMAIN expires_at THEN expires_at["value"] ELSE None) < (now_ts + refresh_window_secs))))

GuardEnabled_ObserveCredentialFreshnessExpiredFromValid(now_ts) ==
    /\ phase = "Valid"
    /\ (IF (expires_at = None) THEN FALSE ELSE ((IF "value" \in DOMAIN expires_at THEN expires_at["value"] ELSE None) <= now_ts))

GuardEnabled_ObserveCredentialFreshnessExpiring(now_ts) ==
    /\ phase = "Expiring"
    /\ (IF (expires_at = None) THEN TRUE ELSE (now_ts < (IF "value" \in DOMAIN expires_at THEN expires_at["value"] ELSE None)))

GuardEnabled_ObserveCredentialFreshnessExpiredFromExpiring(now_ts) ==
    /\ phase = "Expiring"
    /\ (IF (expires_at = None) THEN FALSE ELSE ((IF "value" \in DOMAIN expires_at THEN expires_at["value"] ELSE None) <= now_ts))

GuardEnabled_ObserveCredentialFreshnessExpired ==
    /\ phase = "Expired"

GuardEnabled_ObserveCredentialFreshnessRefreshing ==
    /\ phase = "Refreshing"

GuardEnabled_ObserveCredentialFreshnessReauthRequired ==
    /\ phase = "ReauthRequired"

GuardEnabled_ObserveCredentialFreshnessReleased ==
    /\ phase = "Released"

GuardEnabled_BeginRefreshFromValid ==
    /\ phase = "Valid"

GuardEnabled_BeginRefreshFromExpiring ==
    /\ phase = "Expiring"

GuardEnabled_BeginRefreshFromExpired ==
    /\ phase = "Expired"

GuardEnabled_CompleteRefresh(new_expires_at, now_ts) ==
    /\ phase = "Refreshing"
    /\ (IF (new_expires_at = None) THEN TRUE ELSE (now_ts < (IF "value" \in DOMAIN new_expires_at THEN new_expires_at["value"] ELSE None)))

GuardEnabled_ResolveRefreshFailureDispositionTransientRefreshing(http_status, oauth_error_code, local_credential_unusable) ==
    /\ phase = "Refreshing"
    /\ ((local_credential_unusable = FALSE) /\ (http_status # Some(401)) /\ (http_status # Some(403)) /\ (oauth_error_code # Some("invalid_grant")) /\ (oauth_error_code # Some("invalid_client")) /\ (oauth_error_code # Some("unauthorized_client")) /\ (oauth_error_code # Some("invalid_scope")) /\ (oauth_error_code # Some("access_denied")) /\ (oauth_error_code # Some("permission_denied")) /\ (oauth_error_code # Some("expired_token")) /\ (oauth_error_code # Some("bad_refresh_token")))

GuardEnabled_ResolveRefreshFailureDispositionPermanentRefreshing(http_status, oauth_error_code, local_credential_unusable) ==
    /\ phase = "Refreshing"
    /\ (IF (local_credential_unusable = TRUE) THEN TRUE ELSE (IF (http_status = Some(401)) THEN TRUE ELSE (IF (http_status = Some(403)) THEN TRUE ELSE (IF (oauth_error_code = Some("invalid_grant")) THEN TRUE ELSE (IF (oauth_error_code = Some("invalid_client")) THEN TRUE ELSE (IF (oauth_error_code = Some("unauthorized_client")) THEN TRUE ELSE (IF (oauth_error_code = Some("invalid_scope")) THEN TRUE ELSE (IF (oauth_error_code = Some("access_denied")) THEN TRUE ELSE (IF (oauth_error_code = Some("permission_denied")) THEN TRUE ELSE (IF (oauth_error_code = Some("expired_token")) THEN TRUE ELSE (oauth_error_code = Some("bad_refresh_token"))))))))))))

GuardEnabled_RefreshFailedTransient(disposition) ==
    /\ phase = "Refreshing"
    /\ (disposition = "Transient")

GuardEnabled_RefreshFailedPermanent(disposition) ==
    /\ phase = "Refreshing"
    /\ (disposition = "ReauthRequired")

GuardEnabled_MarkReauthRequiredFromValid ==
    /\ phase = "Valid"

GuardEnabled_MarkReauthRequiredFromExpiring ==
    /\ phase = "Expiring"

GuardEnabled_MarkReauthRequiredFromExpired ==
    /\ phase = "Expired"

GuardEnabled_MarkReauthRequiredFromRefreshing ==
    /\ phase = "Refreshing"

GuardEnabled_ClearCredentialLifecycle ==
    /\ phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released"

GuardEnabled_ReleaseCredentialLifecycleWithOAuth ==
    /\ phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released"
    /\ (oauth_outstanding_flow_count > 0)

GuardEnabled_ReleaseCredentialLifecycleWithoutOAuth ==
    /\ phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released"
    /\ (oauth_outstanding_flow_count = 0)

GuardEnabled_BeginReleaseDrainingOAuthFlowsValid ==
    /\ phase = "Valid"
    /\ (oauth_outstanding_flow_count > 0)

GuardEnabled_BeginReleaseDrainingOAuthFlowsExpiring ==
    /\ phase = "Expiring"
    /\ (oauth_outstanding_flow_count > 0)

GuardEnabled_BeginReleaseDrainingOAuthFlowsExpired ==
    /\ phase = "Expired"
    /\ (oauth_outstanding_flow_count > 0)

GuardEnabled_BeginReleaseDrainingOAuthFlowsRefreshing ==
    /\ phase = "Refreshing"
    /\ (oauth_outstanding_flow_count > 0)

GuardEnabled_BeginReleaseDrainingOAuthFlowsReauthRequired ==
    /\ phase = "ReauthRequired"
    /\ (oauth_outstanding_flow_count > 0)

GuardEnabled_BeginReleaseWithoutOAuthFlowsValid ==
    /\ phase = "Valid"
    /\ (oauth_outstanding_flow_count = 0)

GuardEnabled_BeginReleaseWithoutOAuthFlowsExpiring ==
    /\ phase = "Expiring"
    /\ (oauth_outstanding_flow_count = 0)

GuardEnabled_BeginReleaseWithoutOAuthFlowsExpired ==
    /\ phase = "Expired"
    /\ (oauth_outstanding_flow_count = 0)

GuardEnabled_BeginReleaseWithoutOAuthFlowsRefreshing ==
    /\ phase = "Refreshing"
    /\ (oauth_outstanding_flow_count = 0)

GuardEnabled_BeginReleaseWithoutOAuthFlowsReauthRequired ==
    /\ phase = "ReauthRequired"
    /\ (oauth_outstanding_flow_count = 0)

GuardEnabled_BeginReleaseReleased ==
    /\ phase = "Released"

GuardEnabled_Release ==
    /\ phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released"
    /\ (oauth_outstanding_flow_count = 0)

GuardEnabled_RestoreCredentialLifecycleSnapshotValid(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation) ==
    /\ phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released"
    /\ ((lifecycle_phase = Some("Valid")) /\ arg_credential_present /\ (arg_credential_published_at_millis # None))
    /\ (IF (arg_adopted_marker_generation = None) THEN TRUE ELSE ((IF "value" \in DOMAIN arg_adopted_marker_generation THEN arg_adopted_marker_generation["value"] ELSE None) < arg_credential_generation))

GuardEnabled_RestoreCredentialLifecycleSnapshotExpiring(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation) ==
    /\ phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released"
    /\ ((lifecycle_phase = Some("Expiring")) /\ arg_credential_present /\ (arg_credential_published_at_millis # None))
    /\ (IF (arg_adopted_marker_generation = None) THEN TRUE ELSE ((IF "value" \in DOMAIN arg_adopted_marker_generation THEN arg_adopted_marker_generation["value"] ELSE None) < arg_credential_generation))

GuardEnabled_RestoreCredentialLifecycleSnapshotRefreshing(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation) ==
    /\ phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released"
    /\ ((lifecycle_phase = Some("Refreshing")) /\ arg_credential_present /\ (arg_credential_published_at_millis # None))
    /\ (IF (arg_adopted_marker_generation = None) THEN TRUE ELSE ((IF "value" \in DOMAIN arg_adopted_marker_generation THEN arg_adopted_marker_generation["value"] ELSE None) < arg_credential_generation))

GuardEnabled_RestoreCredentialLifecycleSnapshotExpired(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation) ==
    /\ phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released"
    /\ ((lifecycle_phase = Some("Expired")) /\ arg_credential_present /\ (arg_credential_published_at_millis # None))
    /\ (IF (arg_adopted_marker_generation = None) THEN TRUE ELSE ((IF "value" \in DOMAIN arg_adopted_marker_generation THEN arg_adopted_marker_generation["value"] ELSE None) < arg_credential_generation))

GuardEnabled_RestoreCredentialLifecycleSnapshotReauthRequired(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation) ==
    /\ phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released"
    /\ ((lifecycle_phase = Some("ReauthRequired")) /\ arg_credential_present /\ (arg_credential_published_at_millis # None))
    /\ (IF (arg_adopted_marker_generation = None) THEN TRUE ELSE ((IF "value" \in DOMAIN arg_adopted_marker_generation THEN arg_adopted_marker_generation["value"] ELSE None) < arg_credential_generation))

GuardEnabled_RestoreCredentialLifecycleSnapshotNoCredentialWithOAuth(lifecycle_phase, arg_credential_present, restored_oauth_membership_observed) ==
    /\ phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released"
    /\ (IF (arg_credential_present = FALSE) THEN TRUE ELSE (IF (lifecycle_phase = None) THEN TRUE ELSE (lifecycle_phase = Some("Released"))))
    /\ (IF (oauth_outstanding_flow_count > 0) THEN TRUE ELSE restored_oauth_membership_observed)

GuardEnabled_RestoreCredentialLifecycleSnapshotNoCredentialWithoutOAuth(lifecycle_phase, arg_credential_present, restored_oauth_membership_observed) ==
    /\ phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released"
    /\ (IF (arg_credential_present = FALSE) THEN TRUE ELSE (IF (lifecycle_phase = None) THEN TRUE ELSE (lifecycle_phase = Some("Released"))))
    /\ ((oauth_outstanding_flow_count = 0) /\ (restored_oauth_membership_observed = FALSE))

GuardEnabled_RestoreAuthoritySnapshotValid(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis) ==
    /\ phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released"
    /\ ((lifecycle_phase = "Valid") /\ arg_credential_present /\ (arg_credential_published_at_millis # None))

GuardEnabled_RestoreAuthoritySnapshotExpiring(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis) ==
    /\ phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released"
    /\ ((lifecycle_phase = "Expiring") /\ arg_credential_present /\ (arg_credential_published_at_millis # None))

GuardEnabled_RestoreAuthoritySnapshotRefreshing(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis) ==
    /\ phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released"
    /\ ((lifecycle_phase = "Refreshing") /\ arg_credential_present /\ (arg_credential_published_at_millis # None))

GuardEnabled_RestoreAuthoritySnapshotExpired(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis) ==
    /\ phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released"
    /\ ((lifecycle_phase = "Expired") /\ arg_credential_present /\ (arg_credential_published_at_millis # None))

GuardEnabled_RestoreAuthoritySnapshotReauthRequired(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis) ==
    /\ phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released"
    /\ ((lifecycle_phase = "ReauthRequired") /\ (IF (arg_credential_present = FALSE) THEN TRUE ELSE (arg_credential_published_at_millis # None)))

GuardEnabled_RestoreAuthoritySnapshotReleased(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis) ==
    /\ phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released"
    /\ ((lifecycle_phase = "Released") /\ (arg_credential_present = FALSE) /\ (arg_credential_published_at_millis = None) /\ (oauth_outstanding_flow_count = 0))

GuardEnabled_RestoreOAuthBrowserFlowValid(provider, redirect_uri, expires_at_millis) ==
    /\ phase = "Valid"
    /\ (release_draining = FALSE)
    /\ (provider # None)
    /\ (redirect_uri # None)
    /\ (expires_at_millis # None)

GuardEnabled_RestoreOAuthBrowserFlowExpiring(provider, redirect_uri, expires_at_millis) ==
    /\ phase = "Expiring"
    /\ (release_draining = FALSE)
    /\ (provider # None)
    /\ (redirect_uri # None)
    /\ (expires_at_millis # None)

GuardEnabled_RestoreOAuthBrowserFlowExpired(provider, redirect_uri, expires_at_millis) ==
    /\ phase = "Expired"
    /\ (release_draining = FALSE)
    /\ (provider # None)
    /\ (redirect_uri # None)
    /\ (expires_at_millis # None)

GuardEnabled_RestoreOAuthBrowserFlowRefreshing(provider, redirect_uri, expires_at_millis) ==
    /\ phase = "Refreshing"
    /\ (release_draining = FALSE)
    /\ (provider # None)
    /\ (redirect_uri # None)
    /\ (expires_at_millis # None)

GuardEnabled_RestoreOAuthBrowserFlowReauthRequired(provider, redirect_uri, expires_at_millis) ==
    /\ phase = "ReauthRequired"
    /\ (release_draining = FALSE)
    /\ (provider # None)
    /\ (redirect_uri # None)
    /\ (expires_at_millis # None)

GuardEnabled_RestoreOAuthDeviceFlowValid(provider, expires_at_millis) ==
    /\ phase = "Valid"
    /\ (release_draining = FALSE)
    /\ (provider # None)
    /\ (expires_at_millis # None)

GuardEnabled_RestoreOAuthDeviceFlowExpiring(provider, expires_at_millis) ==
    /\ phase = "Expiring"
    /\ (release_draining = FALSE)
    /\ (provider # None)
    /\ (expires_at_millis # None)

GuardEnabled_RestoreOAuthDeviceFlowExpired(provider, expires_at_millis) ==
    /\ phase = "Expired"
    /\ (release_draining = FALSE)
    /\ (provider # None)
    /\ (expires_at_millis # None)

GuardEnabled_RestoreOAuthDeviceFlowRefreshing(provider, expires_at_millis) ==
    /\ phase = "Refreshing"
    /\ (release_draining = FALSE)
    /\ (provider # None)
    /\ (expires_at_millis # None)

GuardEnabled_RestoreOAuthDeviceFlowReauthRequired(provider, expires_at_millis) ==
    /\ phase = "ReauthRequired"
    /\ (release_draining = FALSE)
    /\ (provider # None)
    /\ (expires_at_millis # None)

GuardEnabled_RestoreOAuthDevicePollValid(flow_id) ==
    /\ phase = "Valid"
    /\ (release_draining = FALSE)
    /\ (flow_id \in oauth_device_flow_ids)

GuardEnabled_RestoreOAuthDevicePollExpiring(flow_id) ==
    /\ phase = "Expiring"
    /\ (release_draining = FALSE)
    /\ (flow_id \in oauth_device_flow_ids)

GuardEnabled_RestoreOAuthDevicePollExpired(flow_id) ==
    /\ phase = "Expired"
    /\ (release_draining = FALSE)
    /\ (flow_id \in oauth_device_flow_ids)

GuardEnabled_RestoreOAuthDevicePollRefreshing(flow_id) ==
    /\ phase = "Refreshing"
    /\ (release_draining = FALSE)
    /\ (flow_id \in oauth_device_flow_ids)

GuardEnabled_RestoreOAuthDevicePollReauthRequired(flow_id) ==
    /\ phase = "ReauthRequired"
    /\ (release_draining = FALSE)
    /\ (flow_id \in oauth_device_flow_ids)

GuardEnabled_AdmitOAuthBrowserFlowValid(flow_id, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ phase = "Valid"
    /\ (release_draining = FALSE)
    /\ ((flow_id \in oauth_browser_flow_ids) = FALSE)
    /\ (oauth_outstanding_flow_count < max_outstanding_flows)
    /\ (observed_global_outstanding_flows < max_outstanding_flows)

GuardEnabled_AdmitOAuthBrowserFlowExpiring(flow_id, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ phase = "Expiring"
    /\ (release_draining = FALSE)
    /\ ((flow_id \in oauth_browser_flow_ids) = FALSE)
    /\ (oauth_outstanding_flow_count < max_outstanding_flows)
    /\ (observed_global_outstanding_flows < max_outstanding_flows)

GuardEnabled_AdmitOAuthBrowserFlowExpired(flow_id, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ phase = "Expired"
    /\ (release_draining = FALSE)
    /\ ((flow_id \in oauth_browser_flow_ids) = FALSE)
    /\ (oauth_outstanding_flow_count < max_outstanding_flows)
    /\ (observed_global_outstanding_flows < max_outstanding_flows)

GuardEnabled_AdmitOAuthBrowserFlowRefreshing(flow_id, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ phase = "Refreshing"
    /\ (release_draining = FALSE)
    /\ ((flow_id \in oauth_browser_flow_ids) = FALSE)
    /\ (oauth_outstanding_flow_count < max_outstanding_flows)
    /\ (observed_global_outstanding_flows < max_outstanding_flows)

GuardEnabled_AdmitOAuthBrowserFlowReauthRequired(flow_id, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ phase = "ReauthRequired"
    /\ (release_draining = FALSE)
    /\ ((flow_id \in oauth_browser_flow_ids) = FALSE)
    /\ (oauth_outstanding_flow_count < max_outstanding_flows)
    /\ (observed_global_outstanding_flows < max_outstanding_flows)

GuardEnabled_ReopenReleasedForOAuthBrowserFlowAdmission(max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ phase = "Released"
    /\ ((credential_present = FALSE) /\ (credential_published_at_millis = None))
    /\ (oauth_outstanding_flow_count = 0)
    /\ (oauth_outstanding_flow_count < max_outstanding_flows)
    /\ (observed_global_outstanding_flows < max_outstanding_flows)

GuardEnabled_VerifyOAuthBrowserFlowValid(flow_id, provider, redirect_uri, now_millis) ==
    /\ phase = "Valid"
    /\ (flow_id \in oauth_browser_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_providers THEN oauth_browser_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_redirect_uris) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_redirect_uris THEN oauth_browser_flow_redirect_uris[flow_id] ELSE "None")) ELSE None) = Some(redirect_uri))
    /\ ((flow_id \in DOMAIN oauth_browser_flow_expires_at_millis) /\ (now_millis <= (oauth_browser_flow_expires_at_millis)[flow_id]))

GuardEnabled_VerifyOAuthBrowserFlowExpiring(flow_id, provider, redirect_uri, now_millis) ==
    /\ phase = "Expiring"
    /\ (flow_id \in oauth_browser_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_providers THEN oauth_browser_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_redirect_uris) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_redirect_uris THEN oauth_browser_flow_redirect_uris[flow_id] ELSE "None")) ELSE None) = Some(redirect_uri))
    /\ ((flow_id \in DOMAIN oauth_browser_flow_expires_at_millis) /\ (now_millis <= (oauth_browser_flow_expires_at_millis)[flow_id]))

GuardEnabled_VerifyOAuthBrowserFlowExpired(flow_id, provider, redirect_uri, now_millis) ==
    /\ phase = "Expired"
    /\ (flow_id \in oauth_browser_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_providers THEN oauth_browser_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_redirect_uris) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_redirect_uris THEN oauth_browser_flow_redirect_uris[flow_id] ELSE "None")) ELSE None) = Some(redirect_uri))
    /\ ((flow_id \in DOMAIN oauth_browser_flow_expires_at_millis) /\ (now_millis <= (oauth_browser_flow_expires_at_millis)[flow_id]))

GuardEnabled_VerifyOAuthBrowserFlowRefreshing(flow_id, provider, redirect_uri, now_millis) ==
    /\ phase = "Refreshing"
    /\ (flow_id \in oauth_browser_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_providers THEN oauth_browser_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_redirect_uris) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_redirect_uris THEN oauth_browser_flow_redirect_uris[flow_id] ELSE "None")) ELSE None) = Some(redirect_uri))
    /\ ((flow_id \in DOMAIN oauth_browser_flow_expires_at_millis) /\ (now_millis <= (oauth_browser_flow_expires_at_millis)[flow_id]))

GuardEnabled_VerifyOAuthBrowserFlowReauthRequired(flow_id, provider, redirect_uri, now_millis) ==
    /\ phase = "ReauthRequired"
    /\ (flow_id \in oauth_browser_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_providers THEN oauth_browser_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_redirect_uris) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_redirect_uris THEN oauth_browser_flow_redirect_uris[flow_id] ELSE "None")) ELSE None) = Some(redirect_uri))
    /\ ((flow_id \in DOMAIN oauth_browser_flow_expires_at_millis) /\ (now_millis <= (oauth_browser_flow_expires_at_millis)[flow_id]))

GuardEnabled_ConsumeOAuthBrowserFlowValid(flow_id, provider, redirect_uri, now_millis) ==
    /\ phase = "Valid"
    /\ (flow_id \in oauth_browser_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_providers THEN oauth_browser_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_redirect_uris) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_redirect_uris THEN oauth_browser_flow_redirect_uris[flow_id] ELSE "None")) ELSE None) = Some(redirect_uri))
    /\ ((flow_id \in DOMAIN oauth_browser_flow_expires_at_millis) /\ (now_millis <= (oauth_browser_flow_expires_at_millis)[flow_id]))

GuardEnabled_ConsumeOAuthBrowserFlowExpiring(flow_id, provider, redirect_uri, now_millis) ==
    /\ phase = "Expiring"
    /\ (flow_id \in oauth_browser_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_providers THEN oauth_browser_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_redirect_uris) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_redirect_uris THEN oauth_browser_flow_redirect_uris[flow_id] ELSE "None")) ELSE None) = Some(redirect_uri))
    /\ ((flow_id \in DOMAIN oauth_browser_flow_expires_at_millis) /\ (now_millis <= (oauth_browser_flow_expires_at_millis)[flow_id]))

GuardEnabled_ConsumeOAuthBrowserFlowExpired(flow_id, provider, redirect_uri, now_millis) ==
    /\ phase = "Expired"
    /\ (flow_id \in oauth_browser_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_providers THEN oauth_browser_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_redirect_uris) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_redirect_uris THEN oauth_browser_flow_redirect_uris[flow_id] ELSE "None")) ELSE None) = Some(redirect_uri))
    /\ ((flow_id \in DOMAIN oauth_browser_flow_expires_at_millis) /\ (now_millis <= (oauth_browser_flow_expires_at_millis)[flow_id]))

GuardEnabled_ConsumeOAuthBrowserFlowRefreshing(flow_id, provider, redirect_uri, now_millis) ==
    /\ phase = "Refreshing"
    /\ (flow_id \in oauth_browser_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_providers THEN oauth_browser_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_redirect_uris) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_redirect_uris THEN oauth_browser_flow_redirect_uris[flow_id] ELSE "None")) ELSE None) = Some(redirect_uri))
    /\ ((flow_id \in DOMAIN oauth_browser_flow_expires_at_millis) /\ (now_millis <= (oauth_browser_flow_expires_at_millis)[flow_id]))

GuardEnabled_ConsumeOAuthBrowserFlowReauthRequired(flow_id, provider, redirect_uri, now_millis) ==
    /\ phase = "ReauthRequired"
    /\ (flow_id \in oauth_browser_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_providers THEN oauth_browser_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((IF (flow_id \in DOMAIN oauth_browser_flow_redirect_uris) THEN Some((IF flow_id \in DOMAIN oauth_browser_flow_redirect_uris THEN oauth_browser_flow_redirect_uris[flow_id] ELSE "None")) ELSE None) = Some(redirect_uri))
    /\ ((flow_id \in DOMAIN oauth_browser_flow_expires_at_millis) /\ (now_millis <= (oauth_browser_flow_expires_at_millis)[flow_id]))

GuardEnabled_ExpireOAuthBrowserFlowValid(flow_id) ==
    /\ phase = "Valid"
    /\ (flow_id \in oauth_browser_flow_ids)

GuardEnabled_ExpireOAuthBrowserFlowExpiring(flow_id) ==
    /\ phase = "Expiring"
    /\ (flow_id \in oauth_browser_flow_ids)

GuardEnabled_ExpireOAuthBrowserFlowExpired(flow_id) ==
    /\ phase = "Expired"
    /\ (flow_id \in oauth_browser_flow_ids)

GuardEnabled_ExpireOAuthBrowserFlowRefreshing(flow_id) ==
    /\ phase = "Refreshing"
    /\ (flow_id \in oauth_browser_flow_ids)

GuardEnabled_ExpireOAuthBrowserFlowReauthRequired(flow_id) ==
    /\ phase = "ReauthRequired"
    /\ (flow_id \in oauth_browser_flow_ids)

GuardEnabled_ExpireOAuthBrowserFlowAbsentValid(flow_id) ==
    /\ phase = "Valid"
    /\ ((flow_id \in oauth_browser_flow_ids) = FALSE)

GuardEnabled_ExpireOAuthBrowserFlowAbsentExpiring(flow_id) ==
    /\ phase = "Expiring"
    /\ ((flow_id \in oauth_browser_flow_ids) = FALSE)

GuardEnabled_ExpireOAuthBrowserFlowAbsentExpired(flow_id) ==
    /\ phase = "Expired"
    /\ ((flow_id \in oauth_browser_flow_ids) = FALSE)

GuardEnabled_ExpireOAuthBrowserFlowAbsentRefreshing(flow_id) ==
    /\ phase = "Refreshing"
    /\ ((flow_id \in oauth_browser_flow_ids) = FALSE)

GuardEnabled_ExpireOAuthBrowserFlowAbsentReauthRequired(flow_id) ==
    /\ phase = "ReauthRequired"
    /\ ((flow_id \in oauth_browser_flow_ids) = FALSE)

GuardEnabled_ExpireOAuthBrowserFlowReleased ==
    /\ phase = "Released"

GuardEnabled_AdmitOAuthDeviceFlowValid(flow_id, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ phase = "Valid"
    /\ (release_draining = FALSE)
    /\ ((flow_id \in oauth_device_flow_ids) = FALSE)
    /\ (oauth_outstanding_flow_count < max_outstanding_flows)
    /\ (observed_global_outstanding_flows < max_outstanding_flows)

GuardEnabled_AdmitOAuthDeviceFlowExpiring(flow_id, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ phase = "Expiring"
    /\ (release_draining = FALSE)
    /\ ((flow_id \in oauth_device_flow_ids) = FALSE)
    /\ (oauth_outstanding_flow_count < max_outstanding_flows)
    /\ (observed_global_outstanding_flows < max_outstanding_flows)

GuardEnabled_AdmitOAuthDeviceFlowExpired(flow_id, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ phase = "Expired"
    /\ (release_draining = FALSE)
    /\ ((flow_id \in oauth_device_flow_ids) = FALSE)
    /\ (oauth_outstanding_flow_count < max_outstanding_flows)
    /\ (observed_global_outstanding_flows < max_outstanding_flows)

GuardEnabled_AdmitOAuthDeviceFlowRefreshing(flow_id, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ phase = "Refreshing"
    /\ (release_draining = FALSE)
    /\ ((flow_id \in oauth_device_flow_ids) = FALSE)
    /\ (oauth_outstanding_flow_count < max_outstanding_flows)
    /\ (observed_global_outstanding_flows < max_outstanding_flows)

GuardEnabled_AdmitOAuthDeviceFlowReauthRequired(flow_id, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ phase = "ReauthRequired"
    /\ (release_draining = FALSE)
    /\ ((flow_id \in oauth_device_flow_ids) = FALSE)
    /\ (oauth_outstanding_flow_count < max_outstanding_flows)
    /\ (observed_global_outstanding_flows < max_outstanding_flows)

GuardEnabled_ReopenReleasedForOAuthDeviceFlowAdmission(max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ phase = "Released"
    /\ ((credential_present = FALSE) /\ (credential_published_at_millis = None))
    /\ (oauth_outstanding_flow_count = 0)
    /\ (oauth_outstanding_flow_count < max_outstanding_flows)
    /\ (observed_global_outstanding_flows < max_outstanding_flows)

GuardEnabled_ConfirmOAuthDurableAdmissionValid(observed_global_outstanding_flows, max_outstanding_flows) ==
    /\ phase = "Valid"
    /\ (observed_global_outstanding_flows < max_outstanding_flows)

GuardEnabled_ConfirmOAuthDurableAdmissionExpiring(observed_global_outstanding_flows, max_outstanding_flows) ==
    /\ phase = "Expiring"
    /\ (observed_global_outstanding_flows < max_outstanding_flows)

GuardEnabled_ConfirmOAuthDurableAdmissionExpired(observed_global_outstanding_flows, max_outstanding_flows) ==
    /\ phase = "Expired"
    /\ (observed_global_outstanding_flows < max_outstanding_flows)

GuardEnabled_ConfirmOAuthDurableAdmissionRefreshing(observed_global_outstanding_flows, max_outstanding_flows) ==
    /\ phase = "Refreshing"
    /\ (observed_global_outstanding_flows < max_outstanding_flows)

GuardEnabled_ConfirmOAuthDurableAdmissionReauthRequired(observed_global_outstanding_flows, max_outstanding_flows) ==
    /\ phase = "ReauthRequired"
    /\ (observed_global_outstanding_flows < max_outstanding_flows)

GuardEnabled_ConfirmOAuthDurableAdmissionReleased ==
    /\ phase = "Released"

GuardEnabled_VerifyOAuthDeviceFlowValid(flow_id, provider, now_millis) ==
    /\ phase = "Valid"
    /\ (flow_id \in oauth_device_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_device_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_device_flow_providers THEN oauth_device_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((flow_id \in DOMAIN oauth_device_flow_expires_at_millis) /\ (now_millis <= (oauth_device_flow_expires_at_millis)[flow_id]))

GuardEnabled_VerifyOAuthDeviceFlowExpiring(flow_id, provider, now_millis) ==
    /\ phase = "Expiring"
    /\ (flow_id \in oauth_device_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_device_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_device_flow_providers THEN oauth_device_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((flow_id \in DOMAIN oauth_device_flow_expires_at_millis) /\ (now_millis <= (oauth_device_flow_expires_at_millis)[flow_id]))

GuardEnabled_VerifyOAuthDeviceFlowExpired(flow_id, provider, now_millis) ==
    /\ phase = "Expired"
    /\ (flow_id \in oauth_device_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_device_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_device_flow_providers THEN oauth_device_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((flow_id \in DOMAIN oauth_device_flow_expires_at_millis) /\ (now_millis <= (oauth_device_flow_expires_at_millis)[flow_id]))

GuardEnabled_VerifyOAuthDeviceFlowRefreshing(flow_id, provider, now_millis) ==
    /\ phase = "Refreshing"
    /\ (flow_id \in oauth_device_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_device_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_device_flow_providers THEN oauth_device_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((flow_id \in DOMAIN oauth_device_flow_expires_at_millis) /\ (now_millis <= (oauth_device_flow_expires_at_millis)[flow_id]))

GuardEnabled_VerifyOAuthDeviceFlowReauthRequired(flow_id, provider, now_millis) ==
    /\ phase = "ReauthRequired"
    /\ (flow_id \in oauth_device_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_device_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_device_flow_providers THEN oauth_device_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((flow_id \in DOMAIN oauth_device_flow_expires_at_millis) /\ (now_millis <= (oauth_device_flow_expires_at_millis)[flow_id]))

GuardEnabled_BeginOAuthDevicePollValid(flow_id, provider, now_millis) ==
    /\ phase = "Valid"
    /\ (flow_id \in oauth_device_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_device_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_device_flow_providers THEN oauth_device_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((flow_id \in DOMAIN oauth_device_flow_expires_at_millis) /\ (now_millis <= (oauth_device_flow_expires_at_millis)[flow_id]))
    /\ ((flow_id \in oauth_device_poll_ids) = FALSE)

GuardEnabled_BeginOAuthDevicePollExpiring(flow_id, provider, now_millis) ==
    /\ phase = "Expiring"
    /\ (flow_id \in oauth_device_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_device_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_device_flow_providers THEN oauth_device_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((flow_id \in DOMAIN oauth_device_flow_expires_at_millis) /\ (now_millis <= (oauth_device_flow_expires_at_millis)[flow_id]))
    /\ ((flow_id \in oauth_device_poll_ids) = FALSE)

GuardEnabled_BeginOAuthDevicePollExpired(flow_id, provider, now_millis) ==
    /\ phase = "Expired"
    /\ (flow_id \in oauth_device_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_device_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_device_flow_providers THEN oauth_device_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((flow_id \in DOMAIN oauth_device_flow_expires_at_millis) /\ (now_millis <= (oauth_device_flow_expires_at_millis)[flow_id]))
    /\ ((flow_id \in oauth_device_poll_ids) = FALSE)

GuardEnabled_BeginOAuthDevicePollRefreshing(flow_id, provider, now_millis) ==
    /\ phase = "Refreshing"
    /\ (flow_id \in oauth_device_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_device_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_device_flow_providers THEN oauth_device_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((flow_id \in DOMAIN oauth_device_flow_expires_at_millis) /\ (now_millis <= (oauth_device_flow_expires_at_millis)[flow_id]))
    /\ ((flow_id \in oauth_device_poll_ids) = FALSE)

GuardEnabled_BeginOAuthDevicePollReauthRequired(flow_id, provider, now_millis) ==
    /\ phase = "ReauthRequired"
    /\ (flow_id \in oauth_device_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_device_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_device_flow_providers THEN oauth_device_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((flow_id \in DOMAIN oauth_device_flow_expires_at_millis) /\ (now_millis <= (oauth_device_flow_expires_at_millis)[flow_id]))
    /\ ((flow_id \in oauth_device_poll_ids) = FALSE)

GuardEnabled_FinishOAuthDevicePollValid(flow_id) ==
    /\ phase = "Valid"
    /\ (flow_id \in oauth_device_poll_ids)

GuardEnabled_FinishOAuthDevicePollExpiring(flow_id) ==
    /\ phase = "Expiring"
    /\ (flow_id \in oauth_device_poll_ids)

GuardEnabled_FinishOAuthDevicePollExpired(flow_id) ==
    /\ phase = "Expired"
    /\ (flow_id \in oauth_device_poll_ids)

GuardEnabled_FinishOAuthDevicePollRefreshing(flow_id) ==
    /\ phase = "Refreshing"
    /\ (flow_id \in oauth_device_poll_ids)

GuardEnabled_FinishOAuthDevicePollReauthRequired(flow_id) ==
    /\ phase = "ReauthRequired"
    /\ (flow_id \in oauth_device_poll_ids)

GuardEnabled_FinishOAuthDevicePollAbsentValid(flow_id) ==
    /\ phase = "Valid"
    /\ ((flow_id \in oauth_device_poll_ids) = FALSE)

GuardEnabled_FinishOAuthDevicePollAbsentExpiring(flow_id) ==
    /\ phase = "Expiring"
    /\ ((flow_id \in oauth_device_poll_ids) = FALSE)

GuardEnabled_FinishOAuthDevicePollAbsentExpired(flow_id) ==
    /\ phase = "Expired"
    /\ ((flow_id \in oauth_device_poll_ids) = FALSE)

GuardEnabled_FinishOAuthDevicePollAbsentRefreshing(flow_id) ==
    /\ phase = "Refreshing"
    /\ ((flow_id \in oauth_device_poll_ids) = FALSE)

GuardEnabled_FinishOAuthDevicePollAbsentReauthRequired(flow_id) ==
    /\ phase = "ReauthRequired"
    /\ ((flow_id \in oauth_device_poll_ids) = FALSE)

GuardEnabled_FinishOAuthDevicePollReleased ==
    /\ phase = "Released"

GuardEnabled_ConsumeOAuthDeviceFlowValid(flow_id, provider, now_millis) ==
    /\ phase = "Valid"
    /\ (flow_id \in oauth_device_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_device_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_device_flow_providers THEN oauth_device_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((flow_id \in DOMAIN oauth_device_flow_expires_at_millis) /\ (now_millis <= (oauth_device_flow_expires_at_millis)[flow_id]))

GuardEnabled_ConsumeOAuthDeviceFlowExpiring(flow_id, provider, now_millis) ==
    /\ phase = "Expiring"
    /\ (flow_id \in oauth_device_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_device_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_device_flow_providers THEN oauth_device_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((flow_id \in DOMAIN oauth_device_flow_expires_at_millis) /\ (now_millis <= (oauth_device_flow_expires_at_millis)[flow_id]))

GuardEnabled_ConsumeOAuthDeviceFlowExpired(flow_id, provider, now_millis) ==
    /\ phase = "Expired"
    /\ (flow_id \in oauth_device_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_device_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_device_flow_providers THEN oauth_device_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((flow_id \in DOMAIN oauth_device_flow_expires_at_millis) /\ (now_millis <= (oauth_device_flow_expires_at_millis)[flow_id]))

GuardEnabled_ConsumeOAuthDeviceFlowRefreshing(flow_id, provider, now_millis) ==
    /\ phase = "Refreshing"
    /\ (flow_id \in oauth_device_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_device_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_device_flow_providers THEN oauth_device_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((flow_id \in DOMAIN oauth_device_flow_expires_at_millis) /\ (now_millis <= (oauth_device_flow_expires_at_millis)[flow_id]))

GuardEnabled_ConsumeOAuthDeviceFlowReauthRequired(flow_id, provider, now_millis) ==
    /\ phase = "ReauthRequired"
    /\ (flow_id \in oauth_device_flow_ids)
    /\ ((IF (flow_id \in DOMAIN oauth_device_flow_providers) THEN Some((IF flow_id \in DOMAIN oauth_device_flow_providers THEN oauth_device_flow_providers[flow_id] ELSE "None")) ELSE None) = Some(provider))
    /\ ((flow_id \in DOMAIN oauth_device_flow_expires_at_millis) /\ (now_millis <= (oauth_device_flow_expires_at_millis)[flow_id]))

GuardEnabled_ExpireOAuthDeviceFlowValid(flow_id) ==
    /\ phase = "Valid"
    /\ (flow_id \in oauth_device_flow_ids)

GuardEnabled_ExpireOAuthDeviceFlowExpiring(flow_id) ==
    /\ phase = "Expiring"
    /\ (flow_id \in oauth_device_flow_ids)

GuardEnabled_ExpireOAuthDeviceFlowExpired(flow_id) ==
    /\ phase = "Expired"
    /\ (flow_id \in oauth_device_flow_ids)

GuardEnabled_ExpireOAuthDeviceFlowRefreshing(flow_id) ==
    /\ phase = "Refreshing"
    /\ (flow_id \in oauth_device_flow_ids)

GuardEnabled_ExpireOAuthDeviceFlowReauthRequired(flow_id) ==
    /\ phase = "ReauthRequired"
    /\ (flow_id \in oauth_device_flow_ids)

GuardEnabled_ExpireOAuthDeviceFlowAbsentValid(flow_id) ==
    /\ phase = "Valid"
    /\ ((flow_id \in oauth_device_flow_ids) = FALSE)

GuardEnabled_ExpireOAuthDeviceFlowAbsentExpiring(flow_id) ==
    /\ phase = "Expiring"
    /\ ((flow_id \in oauth_device_flow_ids) = FALSE)

GuardEnabled_ExpireOAuthDeviceFlowAbsentExpired(flow_id) ==
    /\ phase = "Expired"
    /\ ((flow_id \in oauth_device_flow_ids) = FALSE)

GuardEnabled_ExpireOAuthDeviceFlowAbsentRefreshing(flow_id) ==
    /\ phase = "Refreshing"
    /\ ((flow_id \in oauth_device_flow_ids) = FALSE)

GuardEnabled_ExpireOAuthDeviceFlowAbsentReauthRequired(flow_id) ==
    /\ phase = "ReauthRequired"
    /\ ((flow_id \in oauth_device_flow_ids) = FALSE)

GuardEnabled_ExpireOAuthDeviceFlowReleased ==
    /\ phase = "Released"

GuardEnabled_ResolveCredentialUseAdmissionValidUseAuthorizedValid(intent) ==
    /\ phase = "Valid"
    /\ ((intent = "UseCredential") /\ credential_present)

GuardEnabled_ResolveCredentialUseAdmissionValidHoldAuthorizedValid(intent) ==
    /\ phase = "Valid"
    /\ ((intent = "HoldAuthority") /\ credential_present)

GuardEnabled_ResolveCredentialUseAdmissionValidBeginRefreshValid(intent) ==
    /\ phase = "Valid"
    /\ ((intent = "BeginRefresh") /\ credential_present)

GuardEnabled_ResolveCredentialUseAdmissionValidNoCredentialValid ==
    /\ phase = "Valid"
    /\ (credential_present = FALSE)

GuardEnabled_ResolveCredentialUseAdmissionExpiringUseRefreshExpiring(intent) ==
    /\ phase = "Expiring"
    /\ ((intent = "UseCredential") /\ credential_present)

GuardEnabled_ResolveCredentialUseAdmissionExpiringHoldAuthorizedExpiring(intent) ==
    /\ phase = "Expiring"
    /\ ((intent = "HoldAuthority") /\ credential_present)

GuardEnabled_ResolveCredentialUseAdmissionExpiringBeginRefreshExpiring(intent) ==
    /\ phase = "Expiring"
    /\ ((intent = "BeginRefresh") /\ credential_present)

GuardEnabled_ResolveCredentialUseAdmissionExpiringNoCredentialExpiring ==
    /\ phase = "Expiring"
    /\ (credential_present = FALSE)

GuardEnabled_ResolveCredentialUseAdmissionExpiredUseRefreshExpired(intent) ==
    /\ phase = "Expired"
    /\ ((intent = "UseCredential") /\ credential_present)

GuardEnabled_ResolveCredentialUseAdmissionExpiredHoldRefreshExpired(intent) ==
    /\ phase = "Expired"
    /\ ((intent = "HoldAuthority") /\ credential_present)

GuardEnabled_ResolveCredentialUseAdmissionExpiredBeginRefreshExpired(intent) ==
    /\ phase = "Expired"
    /\ ((intent = "BeginRefresh") /\ credential_present)

GuardEnabled_ResolveCredentialUseAdmissionExpiredNoCredentialExpired ==
    /\ phase = "Expired"
    /\ (credential_present = FALSE)

GuardEnabled_ResolveCredentialUseAdmissionRefreshingUseRefreshRefreshing(intent) ==
    /\ phase = "Refreshing"
    /\ ((intent = "UseCredential") /\ credential_present)

GuardEnabled_ResolveCredentialUseAdmissionRefreshingHoldAuthorizedRefreshing(intent) ==
    /\ phase = "Refreshing"
    /\ ((intent = "HoldAuthority") /\ credential_present)

GuardEnabled_ResolveCredentialUseAdmissionRefreshingBeginAlreadyRefreshingRefreshing(intent) ==
    /\ phase = "Refreshing"
    /\ (intent = "BeginRefresh")

GuardEnabled_ResolveCredentialUseAdmissionRefreshingNoCredentialUseOrHoldRefreshing(intent) ==
    /\ phase = "Refreshing"
    /\ ((credential_present = FALSE) /\ (IF (intent = "UseCredential") THEN TRUE ELSE (intent = "HoldAuthority")))

GuardEnabled_ResolveCredentialUseAdmissionReauthRequiredReauthRequired ==
    /\ phase = "ReauthRequired"

GuardEnabled_ResolveCredentialUseAdmissionReleasedReleased ==
    /\ phase = "Released"

GuardEnabled_ResolveOAuthLoginCredentialDispositionUseCachedValid(arg_credential_present, force_refresh) ==
    /\ phase = "Valid"
    /\ (credential_present /\ arg_credential_present /\ (force_refresh = FALSE))

GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshValidValid(arg_credential_present, force_refresh, refresh_allowed) ==
    /\ phase = "Valid"
    /\ (~((credential_present /\ arg_credential_present /\ (force_refresh = FALSE))) /\ refresh_allowed)

GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedValidValid(arg_credential_present, force_refresh, refresh_allowed) ==
    /\ phase = "Valid"
    /\ (~((credential_present /\ arg_credential_present /\ (force_refresh = FALSE))) /\ (refresh_allowed = FALSE))

GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshNonValidExpiring(refresh_allowed) ==
    /\ phase = "Expiring"
    /\ refresh_allowed

GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshNonValidExpired(refresh_allowed) ==
    /\ phase = "Expired"
    /\ refresh_allowed

GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshNonValidRefreshing(refresh_allowed) ==
    /\ phase = "Refreshing"
    /\ refresh_allowed

GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshNonValidReauthRequired(refresh_allowed) ==
    /\ phase = "ReauthRequired"
    /\ refresh_allowed

GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshNonValidReleased(refresh_allowed) ==
    /\ phase = "Released"
    /\ refresh_allowed

GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidExpiring(refresh_allowed) ==
    /\ phase = "Expiring"
    /\ (refresh_allowed = FALSE)

GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidExpired(refresh_allowed) ==
    /\ phase = "Expired"
    /\ (refresh_allowed = FALSE)

GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidRefreshing(refresh_allowed) ==
    /\ phase = "Refreshing"
    /\ (refresh_allowed = FALSE)

GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidReauthRequired(refresh_allowed) ==
    /\ phase = "ReauthRequired"
    /\ (refresh_allowed = FALSE)

GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidReleased(refresh_allowed) ==
    /\ phase = "Released"
    /\ (refresh_allowed = FALSE)

GuardEnabled_ResolveSourceCredentialPublicationNewMaterialValid(arg_credential_material_fingerprint) ==
    /\ phase = "Valid"
    /\ (credential_material_fingerprint # Some(arg_credential_material_fingerprint))

GuardEnabled_ResolveSourceCredentialPublicationNewMaterialExpiring(arg_credential_material_fingerprint) ==
    /\ phase = "Expiring"
    /\ (credential_material_fingerprint # Some(arg_credential_material_fingerprint))

GuardEnabled_ResolveSourceCredentialPublicationNewMaterialExpired(arg_credential_material_fingerprint) ==
    /\ phase = "Expired"
    /\ (credential_material_fingerprint # Some(arg_credential_material_fingerprint))

GuardEnabled_ResolveSourceCredentialPublicationNewMaterialRefreshing(arg_credential_material_fingerprint) ==
    /\ phase = "Refreshing"
    /\ (credential_material_fingerprint # Some(arg_credential_material_fingerprint))

GuardEnabled_ResolveSourceCredentialPublicationNewMaterialReauthRequired(arg_credential_material_fingerprint) ==
    /\ phase = "ReauthRequired"
    /\ (credential_material_fingerprint # Some(arg_credential_material_fingerprint))

GuardEnabled_ResolveSourceCredentialPublicationNewMaterialReleased(arg_credential_material_fingerprint) ==
    /\ phase = "Released"
    /\ (credential_material_fingerprint # Some(arg_credential_material_fingerprint))

GuardEnabled_ResolveSourceCredentialPublicationRenewalExpiring(arg_credential_material_fingerprint) ==
    /\ phase = "Expiring"
    /\ (credential_material_fingerprint = Some(arg_credential_material_fingerprint))

GuardEnabled_ResolveSourceCredentialPublicationRenewalExpired(arg_credential_material_fingerprint) ==
    /\ phase = "Expired"
    /\ (credential_material_fingerprint = Some(arg_credential_material_fingerprint))

GuardEnabled_ResolveSourceCredentialPublicationAlreadyPublishedValid(arg_credential_material_fingerprint) ==
    /\ phase = "Valid"
    /\ (credential_material_fingerprint = Some(arg_credential_material_fingerprint))

GuardEnabled_ResolveSourceCredentialPublicationAlreadyPublishedRefreshing(arg_credential_material_fingerprint) ==
    /\ phase = "Refreshing"
    /\ (credential_material_fingerprint = Some(arg_credential_material_fingerprint))

GuardEnabled_ResolveSourceCredentialPublicationAlreadyPublishedReauthRequired(arg_credential_material_fingerprint) ==
    /\ phase = "ReauthRequired"
    /\ (credential_material_fingerprint = Some(arg_credential_material_fingerprint))

GuardEnabled_ResolveSourceCredentialPublicationAlreadyPublishedReleased(arg_credential_material_fingerprint) ==
    /\ phase = "Released"
    /\ (credential_material_fingerprint = Some(arg_credential_material_fingerprint))

GuardEnabled_AcquireFromExpiring ==
    /\ phase = "Expiring"

GuardEnabled_AcquireFromExpired ==
    /\ phase = "Expired"

GuardEnabled_MarkPublicationRefusedFromValid(refused_credential_generation, refused_credential_material_fingerprint) ==
    /\ phase = "Valid"
    /\ ((credential_generation = refused_credential_generation) /\ (credential_material_fingerprint = refused_credential_material_fingerprint))

GuardEnabled_MarkPublicationRefusedFromExpiring(refused_credential_generation, refused_credential_material_fingerprint) ==
    /\ phase = "Expiring"
    /\ ((credential_generation = refused_credential_generation) /\ (credential_material_fingerprint = refused_credential_material_fingerprint))

GuardEnabled_MarkPublicationRefusedFromExpired(refused_credential_generation, refused_credential_material_fingerprint) ==
    /\ phase = "Expired"
    /\ ((credential_generation = refused_credential_generation) /\ (credential_material_fingerprint = refused_credential_material_fingerprint))

GuardEnabled_MarkPublicationRefusedFromRefreshing(refused_credential_generation, refused_credential_material_fingerprint) ==
    /\ phase = "Refreshing"
    /\ ((credential_generation = refused_credential_generation) /\ (credential_material_fingerprint = refused_credential_material_fingerprint))

GuardEnabled_MarkPublicationRefusedSupersededValid(refused_credential_generation, refused_credential_material_fingerprint) ==
    /\ phase = "Valid"
    /\ (IF (credential_generation # refused_credential_generation) THEN TRUE ELSE (credential_material_fingerprint # refused_credential_material_fingerprint))

GuardEnabled_MarkPublicationRefusedSupersededExpiring(refused_credential_generation, refused_credential_material_fingerprint) ==
    /\ phase = "Expiring"
    /\ (IF (credential_generation # refused_credential_generation) THEN TRUE ELSE (credential_material_fingerprint # refused_credential_material_fingerprint))

GuardEnabled_MarkPublicationRefusedSupersededExpired(refused_credential_generation, refused_credential_material_fingerprint) ==
    /\ phase = "Expired"
    /\ (IF (credential_generation # refused_credential_generation) THEN TRUE ELSE (credential_material_fingerprint # refused_credential_material_fingerprint))

GuardEnabled_MarkPublicationRefusedSupersededRefreshing(refused_credential_generation, refused_credential_material_fingerprint) ==
    /\ phase = "Refreshing"
    /\ (IF (credential_generation # refused_credential_generation) THEN TRUE ELSE (credential_material_fingerprint # refused_credential_material_fingerprint))

GuardEnabled_MarkPublicationRefusedWithdrawnReauthRequired ==
    /\ phase = "ReauthRequired"

GuardEnabled_MarkPublicationRefusedWithdrawnReleased ==
    /\ phase = "Released"

GuardEnabled_ResolveStoredPublicationAdoptionTakeReauthRequired(stored_published_at_millis) ==
    /\ phase = "ReauthRequired"
    /\ (credential_present /\ (credential_published_at_millis # None) /\ ((IF "value" \in DOMAIN credential_published_at_millis THEN credential_published_at_millis["value"] ELSE None) < stored_published_at_millis))

GuardEnabled_ResolveStoredPublicationAdoptionKeepRefusedReauthRequired(stored_published_at_millis) ==
    /\ phase = "ReauthRequired"
    /\ (IF ~(credential_present) THEN TRUE ELSE (IF (credential_published_at_millis = None) THEN TRUE ELSE (stored_published_at_millis <= (IF "value" \in DOMAIN credential_published_at_millis THEN credential_published_at_millis["value"] ELSE None))))

GuardEnabled_ResolveStoredPublicationAdoptionKeepValid ==
    /\ phase = "Valid"

GuardEnabled_ResolveStoredPublicationAdoptionKeepExpiring ==
    /\ phase = "Expiring"

GuardEnabled_ResolveStoredPublicationAdoptionKeepExpired ==
    /\ phase = "Expired"

GuardEnabled_ResolveStoredPublicationAdoptionKeepRefreshing ==
    /\ phase = "Refreshing"

GuardEnabled_ResolveStoredPublicationAdoptionKeepReleased ==
    /\ phase = "Released"

GuardEnabled_ResolveFallbackResumeAdmissionAdmitValid ==
    /\ phase = "Valid"
    /\ credential_present

GuardEnabled_ResolveFallbackResumeAdmissionAdmitExpiring ==
    /\ phase = "Expiring"
    /\ credential_present

GuardEnabled_ResolveFallbackResumeAdmissionAdmitExpired ==
    /\ phase = "Expired"
    /\ credential_present

GuardEnabled_ResolveFallbackResumeAdmissionAdmitRefreshing ==
    /\ phase = "Refreshing"
    /\ credential_present

GuardEnabled_ResolveFallbackResumeAdmissionHoldNoCredentialValid ==
    /\ phase = "Valid"
    /\ (credential_present = FALSE)

GuardEnabled_ResolveFallbackResumeAdmissionHoldNoCredentialExpiring ==
    /\ phase = "Expiring"
    /\ (credential_present = FALSE)

GuardEnabled_ResolveFallbackResumeAdmissionHoldNoCredentialExpired ==
    /\ phase = "Expired"
    /\ (credential_present = FALSE)

GuardEnabled_ResolveFallbackResumeAdmissionHoldNoCredentialRefreshing ==
    /\ phase = "Refreshing"
    /\ (credential_present = FALSE)

GuardEnabled_ResolveFallbackResumeAdmissionHoldNewSignInReauthRequired ==
    /\ phase = "ReauthRequired"

GuardEnabled_ResolveFallbackResumeAdmissionHoldAbsentReleased ==
    /\ phase = "Released"

Checked_Acquire(expires_at_ts, arg_credential_published_at_millis, arg_credential_material_fingerprint) ==
    /\ Acquire(expires_at_ts, arg_credential_published_at_millis, arg_credential_material_fingerprint)
    /\ ambiguous_transition' = FALSE

Checked_MarkExpiring ==
    /\ MarkExpiring
    /\ ambiguous_transition' = FALSE

Checked_ObserveCredentialFreshnessValid(now_ts, refresh_window_secs) ==
    /\ GuardEnabled_ObserveCredentialFreshnessValid(now_ts, refresh_window_secs)
    /\ IF ((GuardEnabled_ObserveCredentialFreshnessExpiringFromValid(now_ts, refresh_window_secs)) \/ (GuardEnabled_ObserveCredentialFreshnessExpiredFromValid(now_ts)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveCredentialFreshnessValid(now_ts, refresh_window_secs)
            /\ ambiguous_transition' = FALSE

Checked_ObserveCredentialFreshnessExpiringFromValid(now_ts, refresh_window_secs) ==
    /\ GuardEnabled_ObserveCredentialFreshnessExpiringFromValid(now_ts, refresh_window_secs)
    /\ IF ((GuardEnabled_ObserveCredentialFreshnessValid(now_ts, refresh_window_secs)) \/ (GuardEnabled_ObserveCredentialFreshnessExpiredFromValid(now_ts)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveCredentialFreshnessExpiringFromValid(now_ts, refresh_window_secs)
            /\ ambiguous_transition' = FALSE

Checked_ObserveCredentialFreshnessExpiredFromValid(now_ts, refresh_window_secs) ==
    /\ GuardEnabled_ObserveCredentialFreshnessExpiredFromValid(now_ts)
    /\ IF ((GuardEnabled_ObserveCredentialFreshnessValid(now_ts, refresh_window_secs)) \/ (GuardEnabled_ObserveCredentialFreshnessExpiringFromValid(now_ts, refresh_window_secs)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveCredentialFreshnessExpiredFromValid(now_ts, refresh_window_secs)
            /\ ambiguous_transition' = FALSE

Checked_ObserveCredentialFreshnessExpiring(now_ts, refresh_window_secs) ==
    /\ GuardEnabled_ObserveCredentialFreshnessExpiring(now_ts)
    /\ IF ((GuardEnabled_ObserveCredentialFreshnessExpiredFromExpiring(now_ts)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveCredentialFreshnessExpiring(now_ts, refresh_window_secs)
            /\ ambiguous_transition' = FALSE

Checked_ObserveCredentialFreshnessExpiredFromExpiring(now_ts, refresh_window_secs) ==
    /\ GuardEnabled_ObserveCredentialFreshnessExpiredFromExpiring(now_ts)
    /\ IF ((GuardEnabled_ObserveCredentialFreshnessExpiring(now_ts)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveCredentialFreshnessExpiredFromExpiring(now_ts, refresh_window_secs)
            /\ ambiguous_transition' = FALSE

Checked_ObserveCredentialFreshnessExpired(now_ts, refresh_window_secs) ==
    /\ ObserveCredentialFreshnessExpired(now_ts, refresh_window_secs)
    /\ ambiguous_transition' = FALSE

Checked_ObserveCredentialFreshnessRefreshing(now_ts, refresh_window_secs) ==
    /\ ObserveCredentialFreshnessRefreshing(now_ts, refresh_window_secs)
    /\ ambiguous_transition' = FALSE

Checked_ObserveCredentialFreshnessReauthRequired(now_ts, refresh_window_secs) ==
    /\ ObserveCredentialFreshnessReauthRequired(now_ts, refresh_window_secs)
    /\ ambiguous_transition' = FALSE

Checked_ObserveCredentialFreshnessReleased(now_ts, refresh_window_secs) ==
    /\ ObserveCredentialFreshnessReleased(now_ts, refresh_window_secs)
    /\ ambiguous_transition' = FALSE

Checked_BeginRefreshFromValid ==
    /\ BeginRefreshFromValid
    /\ ambiguous_transition' = FALSE

Checked_BeginRefreshFromExpiring ==
    /\ BeginRefreshFromExpiring
    /\ ambiguous_transition' = FALSE

Checked_BeginRefreshFromExpired ==
    /\ BeginRefreshFromExpired
    /\ ambiguous_transition' = FALSE

Checked_CompleteRefresh(new_expires_at, now_ts, arg_credential_published_at_millis) ==
    /\ CompleteRefresh(new_expires_at, now_ts, arg_credential_published_at_millis)
    /\ ambiguous_transition' = FALSE

Checked_ResolveRefreshFailureDispositionTransientRefreshing(http_status, oauth_error_code, local_credential_unusable) ==
    /\ GuardEnabled_ResolveRefreshFailureDispositionTransientRefreshing(http_status, oauth_error_code, local_credential_unusable)
    /\ IF ((GuardEnabled_ResolveRefreshFailureDispositionPermanentRefreshing(http_status, oauth_error_code, local_credential_unusable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRefreshFailureDispositionTransientRefreshing(http_status, oauth_error_code, local_credential_unusable)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRefreshFailureDispositionPermanentRefreshing(http_status, oauth_error_code, local_credential_unusable) ==
    /\ GuardEnabled_ResolveRefreshFailureDispositionPermanentRefreshing(http_status, oauth_error_code, local_credential_unusable)
    /\ IF ((GuardEnabled_ResolveRefreshFailureDispositionTransientRefreshing(http_status, oauth_error_code, local_credential_unusable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRefreshFailureDispositionPermanentRefreshing(http_status, oauth_error_code, local_credential_unusable)
            /\ ambiguous_transition' = FALSE

Checked_RefreshFailedTransient(disposition) ==
    /\ GuardEnabled_RefreshFailedTransient(disposition)
    /\ IF ((GuardEnabled_RefreshFailedPermanent(disposition)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RefreshFailedTransient(disposition)
            /\ ambiguous_transition' = FALSE

Checked_RefreshFailedPermanent(disposition) ==
    /\ GuardEnabled_RefreshFailedPermanent(disposition)
    /\ IF ((GuardEnabled_RefreshFailedTransient(disposition)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RefreshFailedPermanent(disposition)
            /\ ambiguous_transition' = FALSE

Checked_MarkReauthRequiredFromValid ==
    /\ MarkReauthRequiredFromValid
    /\ ambiguous_transition' = FALSE

Checked_MarkReauthRequiredFromExpiring ==
    /\ MarkReauthRequiredFromExpiring
    /\ ambiguous_transition' = FALSE

Checked_MarkReauthRequiredFromExpired ==
    /\ MarkReauthRequiredFromExpired
    /\ ambiguous_transition' = FALSE

Checked_MarkReauthRequiredFromRefreshing ==
    /\ MarkReauthRequiredFromRefreshing
    /\ ambiguous_transition' = FALSE

Checked_ClearCredentialLifecycle ==
    /\ ClearCredentialLifecycle
    /\ ambiguous_transition' = FALSE

Checked_ReleaseCredentialLifecycleWithOAuth ==
    /\ GuardEnabled_ReleaseCredentialLifecycleWithOAuth
    /\ IF ((GuardEnabled_ReleaseCredentialLifecycleWithoutOAuth))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseCredentialLifecycleWithOAuth
            /\ ambiguous_transition' = FALSE

Checked_ReleaseCredentialLifecycleWithoutOAuth ==
    /\ GuardEnabled_ReleaseCredentialLifecycleWithoutOAuth
    /\ IF ((GuardEnabled_ReleaseCredentialLifecycleWithOAuth))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseCredentialLifecycleWithoutOAuth
            /\ ambiguous_transition' = FALSE

Checked_BeginReleaseDrainingOAuthFlowsValid ==
    /\ GuardEnabled_BeginReleaseDrainingOAuthFlowsValid
    /\ IF ((GuardEnabled_BeginReleaseWithoutOAuthFlowsValid))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginReleaseDrainingOAuthFlowsValid
            /\ ambiguous_transition' = FALSE

Checked_BeginReleaseDrainingOAuthFlowsExpiring ==
    /\ GuardEnabled_BeginReleaseDrainingOAuthFlowsExpiring
    /\ IF ((GuardEnabled_BeginReleaseWithoutOAuthFlowsExpiring))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginReleaseDrainingOAuthFlowsExpiring
            /\ ambiguous_transition' = FALSE

Checked_BeginReleaseDrainingOAuthFlowsExpired ==
    /\ GuardEnabled_BeginReleaseDrainingOAuthFlowsExpired
    /\ IF ((GuardEnabled_BeginReleaseWithoutOAuthFlowsExpired))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginReleaseDrainingOAuthFlowsExpired
            /\ ambiguous_transition' = FALSE

Checked_BeginReleaseDrainingOAuthFlowsRefreshing ==
    /\ GuardEnabled_BeginReleaseDrainingOAuthFlowsRefreshing
    /\ IF ((GuardEnabled_BeginReleaseWithoutOAuthFlowsRefreshing))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginReleaseDrainingOAuthFlowsRefreshing
            /\ ambiguous_transition' = FALSE

Checked_BeginReleaseDrainingOAuthFlowsReauthRequired ==
    /\ GuardEnabled_BeginReleaseDrainingOAuthFlowsReauthRequired
    /\ IF ((GuardEnabled_BeginReleaseWithoutOAuthFlowsReauthRequired))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginReleaseDrainingOAuthFlowsReauthRequired
            /\ ambiguous_transition' = FALSE

Checked_BeginReleaseWithoutOAuthFlowsValid ==
    /\ GuardEnabled_BeginReleaseWithoutOAuthFlowsValid
    /\ IF ((GuardEnabled_BeginReleaseDrainingOAuthFlowsValid))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginReleaseWithoutOAuthFlowsValid
            /\ ambiguous_transition' = FALSE

Checked_BeginReleaseWithoutOAuthFlowsExpiring ==
    /\ GuardEnabled_BeginReleaseWithoutOAuthFlowsExpiring
    /\ IF ((GuardEnabled_BeginReleaseDrainingOAuthFlowsExpiring))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginReleaseWithoutOAuthFlowsExpiring
            /\ ambiguous_transition' = FALSE

Checked_BeginReleaseWithoutOAuthFlowsExpired ==
    /\ GuardEnabled_BeginReleaseWithoutOAuthFlowsExpired
    /\ IF ((GuardEnabled_BeginReleaseDrainingOAuthFlowsExpired))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginReleaseWithoutOAuthFlowsExpired
            /\ ambiguous_transition' = FALSE

Checked_BeginReleaseWithoutOAuthFlowsRefreshing ==
    /\ GuardEnabled_BeginReleaseWithoutOAuthFlowsRefreshing
    /\ IF ((GuardEnabled_BeginReleaseDrainingOAuthFlowsRefreshing))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginReleaseWithoutOAuthFlowsRefreshing
            /\ ambiguous_transition' = FALSE

Checked_BeginReleaseWithoutOAuthFlowsReauthRequired ==
    /\ GuardEnabled_BeginReleaseWithoutOAuthFlowsReauthRequired
    /\ IF ((GuardEnabled_BeginReleaseDrainingOAuthFlowsReauthRequired))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginReleaseWithoutOAuthFlowsReauthRequired
            /\ ambiguous_transition' = FALSE

Checked_BeginReleaseReleased ==
    /\ BeginReleaseReleased
    /\ ambiguous_transition' = FALSE

Checked_Release ==
    /\ Release
    /\ ambiguous_transition' = FALSE

Checked_RestoreCredentialLifecycleSnapshotValid(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis) ==
    /\ GuardEnabled_RestoreCredentialLifecycleSnapshotValid(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)
    /\ IF ((GuardEnabled_RestoreCredentialLifecycleSnapshotExpiring(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotRefreshing(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotExpired(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotReauthRequired(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotNoCredentialWithOAuth(lifecycle_phase, arg_credential_present, restored_oauth_membership_observed)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotNoCredentialWithoutOAuth(lifecycle_phase, arg_credential_present, restored_oauth_membership_observed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreCredentialLifecycleSnapshotValid(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis)
            /\ ambiguous_transition' = FALSE

Checked_RestoreCredentialLifecycleSnapshotExpiring(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis) ==
    /\ GuardEnabled_RestoreCredentialLifecycleSnapshotExpiring(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)
    /\ IF ((GuardEnabled_RestoreCredentialLifecycleSnapshotValid(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotRefreshing(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotExpired(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotReauthRequired(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotNoCredentialWithOAuth(lifecycle_phase, arg_credential_present, restored_oauth_membership_observed)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotNoCredentialWithoutOAuth(lifecycle_phase, arg_credential_present, restored_oauth_membership_observed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreCredentialLifecycleSnapshotExpiring(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis)
            /\ ambiguous_transition' = FALSE

Checked_RestoreCredentialLifecycleSnapshotRefreshing(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis) ==
    /\ GuardEnabled_RestoreCredentialLifecycleSnapshotRefreshing(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)
    /\ IF ((GuardEnabled_RestoreCredentialLifecycleSnapshotValid(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotExpiring(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotExpired(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotReauthRequired(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotNoCredentialWithOAuth(lifecycle_phase, arg_credential_present, restored_oauth_membership_observed)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotNoCredentialWithoutOAuth(lifecycle_phase, arg_credential_present, restored_oauth_membership_observed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreCredentialLifecycleSnapshotRefreshing(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis)
            /\ ambiguous_transition' = FALSE

Checked_RestoreCredentialLifecycleSnapshotExpired(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis) ==
    /\ GuardEnabled_RestoreCredentialLifecycleSnapshotExpired(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)
    /\ IF ((GuardEnabled_RestoreCredentialLifecycleSnapshotValid(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotExpiring(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotRefreshing(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotReauthRequired(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotNoCredentialWithOAuth(lifecycle_phase, arg_credential_present, restored_oauth_membership_observed)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotNoCredentialWithoutOAuth(lifecycle_phase, arg_credential_present, restored_oauth_membership_observed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreCredentialLifecycleSnapshotExpired(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis)
            /\ ambiguous_transition' = FALSE

Checked_RestoreCredentialLifecycleSnapshotReauthRequired(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis) ==
    /\ GuardEnabled_RestoreCredentialLifecycleSnapshotReauthRequired(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)
    /\ IF ((GuardEnabled_RestoreCredentialLifecycleSnapshotValid(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotExpiring(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotRefreshing(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotExpired(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotNoCredentialWithOAuth(lifecycle_phase, arg_credential_present, restored_oauth_membership_observed)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotNoCredentialWithoutOAuth(lifecycle_phase, arg_credential_present, restored_oauth_membership_observed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreCredentialLifecycleSnapshotReauthRequired(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis)
            /\ ambiguous_transition' = FALSE

Checked_RestoreCredentialLifecycleSnapshotNoCredentialWithOAuth(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis) ==
    /\ GuardEnabled_RestoreCredentialLifecycleSnapshotNoCredentialWithOAuth(lifecycle_phase, arg_credential_present, restored_oauth_membership_observed)
    /\ IF ((GuardEnabled_RestoreCredentialLifecycleSnapshotValid(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotExpiring(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotRefreshing(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotExpired(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotReauthRequired(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotNoCredentialWithoutOAuth(lifecycle_phase, arg_credential_present, restored_oauth_membership_observed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreCredentialLifecycleSnapshotNoCredentialWithOAuth(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis)
            /\ ambiguous_transition' = FALSE

Checked_RestoreCredentialLifecycleSnapshotNoCredentialWithoutOAuth(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis) ==
    /\ GuardEnabled_RestoreCredentialLifecycleSnapshotNoCredentialWithoutOAuth(lifecycle_phase, arg_credential_present, restored_oauth_membership_observed)
    /\ IF ((GuardEnabled_RestoreCredentialLifecycleSnapshotValid(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotExpiring(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotRefreshing(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotExpired(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotReauthRequired(lifecycle_phase, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, arg_adopted_marker_generation)) \/ (GuardEnabled_RestoreCredentialLifecycleSnapshotNoCredentialWithOAuth(lifecycle_phase, arg_credential_present, restored_oauth_membership_observed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreCredentialLifecycleSnapshotNoCredentialWithoutOAuth(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis)
            /\ ambiguous_transition' = FALSE

Checked_RestoreAuthoritySnapshotValid(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis) ==
    /\ GuardEnabled_RestoreAuthoritySnapshotValid(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)
    /\ IF ((GuardEnabled_RestoreAuthoritySnapshotExpiring(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotRefreshing(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotExpired(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotReauthRequired(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotReleased(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreAuthoritySnapshotValid(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis)
            /\ ambiguous_transition' = FALSE

Checked_RestoreAuthoritySnapshotExpiring(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis) ==
    /\ GuardEnabled_RestoreAuthoritySnapshotExpiring(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)
    /\ IF ((GuardEnabled_RestoreAuthoritySnapshotValid(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotRefreshing(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotExpired(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotReauthRequired(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotReleased(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreAuthoritySnapshotExpiring(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis)
            /\ ambiguous_transition' = FALSE

Checked_RestoreAuthoritySnapshotRefreshing(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis) ==
    /\ GuardEnabled_RestoreAuthoritySnapshotRefreshing(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)
    /\ IF ((GuardEnabled_RestoreAuthoritySnapshotValid(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotExpiring(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotExpired(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotReauthRequired(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotReleased(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreAuthoritySnapshotRefreshing(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis)
            /\ ambiguous_transition' = FALSE

Checked_RestoreAuthoritySnapshotExpired(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis) ==
    /\ GuardEnabled_RestoreAuthoritySnapshotExpired(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)
    /\ IF ((GuardEnabled_RestoreAuthoritySnapshotValid(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotExpiring(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotRefreshing(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotReauthRequired(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotReleased(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreAuthoritySnapshotExpired(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis)
            /\ ambiguous_transition' = FALSE

Checked_RestoreAuthoritySnapshotReauthRequired(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis) ==
    /\ GuardEnabled_RestoreAuthoritySnapshotReauthRequired(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)
    /\ IF ((GuardEnabled_RestoreAuthoritySnapshotValid(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotExpiring(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotRefreshing(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotExpired(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotReleased(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreAuthoritySnapshotReauthRequired(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis)
            /\ ambiguous_transition' = FALSE

Checked_RestoreAuthoritySnapshotReleased(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis) ==
    /\ GuardEnabled_RestoreAuthoritySnapshotReleased(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)
    /\ IF ((GuardEnabled_RestoreAuthoritySnapshotValid(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotExpiring(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotRefreshing(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotExpired(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)) \/ (GuardEnabled_RestoreAuthoritySnapshotReauthRequired(lifecycle_phase, arg_credential_present, arg_credential_published_at_millis)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreAuthoritySnapshotReleased(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis)
            /\ ambiguous_transition' = FALSE

Checked_RestoreOAuthBrowserFlowValid(flow_id, provider, redirect_uri, expires_at_millis) ==
    /\ RestoreOAuthBrowserFlowValid(flow_id, provider, redirect_uri, expires_at_millis)
    /\ ambiguous_transition' = FALSE

Checked_RestoreOAuthBrowserFlowExpiring(flow_id, provider, redirect_uri, expires_at_millis) ==
    /\ RestoreOAuthBrowserFlowExpiring(flow_id, provider, redirect_uri, expires_at_millis)
    /\ ambiguous_transition' = FALSE

Checked_RestoreOAuthBrowserFlowExpired(flow_id, provider, redirect_uri, expires_at_millis) ==
    /\ RestoreOAuthBrowserFlowExpired(flow_id, provider, redirect_uri, expires_at_millis)
    /\ ambiguous_transition' = FALSE

Checked_RestoreOAuthBrowserFlowRefreshing(flow_id, provider, redirect_uri, expires_at_millis) ==
    /\ RestoreOAuthBrowserFlowRefreshing(flow_id, provider, redirect_uri, expires_at_millis)
    /\ ambiguous_transition' = FALSE

Checked_RestoreOAuthBrowserFlowReauthRequired(flow_id, provider, redirect_uri, expires_at_millis) ==
    /\ RestoreOAuthBrowserFlowReauthRequired(flow_id, provider, redirect_uri, expires_at_millis)
    /\ ambiguous_transition' = FALSE

Checked_RestoreOAuthDeviceFlowValid(flow_id, provider, expires_at_millis) ==
    /\ RestoreOAuthDeviceFlowValid(flow_id, provider, expires_at_millis)
    /\ ambiguous_transition' = FALSE

Checked_RestoreOAuthDeviceFlowExpiring(flow_id, provider, expires_at_millis) ==
    /\ RestoreOAuthDeviceFlowExpiring(flow_id, provider, expires_at_millis)
    /\ ambiguous_transition' = FALSE

Checked_RestoreOAuthDeviceFlowExpired(flow_id, provider, expires_at_millis) ==
    /\ RestoreOAuthDeviceFlowExpired(flow_id, provider, expires_at_millis)
    /\ ambiguous_transition' = FALSE

Checked_RestoreOAuthDeviceFlowRefreshing(flow_id, provider, expires_at_millis) ==
    /\ RestoreOAuthDeviceFlowRefreshing(flow_id, provider, expires_at_millis)
    /\ ambiguous_transition' = FALSE

Checked_RestoreOAuthDeviceFlowReauthRequired(flow_id, provider, expires_at_millis) ==
    /\ RestoreOAuthDeviceFlowReauthRequired(flow_id, provider, expires_at_millis)
    /\ ambiguous_transition' = FALSE

Checked_RestoreOAuthDevicePollValid(flow_id) ==
    /\ RestoreOAuthDevicePollValid(flow_id)
    /\ ambiguous_transition' = FALSE

Checked_RestoreOAuthDevicePollExpiring(flow_id) ==
    /\ RestoreOAuthDevicePollExpiring(flow_id)
    /\ ambiguous_transition' = FALSE

Checked_RestoreOAuthDevicePollExpired(flow_id) ==
    /\ RestoreOAuthDevicePollExpired(flow_id)
    /\ ambiguous_transition' = FALSE

Checked_RestoreOAuthDevicePollRefreshing(flow_id) ==
    /\ RestoreOAuthDevicePollRefreshing(flow_id)
    /\ ambiguous_transition' = FALSE

Checked_RestoreOAuthDevicePollReauthRequired(flow_id) ==
    /\ RestoreOAuthDevicePollReauthRequired(flow_id)
    /\ ambiguous_transition' = FALSE

Checked_AdmitOAuthBrowserFlowValid(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ AdmitOAuthBrowserFlowValid(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    /\ ambiguous_transition' = FALSE

Checked_AdmitOAuthBrowserFlowExpiring(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ AdmitOAuthBrowserFlowExpiring(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    /\ ambiguous_transition' = FALSE

Checked_AdmitOAuthBrowserFlowExpired(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ AdmitOAuthBrowserFlowExpired(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    /\ ambiguous_transition' = FALSE

Checked_AdmitOAuthBrowserFlowRefreshing(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ AdmitOAuthBrowserFlowRefreshing(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    /\ ambiguous_transition' = FALSE

Checked_AdmitOAuthBrowserFlowReauthRequired(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ AdmitOAuthBrowserFlowReauthRequired(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    /\ ambiguous_transition' = FALSE

Checked_ReopenReleasedForOAuthBrowserFlowAdmission(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ ReopenReleasedForOAuthBrowserFlowAdmission(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    /\ ambiguous_transition' = FALSE

Checked_VerifyOAuthBrowserFlowValid(flow_id, provider, redirect_uri, now_millis) ==
    /\ VerifyOAuthBrowserFlowValid(flow_id, provider, redirect_uri, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_VerifyOAuthBrowserFlowExpiring(flow_id, provider, redirect_uri, now_millis) ==
    /\ VerifyOAuthBrowserFlowExpiring(flow_id, provider, redirect_uri, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_VerifyOAuthBrowserFlowExpired(flow_id, provider, redirect_uri, now_millis) ==
    /\ VerifyOAuthBrowserFlowExpired(flow_id, provider, redirect_uri, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_VerifyOAuthBrowserFlowRefreshing(flow_id, provider, redirect_uri, now_millis) ==
    /\ VerifyOAuthBrowserFlowRefreshing(flow_id, provider, redirect_uri, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_VerifyOAuthBrowserFlowReauthRequired(flow_id, provider, redirect_uri, now_millis) ==
    /\ VerifyOAuthBrowserFlowReauthRequired(flow_id, provider, redirect_uri, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_ConsumeOAuthBrowserFlowValid(flow_id, provider, redirect_uri, now_millis) ==
    /\ ConsumeOAuthBrowserFlowValid(flow_id, provider, redirect_uri, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_ConsumeOAuthBrowserFlowExpiring(flow_id, provider, redirect_uri, now_millis) ==
    /\ ConsumeOAuthBrowserFlowExpiring(flow_id, provider, redirect_uri, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_ConsumeOAuthBrowserFlowExpired(flow_id, provider, redirect_uri, now_millis) ==
    /\ ConsumeOAuthBrowserFlowExpired(flow_id, provider, redirect_uri, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_ConsumeOAuthBrowserFlowRefreshing(flow_id, provider, redirect_uri, now_millis) ==
    /\ ConsumeOAuthBrowserFlowRefreshing(flow_id, provider, redirect_uri, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_ConsumeOAuthBrowserFlowReauthRequired(flow_id, provider, redirect_uri, now_millis) ==
    /\ ConsumeOAuthBrowserFlowReauthRequired(flow_id, provider, redirect_uri, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthBrowserFlowValid(flow_id) ==
    /\ GuardEnabled_ExpireOAuthBrowserFlowValid(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthBrowserFlowAbsentValid(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthBrowserFlowValid(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthBrowserFlowExpiring(flow_id) ==
    /\ GuardEnabled_ExpireOAuthBrowserFlowExpiring(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthBrowserFlowAbsentExpiring(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthBrowserFlowExpiring(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthBrowserFlowExpired(flow_id) ==
    /\ GuardEnabled_ExpireOAuthBrowserFlowExpired(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthBrowserFlowAbsentExpired(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthBrowserFlowExpired(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthBrowserFlowRefreshing(flow_id) ==
    /\ GuardEnabled_ExpireOAuthBrowserFlowRefreshing(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthBrowserFlowAbsentRefreshing(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthBrowserFlowRefreshing(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthBrowserFlowReauthRequired(flow_id) ==
    /\ GuardEnabled_ExpireOAuthBrowserFlowReauthRequired(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthBrowserFlowAbsentReauthRequired(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthBrowserFlowReauthRequired(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthBrowserFlowAbsentValid(flow_id) ==
    /\ GuardEnabled_ExpireOAuthBrowserFlowAbsentValid(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthBrowserFlowValid(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthBrowserFlowAbsentValid(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthBrowserFlowAbsentExpiring(flow_id) ==
    /\ GuardEnabled_ExpireOAuthBrowserFlowAbsentExpiring(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthBrowserFlowExpiring(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthBrowserFlowAbsentExpiring(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthBrowserFlowAbsentExpired(flow_id) ==
    /\ GuardEnabled_ExpireOAuthBrowserFlowAbsentExpired(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthBrowserFlowExpired(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthBrowserFlowAbsentExpired(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthBrowserFlowAbsentRefreshing(flow_id) ==
    /\ GuardEnabled_ExpireOAuthBrowserFlowAbsentRefreshing(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthBrowserFlowRefreshing(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthBrowserFlowAbsentRefreshing(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthBrowserFlowAbsentReauthRequired(flow_id) ==
    /\ GuardEnabled_ExpireOAuthBrowserFlowAbsentReauthRequired(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthBrowserFlowReauthRequired(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthBrowserFlowAbsentReauthRequired(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthBrowserFlowReleased(flow_id) ==
    /\ ExpireOAuthBrowserFlowReleased(flow_id)
    /\ ambiguous_transition' = FALSE

Checked_AdmitOAuthDeviceFlowValid(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ AdmitOAuthDeviceFlowValid(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    /\ ambiguous_transition' = FALSE

Checked_AdmitOAuthDeviceFlowExpiring(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ AdmitOAuthDeviceFlowExpiring(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    /\ ambiguous_transition' = FALSE

Checked_AdmitOAuthDeviceFlowExpired(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ AdmitOAuthDeviceFlowExpired(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    /\ ambiguous_transition' = FALSE

Checked_AdmitOAuthDeviceFlowRefreshing(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ AdmitOAuthDeviceFlowRefreshing(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    /\ ambiguous_transition' = FALSE

Checked_AdmitOAuthDeviceFlowReauthRequired(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ AdmitOAuthDeviceFlowReauthRequired(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    /\ ambiguous_transition' = FALSE

Checked_ReopenReleasedForOAuthDeviceFlowAdmission(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows) ==
    /\ ReopenReleasedForOAuthDeviceFlowAdmission(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    /\ ambiguous_transition' = FALSE

Checked_ConfirmOAuthDurableAdmissionValid(observed_global_outstanding_flows, max_outstanding_flows) ==
    /\ ConfirmOAuthDurableAdmissionValid(observed_global_outstanding_flows, max_outstanding_flows)
    /\ ambiguous_transition' = FALSE

Checked_ConfirmOAuthDurableAdmissionExpiring(observed_global_outstanding_flows, max_outstanding_flows) ==
    /\ ConfirmOAuthDurableAdmissionExpiring(observed_global_outstanding_flows, max_outstanding_flows)
    /\ ambiguous_transition' = FALSE

Checked_ConfirmOAuthDurableAdmissionExpired(observed_global_outstanding_flows, max_outstanding_flows) ==
    /\ ConfirmOAuthDurableAdmissionExpired(observed_global_outstanding_flows, max_outstanding_flows)
    /\ ambiguous_transition' = FALSE

Checked_ConfirmOAuthDurableAdmissionRefreshing(observed_global_outstanding_flows, max_outstanding_flows) ==
    /\ ConfirmOAuthDurableAdmissionRefreshing(observed_global_outstanding_flows, max_outstanding_flows)
    /\ ambiguous_transition' = FALSE

Checked_ConfirmOAuthDurableAdmissionReauthRequired(observed_global_outstanding_flows, max_outstanding_flows) ==
    /\ ConfirmOAuthDurableAdmissionReauthRequired(observed_global_outstanding_flows, max_outstanding_flows)
    /\ ambiguous_transition' = FALSE

Checked_ConfirmOAuthDurableAdmissionReleased(observed_global_outstanding_flows, max_outstanding_flows) ==
    /\ ConfirmOAuthDurableAdmissionReleased(observed_global_outstanding_flows, max_outstanding_flows)
    /\ ambiguous_transition' = FALSE

Checked_VerifyOAuthDeviceFlowValid(flow_id, provider, now_millis) ==
    /\ VerifyOAuthDeviceFlowValid(flow_id, provider, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_VerifyOAuthDeviceFlowExpiring(flow_id, provider, now_millis) ==
    /\ VerifyOAuthDeviceFlowExpiring(flow_id, provider, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_VerifyOAuthDeviceFlowExpired(flow_id, provider, now_millis) ==
    /\ VerifyOAuthDeviceFlowExpired(flow_id, provider, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_VerifyOAuthDeviceFlowRefreshing(flow_id, provider, now_millis) ==
    /\ VerifyOAuthDeviceFlowRefreshing(flow_id, provider, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_VerifyOAuthDeviceFlowReauthRequired(flow_id, provider, now_millis) ==
    /\ VerifyOAuthDeviceFlowReauthRequired(flow_id, provider, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_BeginOAuthDevicePollValid(flow_id, provider, now_millis) ==
    /\ BeginOAuthDevicePollValid(flow_id, provider, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_BeginOAuthDevicePollExpiring(flow_id, provider, now_millis) ==
    /\ BeginOAuthDevicePollExpiring(flow_id, provider, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_BeginOAuthDevicePollExpired(flow_id, provider, now_millis) ==
    /\ BeginOAuthDevicePollExpired(flow_id, provider, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_BeginOAuthDevicePollRefreshing(flow_id, provider, now_millis) ==
    /\ BeginOAuthDevicePollRefreshing(flow_id, provider, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_BeginOAuthDevicePollReauthRequired(flow_id, provider, now_millis) ==
    /\ BeginOAuthDevicePollReauthRequired(flow_id, provider, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_FinishOAuthDevicePollValid(flow_id) ==
    /\ GuardEnabled_FinishOAuthDevicePollValid(flow_id)
    /\ IF ((GuardEnabled_FinishOAuthDevicePollAbsentValid(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinishOAuthDevicePollValid(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_FinishOAuthDevicePollExpiring(flow_id) ==
    /\ GuardEnabled_FinishOAuthDevicePollExpiring(flow_id)
    /\ IF ((GuardEnabled_FinishOAuthDevicePollAbsentExpiring(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinishOAuthDevicePollExpiring(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_FinishOAuthDevicePollExpired(flow_id) ==
    /\ GuardEnabled_FinishOAuthDevicePollExpired(flow_id)
    /\ IF ((GuardEnabled_FinishOAuthDevicePollAbsentExpired(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinishOAuthDevicePollExpired(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_FinishOAuthDevicePollRefreshing(flow_id) ==
    /\ GuardEnabled_FinishOAuthDevicePollRefreshing(flow_id)
    /\ IF ((GuardEnabled_FinishOAuthDevicePollAbsentRefreshing(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinishOAuthDevicePollRefreshing(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_FinishOAuthDevicePollReauthRequired(flow_id) ==
    /\ GuardEnabled_FinishOAuthDevicePollReauthRequired(flow_id)
    /\ IF ((GuardEnabled_FinishOAuthDevicePollAbsentReauthRequired(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinishOAuthDevicePollReauthRequired(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_FinishOAuthDevicePollAbsentValid(flow_id) ==
    /\ GuardEnabled_FinishOAuthDevicePollAbsentValid(flow_id)
    /\ IF ((GuardEnabled_FinishOAuthDevicePollValid(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinishOAuthDevicePollAbsentValid(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_FinishOAuthDevicePollAbsentExpiring(flow_id) ==
    /\ GuardEnabled_FinishOAuthDevicePollAbsentExpiring(flow_id)
    /\ IF ((GuardEnabled_FinishOAuthDevicePollExpiring(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinishOAuthDevicePollAbsentExpiring(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_FinishOAuthDevicePollAbsentExpired(flow_id) ==
    /\ GuardEnabled_FinishOAuthDevicePollAbsentExpired(flow_id)
    /\ IF ((GuardEnabled_FinishOAuthDevicePollExpired(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinishOAuthDevicePollAbsentExpired(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_FinishOAuthDevicePollAbsentRefreshing(flow_id) ==
    /\ GuardEnabled_FinishOAuthDevicePollAbsentRefreshing(flow_id)
    /\ IF ((GuardEnabled_FinishOAuthDevicePollRefreshing(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinishOAuthDevicePollAbsentRefreshing(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_FinishOAuthDevicePollAbsentReauthRequired(flow_id) ==
    /\ GuardEnabled_FinishOAuthDevicePollAbsentReauthRequired(flow_id)
    /\ IF ((GuardEnabled_FinishOAuthDevicePollReauthRequired(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinishOAuthDevicePollAbsentReauthRequired(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_FinishOAuthDevicePollReleased(flow_id) ==
    /\ FinishOAuthDevicePollReleased(flow_id)
    /\ ambiguous_transition' = FALSE

Checked_ConsumeOAuthDeviceFlowValid(flow_id, provider, now_millis) ==
    /\ ConsumeOAuthDeviceFlowValid(flow_id, provider, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_ConsumeOAuthDeviceFlowExpiring(flow_id, provider, now_millis) ==
    /\ ConsumeOAuthDeviceFlowExpiring(flow_id, provider, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_ConsumeOAuthDeviceFlowExpired(flow_id, provider, now_millis) ==
    /\ ConsumeOAuthDeviceFlowExpired(flow_id, provider, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_ConsumeOAuthDeviceFlowRefreshing(flow_id, provider, now_millis) ==
    /\ ConsumeOAuthDeviceFlowRefreshing(flow_id, provider, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_ConsumeOAuthDeviceFlowReauthRequired(flow_id, provider, now_millis) ==
    /\ ConsumeOAuthDeviceFlowReauthRequired(flow_id, provider, now_millis)
    /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthDeviceFlowValid(flow_id) ==
    /\ GuardEnabled_ExpireOAuthDeviceFlowValid(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthDeviceFlowAbsentValid(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthDeviceFlowValid(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthDeviceFlowExpiring(flow_id) ==
    /\ GuardEnabled_ExpireOAuthDeviceFlowExpiring(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthDeviceFlowAbsentExpiring(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthDeviceFlowExpiring(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthDeviceFlowExpired(flow_id) ==
    /\ GuardEnabled_ExpireOAuthDeviceFlowExpired(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthDeviceFlowAbsentExpired(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthDeviceFlowExpired(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthDeviceFlowRefreshing(flow_id) ==
    /\ GuardEnabled_ExpireOAuthDeviceFlowRefreshing(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthDeviceFlowAbsentRefreshing(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthDeviceFlowRefreshing(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthDeviceFlowReauthRequired(flow_id) ==
    /\ GuardEnabled_ExpireOAuthDeviceFlowReauthRequired(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthDeviceFlowAbsentReauthRequired(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthDeviceFlowReauthRequired(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthDeviceFlowAbsentValid(flow_id) ==
    /\ GuardEnabled_ExpireOAuthDeviceFlowAbsentValid(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthDeviceFlowValid(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthDeviceFlowAbsentValid(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthDeviceFlowAbsentExpiring(flow_id) ==
    /\ GuardEnabled_ExpireOAuthDeviceFlowAbsentExpiring(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthDeviceFlowExpiring(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthDeviceFlowAbsentExpiring(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthDeviceFlowAbsentExpired(flow_id) ==
    /\ GuardEnabled_ExpireOAuthDeviceFlowAbsentExpired(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthDeviceFlowExpired(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthDeviceFlowAbsentExpired(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthDeviceFlowAbsentRefreshing(flow_id) ==
    /\ GuardEnabled_ExpireOAuthDeviceFlowAbsentRefreshing(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthDeviceFlowRefreshing(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthDeviceFlowAbsentRefreshing(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthDeviceFlowAbsentReauthRequired(flow_id) ==
    /\ GuardEnabled_ExpireOAuthDeviceFlowAbsentReauthRequired(flow_id)
    /\ IF ((GuardEnabled_ExpireOAuthDeviceFlowReauthRequired(flow_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireOAuthDeviceFlowAbsentReauthRequired(flow_id)
            /\ ambiguous_transition' = FALSE

Checked_ExpireOAuthDeviceFlowReleased(flow_id) ==
    /\ ExpireOAuthDeviceFlowReleased(flow_id)
    /\ ambiguous_transition' = FALSE

Checked_ResolveCredentialUseAdmissionValidUseAuthorizedValid(intent) ==
    /\ GuardEnabled_ResolveCredentialUseAdmissionValidUseAuthorizedValid(intent)
    /\ IF ((GuardEnabled_ResolveCredentialUseAdmissionValidHoldAuthorizedValid(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionValidBeginRefreshValid(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionValidNoCredentialValid))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCredentialUseAdmissionValidUseAuthorizedValid(intent)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCredentialUseAdmissionValidHoldAuthorizedValid(intent) ==
    /\ GuardEnabled_ResolveCredentialUseAdmissionValidHoldAuthorizedValid(intent)
    /\ IF ((GuardEnabled_ResolveCredentialUseAdmissionValidUseAuthorizedValid(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionValidBeginRefreshValid(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionValidNoCredentialValid))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCredentialUseAdmissionValidHoldAuthorizedValid(intent)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCredentialUseAdmissionValidBeginRefreshValid(intent) ==
    /\ GuardEnabled_ResolveCredentialUseAdmissionValidBeginRefreshValid(intent)
    /\ IF ((GuardEnabled_ResolveCredentialUseAdmissionValidUseAuthorizedValid(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionValidHoldAuthorizedValid(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionValidNoCredentialValid))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCredentialUseAdmissionValidBeginRefreshValid(intent)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCredentialUseAdmissionValidNoCredentialValid(intent) ==
    /\ GuardEnabled_ResolveCredentialUseAdmissionValidNoCredentialValid
    /\ IF ((GuardEnabled_ResolveCredentialUseAdmissionValidUseAuthorizedValid(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionValidHoldAuthorizedValid(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionValidBeginRefreshValid(intent)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCredentialUseAdmissionValidNoCredentialValid(intent)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCredentialUseAdmissionExpiringUseRefreshExpiring(intent) ==
    /\ GuardEnabled_ResolveCredentialUseAdmissionExpiringUseRefreshExpiring(intent)
    /\ IF ((GuardEnabled_ResolveCredentialUseAdmissionExpiringHoldAuthorizedExpiring(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionExpiringBeginRefreshExpiring(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionExpiringNoCredentialExpiring))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCredentialUseAdmissionExpiringUseRefreshExpiring(intent)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCredentialUseAdmissionExpiringHoldAuthorizedExpiring(intent) ==
    /\ GuardEnabled_ResolveCredentialUseAdmissionExpiringHoldAuthorizedExpiring(intent)
    /\ IF ((GuardEnabled_ResolveCredentialUseAdmissionExpiringUseRefreshExpiring(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionExpiringBeginRefreshExpiring(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionExpiringNoCredentialExpiring))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCredentialUseAdmissionExpiringHoldAuthorizedExpiring(intent)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCredentialUseAdmissionExpiringBeginRefreshExpiring(intent) ==
    /\ GuardEnabled_ResolveCredentialUseAdmissionExpiringBeginRefreshExpiring(intent)
    /\ IF ((GuardEnabled_ResolveCredentialUseAdmissionExpiringUseRefreshExpiring(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionExpiringHoldAuthorizedExpiring(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionExpiringNoCredentialExpiring))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCredentialUseAdmissionExpiringBeginRefreshExpiring(intent)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCredentialUseAdmissionExpiringNoCredentialExpiring(intent) ==
    /\ GuardEnabled_ResolveCredentialUseAdmissionExpiringNoCredentialExpiring
    /\ IF ((GuardEnabled_ResolveCredentialUseAdmissionExpiringUseRefreshExpiring(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionExpiringHoldAuthorizedExpiring(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionExpiringBeginRefreshExpiring(intent)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCredentialUseAdmissionExpiringNoCredentialExpiring(intent)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCredentialUseAdmissionExpiredUseRefreshExpired(intent) ==
    /\ GuardEnabled_ResolveCredentialUseAdmissionExpiredUseRefreshExpired(intent)
    /\ IF ((GuardEnabled_ResolveCredentialUseAdmissionExpiredHoldRefreshExpired(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionExpiredBeginRefreshExpired(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionExpiredNoCredentialExpired))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCredentialUseAdmissionExpiredUseRefreshExpired(intent)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCredentialUseAdmissionExpiredHoldRefreshExpired(intent) ==
    /\ GuardEnabled_ResolveCredentialUseAdmissionExpiredHoldRefreshExpired(intent)
    /\ IF ((GuardEnabled_ResolveCredentialUseAdmissionExpiredUseRefreshExpired(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionExpiredBeginRefreshExpired(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionExpiredNoCredentialExpired))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCredentialUseAdmissionExpiredHoldRefreshExpired(intent)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCredentialUseAdmissionExpiredBeginRefreshExpired(intent) ==
    /\ GuardEnabled_ResolveCredentialUseAdmissionExpiredBeginRefreshExpired(intent)
    /\ IF ((GuardEnabled_ResolveCredentialUseAdmissionExpiredUseRefreshExpired(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionExpiredHoldRefreshExpired(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionExpiredNoCredentialExpired))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCredentialUseAdmissionExpiredBeginRefreshExpired(intent)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCredentialUseAdmissionExpiredNoCredentialExpired(intent) ==
    /\ GuardEnabled_ResolveCredentialUseAdmissionExpiredNoCredentialExpired
    /\ IF ((GuardEnabled_ResolveCredentialUseAdmissionExpiredUseRefreshExpired(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionExpiredHoldRefreshExpired(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionExpiredBeginRefreshExpired(intent)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCredentialUseAdmissionExpiredNoCredentialExpired(intent)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCredentialUseAdmissionRefreshingUseRefreshRefreshing(intent) ==
    /\ GuardEnabled_ResolveCredentialUseAdmissionRefreshingUseRefreshRefreshing(intent)
    /\ IF ((GuardEnabled_ResolveCredentialUseAdmissionRefreshingHoldAuthorizedRefreshing(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionRefreshingBeginAlreadyRefreshingRefreshing(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionRefreshingNoCredentialUseOrHoldRefreshing(intent)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCredentialUseAdmissionRefreshingUseRefreshRefreshing(intent)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCredentialUseAdmissionRefreshingHoldAuthorizedRefreshing(intent) ==
    /\ GuardEnabled_ResolveCredentialUseAdmissionRefreshingHoldAuthorizedRefreshing(intent)
    /\ IF ((GuardEnabled_ResolveCredentialUseAdmissionRefreshingUseRefreshRefreshing(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionRefreshingBeginAlreadyRefreshingRefreshing(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionRefreshingNoCredentialUseOrHoldRefreshing(intent)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCredentialUseAdmissionRefreshingHoldAuthorizedRefreshing(intent)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCredentialUseAdmissionRefreshingBeginAlreadyRefreshingRefreshing(intent) ==
    /\ GuardEnabled_ResolveCredentialUseAdmissionRefreshingBeginAlreadyRefreshingRefreshing(intent)
    /\ IF ((GuardEnabled_ResolveCredentialUseAdmissionRefreshingUseRefreshRefreshing(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionRefreshingHoldAuthorizedRefreshing(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionRefreshingNoCredentialUseOrHoldRefreshing(intent)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCredentialUseAdmissionRefreshingBeginAlreadyRefreshingRefreshing(intent)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCredentialUseAdmissionRefreshingNoCredentialUseOrHoldRefreshing(intent) ==
    /\ GuardEnabled_ResolveCredentialUseAdmissionRefreshingNoCredentialUseOrHoldRefreshing(intent)
    /\ IF ((GuardEnabled_ResolveCredentialUseAdmissionRefreshingUseRefreshRefreshing(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionRefreshingHoldAuthorizedRefreshing(intent)) \/ (GuardEnabled_ResolveCredentialUseAdmissionRefreshingBeginAlreadyRefreshingRefreshing(intent)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCredentialUseAdmissionRefreshingNoCredentialUseOrHoldRefreshing(intent)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCredentialUseAdmissionReauthRequiredReauthRequired(intent) ==
    /\ ResolveCredentialUseAdmissionReauthRequiredReauthRequired(intent)
    /\ ambiguous_transition' = FALSE

Checked_ResolveCredentialUseAdmissionReleasedReleased(intent) ==
    /\ ResolveCredentialUseAdmissionReleasedReleased(intent)
    /\ ambiguous_transition' = FALSE

Checked_ResolveOAuthLoginCredentialDispositionUseCachedValid(arg_credential_present, force_refresh, refresh_allowed) ==
    /\ GuardEnabled_ResolveOAuthLoginCredentialDispositionUseCachedValid(arg_credential_present, force_refresh)
    /\ IF ((GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshValidValid(arg_credential_present, force_refresh, refresh_allowed)) \/ (GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedValidValid(arg_credential_present, force_refresh, refresh_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveOAuthLoginCredentialDispositionUseCachedValid(arg_credential_present, force_refresh, refresh_allowed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveOAuthLoginCredentialDispositionRefreshValidValid(arg_credential_present, force_refresh, refresh_allowed) ==
    /\ GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshValidValid(arg_credential_present, force_refresh, refresh_allowed)
    /\ IF ((GuardEnabled_ResolveOAuthLoginCredentialDispositionUseCachedValid(arg_credential_present, force_refresh)) \/ (GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedValidValid(arg_credential_present, force_refresh, refresh_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveOAuthLoginCredentialDispositionRefreshValidValid(arg_credential_present, force_refresh, refresh_allowed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveOAuthLoginCredentialDispositionRefreshDisallowedValidValid(arg_credential_present, force_refresh, refresh_allowed) ==
    /\ GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedValidValid(arg_credential_present, force_refresh, refresh_allowed)
    /\ IF ((GuardEnabled_ResolveOAuthLoginCredentialDispositionUseCachedValid(arg_credential_present, force_refresh)) \/ (GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshValidValid(arg_credential_present, force_refresh, refresh_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveOAuthLoginCredentialDispositionRefreshDisallowedValidValid(arg_credential_present, force_refresh, refresh_allowed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveOAuthLoginCredentialDispositionRefreshNonValidExpiring(arg_credential_present, force_refresh, refresh_allowed) ==
    /\ GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshNonValidExpiring(refresh_allowed)
    /\ IF ((GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidExpiring(refresh_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveOAuthLoginCredentialDispositionRefreshNonValidExpiring(arg_credential_present, force_refresh, refresh_allowed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveOAuthLoginCredentialDispositionRefreshNonValidExpired(arg_credential_present, force_refresh, refresh_allowed) ==
    /\ GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshNonValidExpired(refresh_allowed)
    /\ IF ((GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidExpired(refresh_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveOAuthLoginCredentialDispositionRefreshNonValidExpired(arg_credential_present, force_refresh, refresh_allowed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveOAuthLoginCredentialDispositionRefreshNonValidRefreshing(arg_credential_present, force_refresh, refresh_allowed) ==
    /\ GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshNonValidRefreshing(refresh_allowed)
    /\ IF ((GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidRefreshing(refresh_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveOAuthLoginCredentialDispositionRefreshNonValidRefreshing(arg_credential_present, force_refresh, refresh_allowed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveOAuthLoginCredentialDispositionRefreshNonValidReauthRequired(arg_credential_present, force_refresh, refresh_allowed) ==
    /\ GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshNonValidReauthRequired(refresh_allowed)
    /\ IF ((GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidReauthRequired(refresh_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveOAuthLoginCredentialDispositionRefreshNonValidReauthRequired(arg_credential_present, force_refresh, refresh_allowed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveOAuthLoginCredentialDispositionRefreshNonValidReleased(arg_credential_present, force_refresh, refresh_allowed) ==
    /\ GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshNonValidReleased(refresh_allowed)
    /\ IF ((GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidReleased(refresh_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveOAuthLoginCredentialDispositionRefreshNonValidReleased(arg_credential_present, force_refresh, refresh_allowed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidExpiring(arg_credential_present, force_refresh, refresh_allowed) ==
    /\ GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidExpiring(refresh_allowed)
    /\ IF ((GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshNonValidExpiring(refresh_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidExpiring(arg_credential_present, force_refresh, refresh_allowed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidExpired(arg_credential_present, force_refresh, refresh_allowed) ==
    /\ GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidExpired(refresh_allowed)
    /\ IF ((GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshNonValidExpired(refresh_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidExpired(arg_credential_present, force_refresh, refresh_allowed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidRefreshing(arg_credential_present, force_refresh, refresh_allowed) ==
    /\ GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidRefreshing(refresh_allowed)
    /\ IF ((GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshNonValidRefreshing(refresh_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidRefreshing(arg_credential_present, force_refresh, refresh_allowed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidReauthRequired(arg_credential_present, force_refresh, refresh_allowed) ==
    /\ GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidReauthRequired(refresh_allowed)
    /\ IF ((GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshNonValidReauthRequired(refresh_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidReauthRequired(arg_credential_present, force_refresh, refresh_allowed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidReleased(arg_credential_present, force_refresh, refresh_allowed) ==
    /\ GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidReleased(refresh_allowed)
    /\ IF ((GuardEnabled_ResolveOAuthLoginCredentialDispositionRefreshNonValidReleased(refresh_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidReleased(arg_credential_present, force_refresh, refresh_allowed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveSourceCredentialPublicationNewMaterialValid(arg_credential_material_fingerprint) ==
    /\ GuardEnabled_ResolveSourceCredentialPublicationNewMaterialValid(arg_credential_material_fingerprint)
    /\ IF ((GuardEnabled_ResolveSourceCredentialPublicationAlreadyPublishedValid(arg_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveSourceCredentialPublicationNewMaterialValid(arg_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_ResolveSourceCredentialPublicationNewMaterialExpiring(arg_credential_material_fingerprint) ==
    /\ GuardEnabled_ResolveSourceCredentialPublicationNewMaterialExpiring(arg_credential_material_fingerprint)
    /\ IF ((GuardEnabled_ResolveSourceCredentialPublicationRenewalExpiring(arg_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveSourceCredentialPublicationNewMaterialExpiring(arg_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_ResolveSourceCredentialPublicationNewMaterialExpired(arg_credential_material_fingerprint) ==
    /\ GuardEnabled_ResolveSourceCredentialPublicationNewMaterialExpired(arg_credential_material_fingerprint)
    /\ IF ((GuardEnabled_ResolveSourceCredentialPublicationRenewalExpired(arg_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveSourceCredentialPublicationNewMaterialExpired(arg_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_ResolveSourceCredentialPublicationNewMaterialRefreshing(arg_credential_material_fingerprint) ==
    /\ GuardEnabled_ResolveSourceCredentialPublicationNewMaterialRefreshing(arg_credential_material_fingerprint)
    /\ IF ((GuardEnabled_ResolveSourceCredentialPublicationAlreadyPublishedRefreshing(arg_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveSourceCredentialPublicationNewMaterialRefreshing(arg_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_ResolveSourceCredentialPublicationNewMaterialReauthRequired(arg_credential_material_fingerprint) ==
    /\ GuardEnabled_ResolveSourceCredentialPublicationNewMaterialReauthRequired(arg_credential_material_fingerprint)
    /\ IF ((GuardEnabled_ResolveSourceCredentialPublicationAlreadyPublishedReauthRequired(arg_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveSourceCredentialPublicationNewMaterialReauthRequired(arg_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_ResolveSourceCredentialPublicationNewMaterialReleased(arg_credential_material_fingerprint) ==
    /\ GuardEnabled_ResolveSourceCredentialPublicationNewMaterialReleased(arg_credential_material_fingerprint)
    /\ IF ((GuardEnabled_ResolveSourceCredentialPublicationAlreadyPublishedReleased(arg_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveSourceCredentialPublicationNewMaterialReleased(arg_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_ResolveSourceCredentialPublicationRenewalExpiring(arg_credential_material_fingerprint) ==
    /\ GuardEnabled_ResolveSourceCredentialPublicationRenewalExpiring(arg_credential_material_fingerprint)
    /\ IF ((GuardEnabled_ResolveSourceCredentialPublicationNewMaterialExpiring(arg_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveSourceCredentialPublicationRenewalExpiring(arg_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_ResolveSourceCredentialPublicationRenewalExpired(arg_credential_material_fingerprint) ==
    /\ GuardEnabled_ResolveSourceCredentialPublicationRenewalExpired(arg_credential_material_fingerprint)
    /\ IF ((GuardEnabled_ResolveSourceCredentialPublicationNewMaterialExpired(arg_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveSourceCredentialPublicationRenewalExpired(arg_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_ResolveSourceCredentialPublicationAlreadyPublishedValid(arg_credential_material_fingerprint) ==
    /\ GuardEnabled_ResolveSourceCredentialPublicationAlreadyPublishedValid(arg_credential_material_fingerprint)
    /\ IF ((GuardEnabled_ResolveSourceCredentialPublicationNewMaterialValid(arg_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveSourceCredentialPublicationAlreadyPublishedValid(arg_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_ResolveSourceCredentialPublicationAlreadyPublishedRefreshing(arg_credential_material_fingerprint) ==
    /\ GuardEnabled_ResolveSourceCredentialPublicationAlreadyPublishedRefreshing(arg_credential_material_fingerprint)
    /\ IF ((GuardEnabled_ResolveSourceCredentialPublicationNewMaterialRefreshing(arg_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveSourceCredentialPublicationAlreadyPublishedRefreshing(arg_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_ResolveSourceCredentialPublicationAlreadyPublishedReauthRequired(arg_credential_material_fingerprint) ==
    /\ GuardEnabled_ResolveSourceCredentialPublicationAlreadyPublishedReauthRequired(arg_credential_material_fingerprint)
    /\ IF ((GuardEnabled_ResolveSourceCredentialPublicationNewMaterialReauthRequired(arg_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveSourceCredentialPublicationAlreadyPublishedReauthRequired(arg_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_ResolveSourceCredentialPublicationAlreadyPublishedReleased(arg_credential_material_fingerprint) ==
    /\ GuardEnabled_ResolveSourceCredentialPublicationAlreadyPublishedReleased(arg_credential_material_fingerprint)
    /\ IF ((GuardEnabled_ResolveSourceCredentialPublicationNewMaterialReleased(arg_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveSourceCredentialPublicationAlreadyPublishedReleased(arg_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_AcquireFromExpiring(expires_at_ts, arg_credential_published_at_millis, arg_credential_material_fingerprint) ==
    /\ AcquireFromExpiring(expires_at_ts, arg_credential_published_at_millis, arg_credential_material_fingerprint)
    /\ ambiguous_transition' = FALSE

Checked_AcquireFromExpired(expires_at_ts, arg_credential_published_at_millis, arg_credential_material_fingerprint) ==
    /\ AcquireFromExpired(expires_at_ts, arg_credential_published_at_millis, arg_credential_material_fingerprint)
    /\ ambiguous_transition' = FALSE

Checked_MarkPublicationRefusedFromValid(refused_credential_generation, refused_credential_material_fingerprint) ==
    /\ GuardEnabled_MarkPublicationRefusedFromValid(refused_credential_generation, refused_credential_material_fingerprint)
    /\ IF ((GuardEnabled_MarkPublicationRefusedSupersededValid(refused_credential_generation, refused_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkPublicationRefusedFromValid(refused_credential_generation, refused_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_MarkPublicationRefusedFromExpiring(refused_credential_generation, refused_credential_material_fingerprint) ==
    /\ GuardEnabled_MarkPublicationRefusedFromExpiring(refused_credential_generation, refused_credential_material_fingerprint)
    /\ IF ((GuardEnabled_MarkPublicationRefusedSupersededExpiring(refused_credential_generation, refused_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkPublicationRefusedFromExpiring(refused_credential_generation, refused_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_MarkPublicationRefusedFromExpired(refused_credential_generation, refused_credential_material_fingerprint) ==
    /\ GuardEnabled_MarkPublicationRefusedFromExpired(refused_credential_generation, refused_credential_material_fingerprint)
    /\ IF ((GuardEnabled_MarkPublicationRefusedSupersededExpired(refused_credential_generation, refused_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkPublicationRefusedFromExpired(refused_credential_generation, refused_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_MarkPublicationRefusedFromRefreshing(refused_credential_generation, refused_credential_material_fingerprint) ==
    /\ GuardEnabled_MarkPublicationRefusedFromRefreshing(refused_credential_generation, refused_credential_material_fingerprint)
    /\ IF ((GuardEnabled_MarkPublicationRefusedSupersededRefreshing(refused_credential_generation, refused_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkPublicationRefusedFromRefreshing(refused_credential_generation, refused_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_MarkPublicationRefusedSupersededValid(refused_credential_generation, refused_credential_material_fingerprint) ==
    /\ GuardEnabled_MarkPublicationRefusedSupersededValid(refused_credential_generation, refused_credential_material_fingerprint)
    /\ IF ((GuardEnabled_MarkPublicationRefusedFromValid(refused_credential_generation, refused_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkPublicationRefusedSupersededValid(refused_credential_generation, refused_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_MarkPublicationRefusedSupersededExpiring(refused_credential_generation, refused_credential_material_fingerprint) ==
    /\ GuardEnabled_MarkPublicationRefusedSupersededExpiring(refused_credential_generation, refused_credential_material_fingerprint)
    /\ IF ((GuardEnabled_MarkPublicationRefusedFromExpiring(refused_credential_generation, refused_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkPublicationRefusedSupersededExpiring(refused_credential_generation, refused_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_MarkPublicationRefusedSupersededExpired(refused_credential_generation, refused_credential_material_fingerprint) ==
    /\ GuardEnabled_MarkPublicationRefusedSupersededExpired(refused_credential_generation, refused_credential_material_fingerprint)
    /\ IF ((GuardEnabled_MarkPublicationRefusedFromExpired(refused_credential_generation, refused_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkPublicationRefusedSupersededExpired(refused_credential_generation, refused_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_MarkPublicationRefusedSupersededRefreshing(refused_credential_generation, refused_credential_material_fingerprint) ==
    /\ GuardEnabled_MarkPublicationRefusedSupersededRefreshing(refused_credential_generation, refused_credential_material_fingerprint)
    /\ IF ((GuardEnabled_MarkPublicationRefusedFromRefreshing(refused_credential_generation, refused_credential_material_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkPublicationRefusedSupersededRefreshing(refused_credential_generation, refused_credential_material_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_MarkPublicationRefusedWithdrawnReauthRequired(refused_credential_generation, refused_credential_material_fingerprint) ==
    /\ MarkPublicationRefusedWithdrawnReauthRequired(refused_credential_generation, refused_credential_material_fingerprint)
    /\ ambiguous_transition' = FALSE

Checked_MarkPublicationRefusedWithdrawnReleased(refused_credential_generation, refused_credential_material_fingerprint) ==
    /\ MarkPublicationRefusedWithdrawnReleased(refused_credential_generation, refused_credential_material_fingerprint)
    /\ ambiguous_transition' = FALSE

Checked_ResolveStoredPublicationAdoptionTakeReauthRequired(stored_published_at_millis) ==
    /\ GuardEnabled_ResolveStoredPublicationAdoptionTakeReauthRequired(stored_published_at_millis)
    /\ IF ((GuardEnabled_ResolveStoredPublicationAdoptionKeepRefusedReauthRequired(stored_published_at_millis)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveStoredPublicationAdoptionTakeReauthRequired(stored_published_at_millis)
            /\ ambiguous_transition' = FALSE

Checked_ResolveStoredPublicationAdoptionKeepRefusedReauthRequired(stored_published_at_millis) ==
    /\ GuardEnabled_ResolveStoredPublicationAdoptionKeepRefusedReauthRequired(stored_published_at_millis)
    /\ IF ((GuardEnabled_ResolveStoredPublicationAdoptionTakeReauthRequired(stored_published_at_millis)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveStoredPublicationAdoptionKeepRefusedReauthRequired(stored_published_at_millis)
            /\ ambiguous_transition' = FALSE

Checked_ResolveStoredPublicationAdoptionKeepValid(stored_published_at_millis) ==
    /\ ResolveStoredPublicationAdoptionKeepValid(stored_published_at_millis)
    /\ ambiguous_transition' = FALSE

Checked_ResolveStoredPublicationAdoptionKeepExpiring(stored_published_at_millis) ==
    /\ ResolveStoredPublicationAdoptionKeepExpiring(stored_published_at_millis)
    /\ ambiguous_transition' = FALSE

Checked_ResolveStoredPublicationAdoptionKeepExpired(stored_published_at_millis) ==
    /\ ResolveStoredPublicationAdoptionKeepExpired(stored_published_at_millis)
    /\ ambiguous_transition' = FALSE

Checked_ResolveStoredPublicationAdoptionKeepRefreshing(stored_published_at_millis) ==
    /\ ResolveStoredPublicationAdoptionKeepRefreshing(stored_published_at_millis)
    /\ ambiguous_transition' = FALSE

Checked_ResolveStoredPublicationAdoptionKeepReleased(stored_published_at_millis) ==
    /\ ResolveStoredPublicationAdoptionKeepReleased(stored_published_at_millis)
    /\ ambiguous_transition' = FALSE

Checked_ResolveFallbackResumeAdmissionAdmitValid ==
    /\ GuardEnabled_ResolveFallbackResumeAdmissionAdmitValid
    /\ IF ((GuardEnabled_ResolveFallbackResumeAdmissionHoldNoCredentialValid))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveFallbackResumeAdmissionAdmitValid
            /\ ambiguous_transition' = FALSE

Checked_ResolveFallbackResumeAdmissionAdmitExpiring ==
    /\ GuardEnabled_ResolveFallbackResumeAdmissionAdmitExpiring
    /\ IF ((GuardEnabled_ResolveFallbackResumeAdmissionHoldNoCredentialExpiring))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveFallbackResumeAdmissionAdmitExpiring
            /\ ambiguous_transition' = FALSE

Checked_ResolveFallbackResumeAdmissionAdmitExpired ==
    /\ GuardEnabled_ResolveFallbackResumeAdmissionAdmitExpired
    /\ IF ((GuardEnabled_ResolveFallbackResumeAdmissionHoldNoCredentialExpired))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveFallbackResumeAdmissionAdmitExpired
            /\ ambiguous_transition' = FALSE

Checked_ResolveFallbackResumeAdmissionAdmitRefreshing ==
    /\ GuardEnabled_ResolveFallbackResumeAdmissionAdmitRefreshing
    /\ IF ((GuardEnabled_ResolveFallbackResumeAdmissionHoldNoCredentialRefreshing))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveFallbackResumeAdmissionAdmitRefreshing
            /\ ambiguous_transition' = FALSE

Checked_ResolveFallbackResumeAdmissionHoldNoCredentialValid ==
    /\ GuardEnabled_ResolveFallbackResumeAdmissionHoldNoCredentialValid
    /\ IF ((GuardEnabled_ResolveFallbackResumeAdmissionAdmitValid))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveFallbackResumeAdmissionHoldNoCredentialValid
            /\ ambiguous_transition' = FALSE

Checked_ResolveFallbackResumeAdmissionHoldNoCredentialExpiring ==
    /\ GuardEnabled_ResolveFallbackResumeAdmissionHoldNoCredentialExpiring
    /\ IF ((GuardEnabled_ResolveFallbackResumeAdmissionAdmitExpiring))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveFallbackResumeAdmissionHoldNoCredentialExpiring
            /\ ambiguous_transition' = FALSE

Checked_ResolveFallbackResumeAdmissionHoldNoCredentialExpired ==
    /\ GuardEnabled_ResolveFallbackResumeAdmissionHoldNoCredentialExpired
    /\ IF ((GuardEnabled_ResolveFallbackResumeAdmissionAdmitExpired))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveFallbackResumeAdmissionHoldNoCredentialExpired
            /\ ambiguous_transition' = FALSE

Checked_ResolveFallbackResumeAdmissionHoldNoCredentialRefreshing ==
    /\ GuardEnabled_ResolveFallbackResumeAdmissionHoldNoCredentialRefreshing
    /\ IF ((GuardEnabled_ResolveFallbackResumeAdmissionAdmitRefreshing))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveFallbackResumeAdmissionHoldNoCredentialRefreshing
            /\ ambiguous_transition' = FALSE

Checked_ResolveFallbackResumeAdmissionHoldNewSignInReauthRequired ==
    /\ ResolveFallbackResumeAdmissionHoldNewSignInReauthRequired
    /\ ambiguous_transition' = FALSE

Checked_ResolveFallbackResumeAdmissionHoldAbsentReleased ==
    /\ ResolveFallbackResumeAdmissionHoldAbsentReleased
    /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ (phase = "Valid" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released") /\ \E expires_at_ts \in OptionU64Values : \E arg_credential_published_at_millis \in 0..2 : \E arg_credential_material_fingerprint \in OptionStringValues : Checked_Acquire(expires_at_ts, arg_credential_published_at_millis, arg_credential_material_fingerprint)
    \/ Checked_MarkExpiring
    \/ (phase = "Valid") /\ \E now_ts \in 0..2 : \E refresh_window_secs \in 0..2 : Checked_ObserveCredentialFreshnessValid(now_ts, refresh_window_secs)
    \/ (phase = "Valid") /\ \E now_ts \in 0..2 : \E refresh_window_secs \in 0..2 : Checked_ObserveCredentialFreshnessExpiringFromValid(now_ts, refresh_window_secs)
    \/ (phase = "Valid") /\ \E now_ts \in 0..2 : \E refresh_window_secs \in 0..2 : Checked_ObserveCredentialFreshnessExpiredFromValid(now_ts, refresh_window_secs)
    \/ (phase = "Expiring") /\ \E now_ts \in 0..2 : \E refresh_window_secs \in 0..2 : Checked_ObserveCredentialFreshnessExpiring(now_ts, refresh_window_secs)
    \/ (phase = "Expiring") /\ \E now_ts \in 0..2 : \E refresh_window_secs \in 0..2 : Checked_ObserveCredentialFreshnessExpiredFromExpiring(now_ts, refresh_window_secs)
    \/ (phase = "Expired") /\ \E now_ts \in 0..2 : \E refresh_window_secs \in 0..2 : Checked_ObserveCredentialFreshnessExpired(now_ts, refresh_window_secs)
    \/ (phase = "Refreshing") /\ \E now_ts \in 0..2 : \E refresh_window_secs \in 0..2 : Checked_ObserveCredentialFreshnessRefreshing(now_ts, refresh_window_secs)
    \/ (phase = "ReauthRequired") /\ \E now_ts \in 0..2 : \E refresh_window_secs \in 0..2 : Checked_ObserveCredentialFreshnessReauthRequired(now_ts, refresh_window_secs)
    \/ (phase = "Released") /\ \E now_ts \in 0..2 : \E refresh_window_secs \in 0..2 : Checked_ObserveCredentialFreshnessReleased(now_ts, refresh_window_secs)
    \/ Checked_BeginRefreshFromValid
    \/ Checked_BeginRefreshFromExpiring
    \/ Checked_BeginRefreshFromExpired
    \/ (phase = "Refreshing") /\ \E new_expires_at \in OptionU64Values : \E now_ts \in 0..2 : \E arg_credential_published_at_millis \in 0..2 : Checked_CompleteRefresh(new_expires_at, now_ts, arg_credential_published_at_millis)
    \/ (phase = "Refreshing") /\ \E http_status \in OptionU64Values : \E oauth_error_code \in OptionStringValues : Checked_ResolveRefreshFailureDispositionTransientRefreshing(http_status, oauth_error_code, FALSE)
    \/ (phase = "Refreshing") /\ \E http_status \in OptionU64Values : \E oauth_error_code \in OptionStringValues : \E local_credential_unusable \in BOOLEAN : Checked_ResolveRefreshFailureDispositionPermanentRefreshing(http_status, oauth_error_code, local_credential_unusable)
    \/ (phase = "Refreshing") /\ \E disposition \in RefreshFailureDispositionValues : Checked_RefreshFailedTransient(disposition)
    \/ (phase = "Refreshing") /\ \E disposition \in RefreshFailureDispositionValues : Checked_RefreshFailedPermanent(disposition)
    \/ Checked_MarkReauthRequiredFromValid
    \/ Checked_MarkReauthRequiredFromExpiring
    \/ Checked_MarkReauthRequiredFromExpired
    \/ Checked_MarkReauthRequiredFromRefreshing
    \/ Checked_ClearCredentialLifecycle
    \/ Checked_ReleaseCredentialLifecycleWithOAuth
    \/ Checked_ReleaseCredentialLifecycleWithoutOAuth
    \/ Checked_BeginReleaseDrainingOAuthFlowsValid
    \/ Checked_BeginReleaseDrainingOAuthFlowsExpiring
    \/ Checked_BeginReleaseDrainingOAuthFlowsExpired
    \/ Checked_BeginReleaseDrainingOAuthFlowsRefreshing
    \/ Checked_BeginReleaseDrainingOAuthFlowsReauthRequired
    \/ Checked_BeginReleaseWithoutOAuthFlowsValid
    \/ Checked_BeginReleaseWithoutOAuthFlowsExpiring
    \/ Checked_BeginReleaseWithoutOAuthFlowsExpired
    \/ Checked_BeginReleaseWithoutOAuthFlowsRefreshing
    \/ Checked_BeginReleaseWithoutOAuthFlowsReauthRequired
    \/ Checked_BeginReleaseReleased
    \/ Checked_Release
    \/ (phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released") /\ \E lifecycle_phase \in OptionAuthLifecyclePhaseValues : \E arg_expires_at \in OptionU64Values : \E arg_last_refresh \in InputSamples_RestoreCredentialLifecycleSnapshot_last_refresh : \E arg_refresh_attempt \in InputSamples_RestoreCredentialLifecycleSnapshot_refresh_attempt : \E arg_credential_generation \in 0..2 : \E arg_credential_published_at_millis \in OptionU64Values : \E restored_oauth_membership_observed \in BOOLEAN : \E arg_adopted_marker_generation \in OptionU64Values : \E arg_released_publication_at_millis \in OptionU64Values : Checked_RestoreCredentialLifecycleSnapshotValid(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, TRUE, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis)
    \/ (phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released") /\ \E lifecycle_phase \in OptionAuthLifecyclePhaseValues : \E arg_expires_at \in OptionU64Values : \E arg_last_refresh \in InputSamples_RestoreCredentialLifecycleSnapshot_last_refresh : \E arg_refresh_attempt \in InputSamples_RestoreCredentialLifecycleSnapshot_refresh_attempt : \E arg_credential_generation \in 0..2 : \E arg_credential_published_at_millis \in OptionU64Values : \E restored_oauth_membership_observed \in BOOLEAN : \E arg_adopted_marker_generation \in OptionU64Values : \E arg_released_publication_at_millis \in OptionU64Values : Checked_RestoreCredentialLifecycleSnapshotExpiring(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, TRUE, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis)
    \/ (phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released") /\ \E lifecycle_phase \in OptionAuthLifecyclePhaseValues : \E arg_expires_at \in OptionU64Values : \E arg_last_refresh \in InputSamples_RestoreCredentialLifecycleSnapshot_last_refresh : \E arg_refresh_attempt \in InputSamples_RestoreCredentialLifecycleSnapshot_refresh_attempt : \E arg_credential_generation \in 0..2 : \E arg_credential_published_at_millis \in OptionU64Values : \E restored_oauth_membership_observed \in BOOLEAN : \E arg_adopted_marker_generation \in OptionU64Values : \E arg_released_publication_at_millis \in OptionU64Values : Checked_RestoreCredentialLifecycleSnapshotRefreshing(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, TRUE, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis)
    \/ (phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released") /\ \E lifecycle_phase \in OptionAuthLifecyclePhaseValues : \E arg_expires_at \in OptionU64Values : \E arg_last_refresh \in InputSamples_RestoreCredentialLifecycleSnapshot_last_refresh : \E arg_refresh_attempt \in InputSamples_RestoreCredentialLifecycleSnapshot_refresh_attempt : \E arg_credential_generation \in 0..2 : \E arg_credential_published_at_millis \in OptionU64Values : \E restored_oauth_membership_observed \in BOOLEAN : \E arg_adopted_marker_generation \in OptionU64Values : \E arg_released_publication_at_millis \in OptionU64Values : Checked_RestoreCredentialLifecycleSnapshotExpired(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, TRUE, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis)
    \/ (phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released") /\ \E lifecycle_phase \in OptionAuthLifecyclePhaseValues : \E arg_expires_at \in OptionU64Values : \E arg_last_refresh \in InputSamples_RestoreCredentialLifecycleSnapshot_last_refresh : \E arg_refresh_attempt \in InputSamples_RestoreCredentialLifecycleSnapshot_refresh_attempt : \E arg_credential_generation \in 0..2 : \E arg_credential_published_at_millis \in OptionU64Values : \E restored_oauth_membership_observed \in BOOLEAN : \E arg_adopted_marker_generation \in OptionU64Values : \E arg_released_publication_at_millis \in OptionU64Values : Checked_RestoreCredentialLifecycleSnapshotReauthRequired(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, TRUE, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis)
    \/ (phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released") /\ \E lifecycle_phase \in OptionAuthLifecyclePhaseValues : \E arg_expires_at \in OptionU64Values : \E arg_last_refresh \in InputSamples_RestoreCredentialLifecycleSnapshot_last_refresh : \E arg_refresh_attempt \in InputSamples_RestoreCredentialLifecycleSnapshot_refresh_attempt : \E arg_credential_present \in BOOLEAN : \E arg_credential_generation \in 0..2 : \E arg_credential_published_at_millis \in OptionU64Values : \E restored_oauth_membership_observed \in BOOLEAN : \E arg_adopted_marker_generation \in OptionU64Values : \E arg_released_publication_at_millis \in OptionU64Values : Checked_RestoreCredentialLifecycleSnapshotNoCredentialWithOAuth(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, restored_oauth_membership_observed, arg_adopted_marker_generation, arg_released_publication_at_millis)
    \/ (phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released") /\ \E lifecycle_phase \in OptionAuthLifecyclePhaseValues : \E arg_expires_at \in OptionU64Values : \E arg_last_refresh \in InputSamples_RestoreCredentialLifecycleSnapshot_last_refresh : \E arg_refresh_attempt \in InputSamples_RestoreCredentialLifecycleSnapshot_refresh_attempt : \E arg_credential_present \in BOOLEAN : \E arg_credential_generation \in 0..2 : \E arg_credential_published_at_millis \in OptionU64Values : \E arg_adopted_marker_generation \in OptionU64Values : \E arg_released_publication_at_millis \in OptionU64Values : Checked_RestoreCredentialLifecycleSnapshotNoCredentialWithoutOAuth(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis, FALSE, arg_adopted_marker_generation, arg_released_publication_at_millis)
    \/ (phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released") /\ \E lifecycle_phase \in AuthLifecyclePhaseValues : \E arg_expires_at \in OptionU64Values : \E arg_last_refresh \in InputSamples_RestoreAuthoritySnapshot_last_refresh : \E arg_refresh_attempt \in InputSamples_RestoreAuthoritySnapshot_refresh_attempt : \E arg_credential_generation \in 0..2 : \E arg_credential_published_at_millis \in OptionU64Values : Checked_RestoreAuthoritySnapshotValid(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, TRUE, arg_credential_generation, arg_credential_published_at_millis)
    \/ (phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released") /\ \E lifecycle_phase \in AuthLifecyclePhaseValues : \E arg_expires_at \in OptionU64Values : \E arg_last_refresh \in InputSamples_RestoreAuthoritySnapshot_last_refresh : \E arg_refresh_attempt \in InputSamples_RestoreAuthoritySnapshot_refresh_attempt : \E arg_credential_generation \in 0..2 : \E arg_credential_published_at_millis \in OptionU64Values : Checked_RestoreAuthoritySnapshotExpiring(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, TRUE, arg_credential_generation, arg_credential_published_at_millis)
    \/ (phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released") /\ \E lifecycle_phase \in AuthLifecyclePhaseValues : \E arg_expires_at \in OptionU64Values : \E arg_last_refresh \in InputSamples_RestoreAuthoritySnapshot_last_refresh : \E arg_refresh_attempt \in InputSamples_RestoreAuthoritySnapshot_refresh_attempt : \E arg_credential_generation \in 0..2 : \E arg_credential_published_at_millis \in OptionU64Values : Checked_RestoreAuthoritySnapshotRefreshing(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, TRUE, arg_credential_generation, arg_credential_published_at_millis)
    \/ (phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released") /\ \E lifecycle_phase \in AuthLifecyclePhaseValues : \E arg_expires_at \in OptionU64Values : \E arg_last_refresh \in InputSamples_RestoreAuthoritySnapshot_last_refresh : \E arg_refresh_attempt \in InputSamples_RestoreAuthoritySnapshot_refresh_attempt : \E arg_credential_generation \in 0..2 : \E arg_credential_published_at_millis \in OptionU64Values : Checked_RestoreAuthoritySnapshotExpired(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, TRUE, arg_credential_generation, arg_credential_published_at_millis)
    \/ (phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released") /\ \E lifecycle_phase \in AuthLifecyclePhaseValues : \E arg_expires_at \in OptionU64Values : \E arg_last_refresh \in InputSamples_RestoreAuthoritySnapshot_last_refresh : \E arg_refresh_attempt \in InputSamples_RestoreAuthoritySnapshot_refresh_attempt : \E arg_credential_present \in BOOLEAN : \E arg_credential_generation \in 0..2 : \E arg_credential_published_at_millis \in OptionU64Values : Checked_RestoreAuthoritySnapshotReauthRequired(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, arg_credential_present, arg_credential_generation, arg_credential_published_at_millis)
    \/ (phase = "Valid" \/ phase = "Expiring" \/ phase = "Expired" \/ phase = "Refreshing" \/ phase = "ReauthRequired" \/ phase = "Released") /\ \E lifecycle_phase \in AuthLifecyclePhaseValues : \E arg_expires_at \in OptionU64Values : \E arg_last_refresh \in InputSamples_RestoreAuthoritySnapshot_last_refresh : \E arg_refresh_attempt \in InputSamples_RestoreAuthoritySnapshot_refresh_attempt : \E arg_credential_generation \in 0..2 : \E arg_credential_published_at_millis \in OptionU64Values : Checked_RestoreAuthoritySnapshotReleased(lifecycle_phase, arg_expires_at, arg_last_refresh, arg_refresh_attempt, FALSE, arg_credential_generation, arg_credential_published_at_millis)
    \/ (phase = "Valid") /\ \E flow_id \in StringValues : \E provider \in OptionStringValues : \E redirect_uri \in OptionStringValues : \E expires_at_millis \in OptionU64Values : Checked_RestoreOAuthBrowserFlowValid(flow_id, provider, redirect_uri, expires_at_millis)
    \/ (phase = "Expiring") /\ \E flow_id \in StringValues : \E provider \in OptionStringValues : \E redirect_uri \in OptionStringValues : \E expires_at_millis \in OptionU64Values : Checked_RestoreOAuthBrowserFlowExpiring(flow_id, provider, redirect_uri, expires_at_millis)
    \/ (phase = "Expired") /\ \E flow_id \in StringValues : \E provider \in OptionStringValues : \E redirect_uri \in OptionStringValues : \E expires_at_millis \in OptionU64Values : Checked_RestoreOAuthBrowserFlowExpired(flow_id, provider, redirect_uri, expires_at_millis)
    \/ (phase = "Refreshing") /\ \E flow_id \in StringValues : \E provider \in OptionStringValues : \E redirect_uri \in OptionStringValues : \E expires_at_millis \in OptionU64Values : Checked_RestoreOAuthBrowserFlowRefreshing(flow_id, provider, redirect_uri, expires_at_millis)
    \/ (phase = "ReauthRequired") /\ \E flow_id \in StringValues : \E provider \in OptionStringValues : \E redirect_uri \in OptionStringValues : \E expires_at_millis \in OptionU64Values : Checked_RestoreOAuthBrowserFlowReauthRequired(flow_id, provider, redirect_uri, expires_at_millis)
    \/ (phase = "Valid") /\ \E flow_id \in StringValues : \E provider \in OptionStringValues : \E expires_at_millis \in OptionU64Values : Checked_RestoreOAuthDeviceFlowValid(flow_id, provider, expires_at_millis)
    \/ (phase = "Expiring") /\ \E flow_id \in StringValues : \E provider \in OptionStringValues : \E expires_at_millis \in OptionU64Values : Checked_RestoreOAuthDeviceFlowExpiring(flow_id, provider, expires_at_millis)
    \/ (phase = "Expired") /\ \E flow_id \in StringValues : \E provider \in OptionStringValues : \E expires_at_millis \in OptionU64Values : Checked_RestoreOAuthDeviceFlowExpired(flow_id, provider, expires_at_millis)
    \/ (phase = "Refreshing") /\ \E flow_id \in StringValues : \E provider \in OptionStringValues : \E expires_at_millis \in OptionU64Values : Checked_RestoreOAuthDeviceFlowRefreshing(flow_id, provider, expires_at_millis)
    \/ (phase = "ReauthRequired") /\ \E flow_id \in StringValues : \E provider \in OptionStringValues : \E expires_at_millis \in OptionU64Values : Checked_RestoreOAuthDeviceFlowReauthRequired(flow_id, provider, expires_at_millis)
    \/ (phase = "Valid") /\ \E flow_id \in StringValues : Checked_RestoreOAuthDevicePollValid(flow_id)
    \/ (phase = "Expiring") /\ \E flow_id \in StringValues : Checked_RestoreOAuthDevicePollExpiring(flow_id)
    \/ (phase = "Expired") /\ \E flow_id \in StringValues : Checked_RestoreOAuthDevicePollExpired(flow_id)
    \/ (phase = "Refreshing") /\ \E flow_id \in StringValues : Checked_RestoreOAuthDevicePollRefreshing(flow_id)
    \/ (phase = "ReauthRequired") /\ \E flow_id \in StringValues : Checked_RestoreOAuthDevicePollReauthRequired(flow_id)
    \/ (phase = "Valid") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E redirect_uri \in StringValues : \E expires_at_millis \in 0..2 : \E max_outstanding_flows \in 0..2 : \E observed_global_outstanding_flows \in 0..2 : Checked_AdmitOAuthBrowserFlowValid(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    \/ (phase = "Expiring") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E redirect_uri \in StringValues : \E expires_at_millis \in 0..2 : \E max_outstanding_flows \in 0..2 : \E observed_global_outstanding_flows \in 0..2 : Checked_AdmitOAuthBrowserFlowExpiring(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    \/ (phase = "Expired") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E redirect_uri \in StringValues : \E expires_at_millis \in 0..2 : \E max_outstanding_flows \in 0..2 : \E observed_global_outstanding_flows \in 0..2 : Checked_AdmitOAuthBrowserFlowExpired(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    \/ (phase = "Refreshing") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E redirect_uri \in StringValues : \E expires_at_millis \in 0..2 : \E max_outstanding_flows \in 0..2 : \E observed_global_outstanding_flows \in 0..2 : Checked_AdmitOAuthBrowserFlowRefreshing(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    \/ (phase = "ReauthRequired") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E redirect_uri \in StringValues : \E expires_at_millis \in 0..2 : \E max_outstanding_flows \in 0..2 : \E observed_global_outstanding_flows \in 0..2 : Checked_AdmitOAuthBrowserFlowReauthRequired(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    \/ (phase = "Released") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E redirect_uri \in StringValues : \E expires_at_millis \in 0..2 : \E max_outstanding_flows \in 0..2 : \E observed_global_outstanding_flows \in 0..2 : Checked_ReopenReleasedForOAuthBrowserFlowAdmission(flow_id, provider, redirect_uri, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    \/ (phase = "Valid") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E redirect_uri \in StringValues : \E now_millis \in 0..2 : Checked_VerifyOAuthBrowserFlowValid(flow_id, provider, redirect_uri, now_millis)
    \/ (phase = "Expiring") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E redirect_uri \in StringValues : \E now_millis \in 0..2 : Checked_VerifyOAuthBrowserFlowExpiring(flow_id, provider, redirect_uri, now_millis)
    \/ (phase = "Expired") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E redirect_uri \in StringValues : \E now_millis \in 0..2 : Checked_VerifyOAuthBrowserFlowExpired(flow_id, provider, redirect_uri, now_millis)
    \/ (phase = "Refreshing") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E redirect_uri \in StringValues : \E now_millis \in 0..2 : Checked_VerifyOAuthBrowserFlowRefreshing(flow_id, provider, redirect_uri, now_millis)
    \/ (phase = "ReauthRequired") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E redirect_uri \in StringValues : \E now_millis \in 0..2 : Checked_VerifyOAuthBrowserFlowReauthRequired(flow_id, provider, redirect_uri, now_millis)
    \/ (phase = "Valid") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E redirect_uri \in StringValues : \E now_millis \in 0..2 : Checked_ConsumeOAuthBrowserFlowValid(flow_id, provider, redirect_uri, now_millis)
    \/ (phase = "Expiring") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E redirect_uri \in StringValues : \E now_millis \in 0..2 : Checked_ConsumeOAuthBrowserFlowExpiring(flow_id, provider, redirect_uri, now_millis)
    \/ (phase = "Expired") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E redirect_uri \in StringValues : \E now_millis \in 0..2 : Checked_ConsumeOAuthBrowserFlowExpired(flow_id, provider, redirect_uri, now_millis)
    \/ (phase = "Refreshing") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E redirect_uri \in StringValues : \E now_millis \in 0..2 : Checked_ConsumeOAuthBrowserFlowRefreshing(flow_id, provider, redirect_uri, now_millis)
    \/ (phase = "ReauthRequired") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E redirect_uri \in StringValues : \E now_millis \in 0..2 : Checked_ConsumeOAuthBrowserFlowReauthRequired(flow_id, provider, redirect_uri, now_millis)
    \/ (phase = "Valid") /\ \E flow_id \in StringValues : Checked_ExpireOAuthBrowserFlowValid(flow_id)
    \/ (phase = "Expiring") /\ \E flow_id \in StringValues : Checked_ExpireOAuthBrowserFlowExpiring(flow_id)
    \/ (phase = "Expired") /\ \E flow_id \in StringValues : Checked_ExpireOAuthBrowserFlowExpired(flow_id)
    \/ (phase = "Refreshing") /\ \E flow_id \in StringValues : Checked_ExpireOAuthBrowserFlowRefreshing(flow_id)
    \/ (phase = "ReauthRequired") /\ \E flow_id \in StringValues : Checked_ExpireOAuthBrowserFlowReauthRequired(flow_id)
    \/ (phase = "Valid") /\ \E flow_id \in StringValues : Checked_ExpireOAuthBrowserFlowAbsentValid(flow_id)
    \/ (phase = "Expiring") /\ \E flow_id \in StringValues : Checked_ExpireOAuthBrowserFlowAbsentExpiring(flow_id)
    \/ (phase = "Expired") /\ \E flow_id \in StringValues : Checked_ExpireOAuthBrowserFlowAbsentExpired(flow_id)
    \/ (phase = "Refreshing") /\ \E flow_id \in StringValues : Checked_ExpireOAuthBrowserFlowAbsentRefreshing(flow_id)
    \/ (phase = "ReauthRequired") /\ \E flow_id \in StringValues : Checked_ExpireOAuthBrowserFlowAbsentReauthRequired(flow_id)
    \/ (phase = "Released") /\ \E flow_id \in StringValues : Checked_ExpireOAuthBrowserFlowReleased(flow_id)
    \/ (phase = "Valid") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E expires_at_millis \in 0..2 : \E max_outstanding_flows \in 0..2 : \E observed_global_outstanding_flows \in 0..2 : Checked_AdmitOAuthDeviceFlowValid(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    \/ (phase = "Expiring") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E expires_at_millis \in 0..2 : \E max_outstanding_flows \in 0..2 : \E observed_global_outstanding_flows \in 0..2 : Checked_AdmitOAuthDeviceFlowExpiring(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    \/ (phase = "Expired") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E expires_at_millis \in 0..2 : \E max_outstanding_flows \in 0..2 : \E observed_global_outstanding_flows \in 0..2 : Checked_AdmitOAuthDeviceFlowExpired(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    \/ (phase = "Refreshing") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E expires_at_millis \in 0..2 : \E max_outstanding_flows \in 0..2 : \E observed_global_outstanding_flows \in 0..2 : Checked_AdmitOAuthDeviceFlowRefreshing(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    \/ (phase = "ReauthRequired") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E expires_at_millis \in 0..2 : \E max_outstanding_flows \in 0..2 : \E observed_global_outstanding_flows \in 0..2 : Checked_AdmitOAuthDeviceFlowReauthRequired(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    \/ (phase = "Released") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E expires_at_millis \in 0..2 : \E max_outstanding_flows \in 0..2 : \E observed_global_outstanding_flows \in 0..2 : Checked_ReopenReleasedForOAuthDeviceFlowAdmission(flow_id, provider, expires_at_millis, max_outstanding_flows, observed_global_outstanding_flows)
    \/ (phase = "Valid") /\ \E observed_global_outstanding_flows \in 0..2 : \E max_outstanding_flows \in 0..2 : Checked_ConfirmOAuthDurableAdmissionValid(observed_global_outstanding_flows, max_outstanding_flows)
    \/ (phase = "Expiring") /\ \E observed_global_outstanding_flows \in 0..2 : \E max_outstanding_flows \in 0..2 : Checked_ConfirmOAuthDurableAdmissionExpiring(observed_global_outstanding_flows, max_outstanding_flows)
    \/ (phase = "Expired") /\ \E observed_global_outstanding_flows \in 0..2 : \E max_outstanding_flows \in 0..2 : Checked_ConfirmOAuthDurableAdmissionExpired(observed_global_outstanding_flows, max_outstanding_flows)
    \/ (phase = "Refreshing") /\ \E observed_global_outstanding_flows \in 0..2 : \E max_outstanding_flows \in 0..2 : Checked_ConfirmOAuthDurableAdmissionRefreshing(observed_global_outstanding_flows, max_outstanding_flows)
    \/ (phase = "ReauthRequired") /\ \E observed_global_outstanding_flows \in 0..2 : \E max_outstanding_flows \in 0..2 : Checked_ConfirmOAuthDurableAdmissionReauthRequired(observed_global_outstanding_flows, max_outstanding_flows)
    \/ (phase = "Released") /\ \E observed_global_outstanding_flows \in 0..2 : \E max_outstanding_flows \in 0..2 : Checked_ConfirmOAuthDurableAdmissionReleased(observed_global_outstanding_flows, max_outstanding_flows)
    \/ (phase = "Valid") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E now_millis \in 0..2 : Checked_VerifyOAuthDeviceFlowValid(flow_id, provider, now_millis)
    \/ (phase = "Expiring") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E now_millis \in 0..2 : Checked_VerifyOAuthDeviceFlowExpiring(flow_id, provider, now_millis)
    \/ (phase = "Expired") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E now_millis \in 0..2 : Checked_VerifyOAuthDeviceFlowExpired(flow_id, provider, now_millis)
    \/ (phase = "Refreshing") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E now_millis \in 0..2 : Checked_VerifyOAuthDeviceFlowRefreshing(flow_id, provider, now_millis)
    \/ (phase = "ReauthRequired") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E now_millis \in 0..2 : Checked_VerifyOAuthDeviceFlowReauthRequired(flow_id, provider, now_millis)
    \/ (phase = "Valid") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E now_millis \in 0..2 : Checked_BeginOAuthDevicePollValid(flow_id, provider, now_millis)
    \/ (phase = "Expiring") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E now_millis \in 0..2 : Checked_BeginOAuthDevicePollExpiring(flow_id, provider, now_millis)
    \/ (phase = "Expired") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E now_millis \in 0..2 : Checked_BeginOAuthDevicePollExpired(flow_id, provider, now_millis)
    \/ (phase = "Refreshing") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E now_millis \in 0..2 : Checked_BeginOAuthDevicePollRefreshing(flow_id, provider, now_millis)
    \/ (phase = "ReauthRequired") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E now_millis \in 0..2 : Checked_BeginOAuthDevicePollReauthRequired(flow_id, provider, now_millis)
    \/ (phase = "Valid") /\ \E flow_id \in StringValues : Checked_FinishOAuthDevicePollValid(flow_id)
    \/ (phase = "Expiring") /\ \E flow_id \in StringValues : Checked_FinishOAuthDevicePollExpiring(flow_id)
    \/ (phase = "Expired") /\ \E flow_id \in StringValues : Checked_FinishOAuthDevicePollExpired(flow_id)
    \/ (phase = "Refreshing") /\ \E flow_id \in StringValues : Checked_FinishOAuthDevicePollRefreshing(flow_id)
    \/ (phase = "ReauthRequired") /\ \E flow_id \in StringValues : Checked_FinishOAuthDevicePollReauthRequired(flow_id)
    \/ (phase = "Valid") /\ \E flow_id \in StringValues : Checked_FinishOAuthDevicePollAbsentValid(flow_id)
    \/ (phase = "Expiring") /\ \E flow_id \in StringValues : Checked_FinishOAuthDevicePollAbsentExpiring(flow_id)
    \/ (phase = "Expired") /\ \E flow_id \in StringValues : Checked_FinishOAuthDevicePollAbsentExpired(flow_id)
    \/ (phase = "Refreshing") /\ \E flow_id \in StringValues : Checked_FinishOAuthDevicePollAbsentRefreshing(flow_id)
    \/ (phase = "ReauthRequired") /\ \E flow_id \in StringValues : Checked_FinishOAuthDevicePollAbsentReauthRequired(flow_id)
    \/ (phase = "Released") /\ \E flow_id \in StringValues : Checked_FinishOAuthDevicePollReleased(flow_id)
    \/ (phase = "Valid") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E now_millis \in 0..2 : Checked_ConsumeOAuthDeviceFlowValid(flow_id, provider, now_millis)
    \/ (phase = "Expiring") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E now_millis \in 0..2 : Checked_ConsumeOAuthDeviceFlowExpiring(flow_id, provider, now_millis)
    \/ (phase = "Expired") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E now_millis \in 0..2 : Checked_ConsumeOAuthDeviceFlowExpired(flow_id, provider, now_millis)
    \/ (phase = "Refreshing") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E now_millis \in 0..2 : Checked_ConsumeOAuthDeviceFlowRefreshing(flow_id, provider, now_millis)
    \/ (phase = "ReauthRequired") /\ \E flow_id \in StringValues : \E provider \in StringValues : \E now_millis \in 0..2 : Checked_ConsumeOAuthDeviceFlowReauthRequired(flow_id, provider, now_millis)
    \/ (phase = "Valid") /\ \E flow_id \in StringValues : Checked_ExpireOAuthDeviceFlowValid(flow_id)
    \/ (phase = "Expiring") /\ \E flow_id \in StringValues : Checked_ExpireOAuthDeviceFlowExpiring(flow_id)
    \/ (phase = "Expired") /\ \E flow_id \in StringValues : Checked_ExpireOAuthDeviceFlowExpired(flow_id)
    \/ (phase = "Refreshing") /\ \E flow_id \in StringValues : Checked_ExpireOAuthDeviceFlowRefreshing(flow_id)
    \/ (phase = "ReauthRequired") /\ \E flow_id \in StringValues : Checked_ExpireOAuthDeviceFlowReauthRequired(flow_id)
    \/ (phase = "Valid") /\ \E flow_id \in StringValues : Checked_ExpireOAuthDeviceFlowAbsentValid(flow_id)
    \/ (phase = "Expiring") /\ \E flow_id \in StringValues : Checked_ExpireOAuthDeviceFlowAbsentExpiring(flow_id)
    \/ (phase = "Expired") /\ \E flow_id \in StringValues : Checked_ExpireOAuthDeviceFlowAbsentExpired(flow_id)
    \/ (phase = "Refreshing") /\ \E flow_id \in StringValues : Checked_ExpireOAuthDeviceFlowAbsentRefreshing(flow_id)
    \/ (phase = "ReauthRequired") /\ \E flow_id \in StringValues : Checked_ExpireOAuthDeviceFlowAbsentReauthRequired(flow_id)
    \/ (phase = "Released") /\ \E flow_id \in StringValues : Checked_ExpireOAuthDeviceFlowReleased(flow_id)
    \/ (phase = "Valid") /\ \E intent \in CredentialUseIntentValues : Checked_ResolveCredentialUseAdmissionValidUseAuthorizedValid(intent)
    \/ (phase = "Valid") /\ \E intent \in CredentialUseIntentValues : Checked_ResolveCredentialUseAdmissionValidHoldAuthorizedValid(intent)
    \/ (phase = "Valid") /\ \E intent \in CredentialUseIntentValues : Checked_ResolveCredentialUseAdmissionValidBeginRefreshValid(intent)
    \/ (phase = "Valid") /\ \E intent \in CredentialUseIntentValues : Checked_ResolveCredentialUseAdmissionValidNoCredentialValid(intent)
    \/ (phase = "Expiring") /\ \E intent \in CredentialUseIntentValues : Checked_ResolveCredentialUseAdmissionExpiringUseRefreshExpiring(intent)
    \/ (phase = "Expiring") /\ \E intent \in CredentialUseIntentValues : Checked_ResolveCredentialUseAdmissionExpiringHoldAuthorizedExpiring(intent)
    \/ (phase = "Expiring") /\ \E intent \in CredentialUseIntentValues : Checked_ResolveCredentialUseAdmissionExpiringBeginRefreshExpiring(intent)
    \/ (phase = "Expiring") /\ \E intent \in CredentialUseIntentValues : Checked_ResolveCredentialUseAdmissionExpiringNoCredentialExpiring(intent)
    \/ (phase = "Expired") /\ \E intent \in CredentialUseIntentValues : Checked_ResolveCredentialUseAdmissionExpiredUseRefreshExpired(intent)
    \/ (phase = "Expired") /\ \E intent \in CredentialUseIntentValues : Checked_ResolveCredentialUseAdmissionExpiredHoldRefreshExpired(intent)
    \/ (phase = "Expired") /\ \E intent \in CredentialUseIntentValues : Checked_ResolveCredentialUseAdmissionExpiredBeginRefreshExpired(intent)
    \/ (phase = "Expired") /\ \E intent \in CredentialUseIntentValues : Checked_ResolveCredentialUseAdmissionExpiredNoCredentialExpired(intent)
    \/ (phase = "Refreshing") /\ \E intent \in CredentialUseIntentValues : Checked_ResolveCredentialUseAdmissionRefreshingUseRefreshRefreshing(intent)
    \/ (phase = "Refreshing") /\ \E intent \in CredentialUseIntentValues : Checked_ResolveCredentialUseAdmissionRefreshingHoldAuthorizedRefreshing(intent)
    \/ (phase = "Refreshing") /\ \E intent \in CredentialUseIntentValues : Checked_ResolveCredentialUseAdmissionRefreshingBeginAlreadyRefreshingRefreshing(intent)
    \/ (phase = "Refreshing") /\ \E intent \in CredentialUseIntentValues : Checked_ResolveCredentialUseAdmissionRefreshingNoCredentialUseOrHoldRefreshing(intent)
    \/ (phase = "ReauthRequired") /\ \E intent \in CredentialUseIntentValues : Checked_ResolveCredentialUseAdmissionReauthRequiredReauthRequired(intent)
    \/ (phase = "Released") /\ \E intent \in CredentialUseIntentValues : Checked_ResolveCredentialUseAdmissionReleasedReleased(intent)
    \/ (phase = "Valid") /\ \E refresh_allowed \in BOOLEAN : Checked_ResolveOAuthLoginCredentialDispositionUseCachedValid(TRUE, FALSE, refresh_allowed)
    \/ (phase = "Valid") /\ \E arg_credential_present \in BOOLEAN : \E force_refresh \in BOOLEAN : Checked_ResolveOAuthLoginCredentialDispositionRefreshValidValid(arg_credential_present, force_refresh, TRUE)
    \/ (phase = "Valid") /\ \E arg_credential_present \in BOOLEAN : \E force_refresh \in BOOLEAN : Checked_ResolveOAuthLoginCredentialDispositionRefreshDisallowedValidValid(arg_credential_present, force_refresh, FALSE)
    \/ (phase = "Expiring") /\ \E arg_credential_present \in BOOLEAN : \E force_refresh \in BOOLEAN : Checked_ResolveOAuthLoginCredentialDispositionRefreshNonValidExpiring(arg_credential_present, force_refresh, TRUE)
    \/ (phase = "Expired") /\ \E arg_credential_present \in BOOLEAN : \E force_refresh \in BOOLEAN : Checked_ResolveOAuthLoginCredentialDispositionRefreshNonValidExpired(arg_credential_present, force_refresh, TRUE)
    \/ (phase = "Refreshing") /\ \E arg_credential_present \in BOOLEAN : \E force_refresh \in BOOLEAN : Checked_ResolveOAuthLoginCredentialDispositionRefreshNonValidRefreshing(arg_credential_present, force_refresh, TRUE)
    \/ (phase = "ReauthRequired") /\ \E arg_credential_present \in BOOLEAN : \E force_refresh \in BOOLEAN : Checked_ResolveOAuthLoginCredentialDispositionRefreshNonValidReauthRequired(arg_credential_present, force_refresh, TRUE)
    \/ (phase = "Released") /\ \E arg_credential_present \in BOOLEAN : \E force_refresh \in BOOLEAN : Checked_ResolveOAuthLoginCredentialDispositionRefreshNonValidReleased(arg_credential_present, force_refresh, TRUE)
    \/ (phase = "Expiring") /\ \E arg_credential_present \in BOOLEAN : \E force_refresh \in BOOLEAN : Checked_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidExpiring(arg_credential_present, force_refresh, FALSE)
    \/ (phase = "Expired") /\ \E arg_credential_present \in BOOLEAN : \E force_refresh \in BOOLEAN : Checked_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidExpired(arg_credential_present, force_refresh, FALSE)
    \/ (phase = "Refreshing") /\ \E arg_credential_present \in BOOLEAN : \E force_refresh \in BOOLEAN : Checked_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidRefreshing(arg_credential_present, force_refresh, FALSE)
    \/ (phase = "ReauthRequired") /\ \E arg_credential_present \in BOOLEAN : \E force_refresh \in BOOLEAN : Checked_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidReauthRequired(arg_credential_present, force_refresh, FALSE)
    \/ (phase = "Released") /\ \E arg_credential_present \in BOOLEAN : \E force_refresh \in BOOLEAN : Checked_ResolveOAuthLoginCredentialDispositionRefreshDisallowedNonValidReleased(arg_credential_present, force_refresh, FALSE)
    \/ (phase = "Valid") /\ \E arg_credential_material_fingerprint \in StringValues : Checked_ResolveSourceCredentialPublicationNewMaterialValid(arg_credential_material_fingerprint)
    \/ (phase = "Expiring") /\ \E arg_credential_material_fingerprint \in StringValues : Checked_ResolveSourceCredentialPublicationNewMaterialExpiring(arg_credential_material_fingerprint)
    \/ (phase = "Expired") /\ \E arg_credential_material_fingerprint \in StringValues : Checked_ResolveSourceCredentialPublicationNewMaterialExpired(arg_credential_material_fingerprint)
    \/ (phase = "Refreshing") /\ \E arg_credential_material_fingerprint \in StringValues : Checked_ResolveSourceCredentialPublicationNewMaterialRefreshing(arg_credential_material_fingerprint)
    \/ (phase = "ReauthRequired") /\ \E arg_credential_material_fingerprint \in StringValues : Checked_ResolveSourceCredentialPublicationNewMaterialReauthRequired(arg_credential_material_fingerprint)
    \/ (phase = "Released") /\ \E arg_credential_material_fingerprint \in StringValues : Checked_ResolveSourceCredentialPublicationNewMaterialReleased(arg_credential_material_fingerprint)
    \/ (phase = "Expiring") /\ \E arg_credential_material_fingerprint \in StringValues : Checked_ResolveSourceCredentialPublicationRenewalExpiring(arg_credential_material_fingerprint)
    \/ (phase = "Expired") /\ \E arg_credential_material_fingerprint \in StringValues : Checked_ResolveSourceCredentialPublicationRenewalExpired(arg_credential_material_fingerprint)
    \/ (phase = "Valid") /\ \E arg_credential_material_fingerprint \in StringValues : Checked_ResolveSourceCredentialPublicationAlreadyPublishedValid(arg_credential_material_fingerprint)
    \/ (phase = "Refreshing") /\ \E arg_credential_material_fingerprint \in StringValues : Checked_ResolveSourceCredentialPublicationAlreadyPublishedRefreshing(arg_credential_material_fingerprint)
    \/ (phase = "ReauthRequired") /\ \E arg_credential_material_fingerprint \in StringValues : Checked_ResolveSourceCredentialPublicationAlreadyPublishedReauthRequired(arg_credential_material_fingerprint)
    \/ (phase = "Released") /\ \E arg_credential_material_fingerprint \in StringValues : Checked_ResolveSourceCredentialPublicationAlreadyPublishedReleased(arg_credential_material_fingerprint)
    \/ (phase = "Expiring") /\ \E expires_at_ts \in OptionU64Values : \E arg_credential_published_at_millis \in 0..2 : \E arg_credential_material_fingerprint \in OptionStringValues : Checked_AcquireFromExpiring(expires_at_ts, arg_credential_published_at_millis, arg_credential_material_fingerprint)
    \/ (phase = "Expired") /\ \E expires_at_ts \in OptionU64Values : \E arg_credential_published_at_millis \in 0..2 : \E arg_credential_material_fingerprint \in OptionStringValues : Checked_AcquireFromExpired(expires_at_ts, arg_credential_published_at_millis, arg_credential_material_fingerprint)
    \/ (phase = "Valid") /\ \E refused_credential_generation \in 0..2 : \E refused_credential_material_fingerprint \in OptionStringValues : Checked_MarkPublicationRefusedFromValid(refused_credential_generation, refused_credential_material_fingerprint)
    \/ (phase = "Expiring") /\ \E refused_credential_generation \in 0..2 : \E refused_credential_material_fingerprint \in OptionStringValues : Checked_MarkPublicationRefusedFromExpiring(refused_credential_generation, refused_credential_material_fingerprint)
    \/ (phase = "Expired") /\ \E refused_credential_generation \in 0..2 : \E refused_credential_material_fingerprint \in OptionStringValues : Checked_MarkPublicationRefusedFromExpired(refused_credential_generation, refused_credential_material_fingerprint)
    \/ (phase = "Refreshing") /\ \E refused_credential_generation \in 0..2 : \E refused_credential_material_fingerprint \in OptionStringValues : Checked_MarkPublicationRefusedFromRefreshing(refused_credential_generation, refused_credential_material_fingerprint)
    \/ (phase = "Valid") /\ \E refused_credential_generation \in 0..2 : \E refused_credential_material_fingerprint \in OptionStringValues : Checked_MarkPublicationRefusedSupersededValid(refused_credential_generation, refused_credential_material_fingerprint)
    \/ (phase = "Expiring") /\ \E refused_credential_generation \in 0..2 : \E refused_credential_material_fingerprint \in OptionStringValues : Checked_MarkPublicationRefusedSupersededExpiring(refused_credential_generation, refused_credential_material_fingerprint)
    \/ (phase = "Expired") /\ \E refused_credential_generation \in 0..2 : \E refused_credential_material_fingerprint \in OptionStringValues : Checked_MarkPublicationRefusedSupersededExpired(refused_credential_generation, refused_credential_material_fingerprint)
    \/ (phase = "Refreshing") /\ \E refused_credential_generation \in 0..2 : \E refused_credential_material_fingerprint \in OptionStringValues : Checked_MarkPublicationRefusedSupersededRefreshing(refused_credential_generation, refused_credential_material_fingerprint)
    \/ (phase = "ReauthRequired") /\ \E refused_credential_generation \in 0..2 : \E refused_credential_material_fingerprint \in OptionStringValues : Checked_MarkPublicationRefusedWithdrawnReauthRequired(refused_credential_generation, refused_credential_material_fingerprint)
    \/ (phase = "Released") /\ \E refused_credential_generation \in 0..2 : \E refused_credential_material_fingerprint \in OptionStringValues : Checked_MarkPublicationRefusedWithdrawnReleased(refused_credential_generation, refused_credential_material_fingerprint)
    \/ (phase = "ReauthRequired") /\ \E stored_published_at_millis \in 0..2 : Checked_ResolveStoredPublicationAdoptionTakeReauthRequired(stored_published_at_millis)
    \/ (phase = "ReauthRequired") /\ \E stored_published_at_millis \in 0..2 : Checked_ResolveStoredPublicationAdoptionKeepRefusedReauthRequired(stored_published_at_millis)
    \/ (phase = "Valid") /\ \E stored_published_at_millis \in 0..2 : Checked_ResolveStoredPublicationAdoptionKeepValid(stored_published_at_millis)
    \/ (phase = "Expiring") /\ \E stored_published_at_millis \in 0..2 : Checked_ResolveStoredPublicationAdoptionKeepExpiring(stored_published_at_millis)
    \/ (phase = "Expired") /\ \E stored_published_at_millis \in 0..2 : Checked_ResolveStoredPublicationAdoptionKeepExpired(stored_published_at_millis)
    \/ (phase = "Refreshing") /\ \E stored_published_at_millis \in 0..2 : Checked_ResolveStoredPublicationAdoptionKeepRefreshing(stored_published_at_millis)
    \/ (phase = "Released") /\ \E stored_published_at_millis \in 0..2 : Checked_ResolveStoredPublicationAdoptionKeepReleased(stored_published_at_millis)
    \/ Checked_ResolveFallbackResumeAdmissionAdmitValid
    \/ Checked_ResolveFallbackResumeAdmissionAdmitExpiring
    \/ Checked_ResolveFallbackResumeAdmissionAdmitExpired
    \/ Checked_ResolveFallbackResumeAdmissionAdmitRefreshing
    \/ Checked_ResolveFallbackResumeAdmissionHoldNoCredentialValid
    \/ Checked_ResolveFallbackResumeAdmissionHoldNoCredentialExpiring
    \/ Checked_ResolveFallbackResumeAdmissionHoldNoCredentialExpired
    \/ Checked_ResolveFallbackResumeAdmissionHoldNoCredentialRefreshing
    \/ Checked_ResolveFallbackResumeAdmissionHoldNewSignInReauthRequired
    \/ Checked_ResolveFallbackResumeAdmissionHoldAbsentReleased
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
