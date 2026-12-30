//! Runtime impl of [`meerkat_core::handles::AuthLeaseHandle`].
//!
//! Per-credential [`AuthMachine`](crate::auth_machine) instances, keyed by
//! typed [`LeaseKey`](meerkat_core::handles::LeaseKey). Each trait
//! method looks up or creates the corresponding machine, then fires
//! the matching DSL input. `snapshot` projects the machine's phase
//! + expires_at back out.
//!
//! The original Phase 1.5-rev design absorbed auth state into
//! MeerkatMachine as Sets+Maps keyed by binding. Post-review that was
//! rejected: auth lifecycle is orthogonal to MeerkatMachine's
//! lifecycle, and carrying it there grew the TLC state space without
//! unifying any semantics (dogma §19). Splitting it out per credential
//! keeps each machine small, aligns the fact "this credential's lease
//! state" with one canonical owner per dogma §1, and decouples auth
//! evolution from core-runtime evolution.

use std::collections::HashMap;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Weak;
use std::sync::{Arc, Mutex};

#[cfg(not(target_arch = "wasm32"))]
use meerkat_core::AuthCredentialIdentity;
use meerkat_core::auth::{RefreshFailureDisposition, RefreshFailureObservation};
use meerkat_core::generated::auth_lease_durable_lifecycle_marker::AuthLeaseDurableRestorePublication;
use meerkat_core::handles::{
    AuthLeaseHandle, AuthLeasePhase, AuthLeaseRestoreSnapshot, AuthLeaseSnapshot,
    AuthLeaseTransition, CredentialFingerprint, DslTransitionError, LeaseKey,
    SourceCredentialPublication,
};
use meerkat_core::time_compat::{SystemTime, UNIX_EPOCH};

use crate::auth_machine::dsl as auth_dsl;

fn current_time_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Emit a structured audit record for accepted auth-lease DSL mutations.
/// Unchanged credential-freshness observations are omitted; observations that
/// change lifecycle facts and all explicit mutations retain their records.
/// REST/RPC surfaces (and any other `tracing::Subscriber`
/// consumer) can filter on `target = "meerkat::auth::audit"` to build
/// a persistent audit log without the shell inventing the fact set
/// (dogma §17 — surfaces observe, they do not own lifecycle truth).
///
/// Deferral §5: structured observability for auth events. We emit at
/// the single choke point where DSL transitions succeed, not from each
/// caller — that keeps the audit trail aligned with the machine's
/// actual acceptance of the transition and avoids duplication /
/// drift (dogma §1).
fn emit_audit(
    lease_key: &LeaseKey,
    action: &'static str,
    from_phase: AuthLeasePhase,
    to_phase: AuthLeasePhase,
) {
    tracing::info!(
        target: "meerkat::auth::audit",
        lease_key = %lease_key,
        realm = %lease_key.realm(),
        binding = ?lease_key.binding().map(meerkat_core::BindingId::as_str),
        account = ?lease_key.account().map(meerkat_core::CredentialAccountId::as_str),
        profile = ?lease_key.profile().map(meerkat_core::ProfileId::as_str),
        action = %action,
        from_phase = ?from_phase,
        to_phase = ?to_phase,
        "auth lease transition"
    );
}

/// Runtime-backed [`AuthLeaseHandle`] impl.
///
/// Holds a mutex-guarded registry of per-credential [`auth_dsl::AuthMachineAuthority`]
/// instances. Lookup-or-insert happens on first `acquire_lease`; release is
/// also allowed before acquire so token-clear surfaces remain idempotent after
/// process restart.
#[derive(Clone)]
pub struct RuntimeAuthLeaseHandle {
    machines: Arc<Mutex<AuthLeaseRegistry>>,
    // Exported credential capabilities retain the actual backend execution
    // owner independently of the MeerkatMachine that published them.
    _execution_custody: Option<Arc<crate::store::RuntimeStoreExecutionClaim>>,
    #[cfg(not(target_arch = "wasm32"))]
    release_observers: Arc<Mutex<Vec<Weak<dyn AuthLeaseReleaseObserver>>>>,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub(crate) struct ReleasedOAuthFlows {
    pub lease_key: LeaseKey,
    pub browser_flow_ids: Vec<String>,
    pub device_flow_ids: Vec<String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ReleasedOAuthFlows {
    fn empty(lease_key: LeaseKey) -> Self {
        Self {
            lease_key,
            browser_flow_ids: Vec::new(),
            device_flow_ids: Vec::new(),
        }
    }

    fn dedup(&mut self) {
        self.browser_flow_ids.sort();
        self.browser_flow_ids.dedup();
        self.device_flow_ids.sort();
        self.device_flow_ids.dedup();
    }
}

fn restore_phase_to_dsl(phase: AuthLeasePhase) -> auth_dsl::AuthLifecyclePhase {
    match phase {
        AuthLeasePhase::Valid => auth_dsl::AuthLifecyclePhase::Valid,
        AuthLeasePhase::Expiring => auth_dsl::AuthLifecyclePhase::Expiring,
        AuthLeasePhase::Expired => auth_dsl::AuthLifecyclePhase::Expired,
        AuthLeasePhase::Refreshing => auth_dsl::AuthLifecyclePhase::Refreshing,
        AuthLeasePhase::ReauthRequired => auth_dsl::AuthLifecyclePhase::ReauthRequired,
        AuthLeasePhase::Released => auth_dsl::AuthLifecyclePhase::Released,
    }
}

fn restore_input_from_lifecycle(
    lifecycle_phase: auth_dsl::AuthLifecyclePhase,
    expires_at: Option<u64>,
    last_refresh: Option<u64>,
    refresh_attempt: u64,
    credential_present: bool,
    credential_generation: u64,
    credential_published_at_millis: Option<u64>,
) -> auth_dsl::AuthMachineInput {
    auth_dsl::AuthMachineInput::RestoreAuthoritySnapshot {
        lifecycle_phase,
        expires_at,
        last_refresh,
        refresh_attempt,
        credential_present,
        credential_generation,
        credential_published_at_millis,
    }
}

#[allow(clippy::too_many_arguments)]
fn restore_credential_lifecycle_snapshot_input(
    lifecycle_phase: Option<auth_dsl::AuthLifecyclePhase>,
    expires_at: Option<u64>,
    last_refresh: Option<u64>,
    refresh_attempt: u64,
    credential_present: bool,
    credential_generation: u64,
    credential_published_at_millis: Option<u64>,
    restored_oauth_membership_observed: bool,
    adopted_marker_generation: Option<u64>,
    released_publication_at_millis: Option<u64>,
) -> auth_dsl::AuthMachineInput {
    auth_dsl::AuthMachineInput::RestoreCredentialLifecycleSnapshot {
        lifecycle_phase,
        expires_at,
        last_refresh,
        refresh_attempt,
        credential_present,
        credential_generation,
        credential_published_at_millis,
        restored_oauth_membership_observed,
        adopted_marker_generation,
        released_publication_at_millis,
    }
}

// Test-only restore-path fixture plumbing: the production restore arm was
// deleted by K7 (clear+release is one AuthMachine-authorized transition);
// these helpers remain solely to drive the generated restore guards in tests.
#[cfg(test)]
fn append_restore_oauth_inputs_from_state(
    inputs: &mut Vec<auth_dsl::AuthMachineInput>,
    poll_inputs: &mut Vec<auth_dsl::AuthMachineInput>,
    state: &auth_dsl::AuthMachineState,
) {
    for flow_id in &state.oauth_browser_flow_ids {
        inputs.push(auth_dsl::AuthMachineInput::RestoreOAuthBrowserFlow {
            flow_id: flow_id.clone(),
            provider: state.oauth_browser_flow_providers.get(flow_id).cloned(),
            redirect_uri: state.oauth_browser_flow_redirect_uris.get(flow_id).cloned(),
            expires_at_millis: state
                .oauth_browser_flow_expires_at_millis
                .get(flow_id)
                .copied(),
        });
    }
    for flow_id in &state.oauth_device_flow_ids {
        inputs.push(auth_dsl::AuthMachineInput::RestoreOAuthDeviceFlow {
            flow_id: flow_id.clone(),
            provider: state.oauth_device_flow_providers.get(flow_id).cloned(),
            expires_at_millis: state
                .oauth_device_flow_expires_at_millis
                .get(flow_id)
                .copied(),
        });
    }
    for poll_id in &state.oauth_device_poll_ids {
        poll_inputs.push(auth_dsl::AuthMachineInput::RestoreOAuthDevicePoll {
            flow_id: poll_id.clone(),
        });
    }
}

// Test-only restore-path fixture plumbing: the production restore arm was
// deleted by K7 (clear+release is one AuthMachine-authorized transition);
// these helpers remain solely to drive the generated restore guards in tests.
#[cfg(test)]
fn restore_oauth_inputs_from_states(
    states: &[&auth_dsl::AuthMachineState],
) -> Vec<auth_dsl::AuthMachineInput> {
    let mut inputs = Vec::new();
    let mut poll_inputs = Vec::new();
    for state in states {
        append_restore_oauth_inputs_from_state(&mut inputs, &mut poll_inputs, state);
    }
    inputs.extend(poll_inputs);
    inputs
}

// Test-only restore-path fixture plumbing: the production restore arm was
// deleted by K7 (clear+release is one AuthMachine-authorized transition);
// these helpers remain solely to drive the generated restore guards in tests.
#[cfg(test)]
fn restore_oauth_membership_observed(states: &[&auth_dsl::AuthMachineState]) -> bool {
    states
        .iter()
        .any(|state| state.oauth_outstanding_flow_count > 0)
}

fn map_auth_machine_error(
    err: auth_dsl::AuthMachineTransitionError,
    context: &'static str,
) -> DslTransitionError {
    let reason = err.to_string();
    match err {
        auth_dsl::AuthMachineTransitionError::GuardRejected { .. } => {
            DslTransitionError::guard_rejected(context, reason)
        }
        auth_dsl::AuthMachineTransitionError::NoMatchingTransition { .. }
        | auth_dsl::AuthMachineTransitionError::AbsentMapKey { .. } => {
            DslTransitionError::no_matching(context, reason)
        }
        auth_dsl::AuthMachineTransitionError::RecoveredStateInvariantRejected { .. } => {
            DslTransitionError::recovered_state_invariant_rejected(context, reason)
        }
    }
}

fn apply_restore_input(
    authority: &mut auth_dsl::AuthMachineAuthority,
    lease_key: &LeaseKey,
    input: auth_dsl::AuthMachineInput,
    context: &'static str,
) -> Result<(AuthLeasePhase, AuthLeaseTransition), DslTransitionError> {
    let transition = auth_dsl::AuthMachineMutator::apply(authority, input)
        .map_err(|err| map_auth_machine_error(err, context))?;
    let auth_transition = auth_lease_transition_from_generated_publication(
        lease_key,
        authority,
        &transition,
        context,
    )?;
    Ok((
        map_phase(authority.state().lifecycle_phase),
        auth_transition,
    ))
}

/// Ask the AuthMachine whether the lease takes a stored publication of its
/// credential published at `stored_published_at_millis`
/// (`ResolveStoredPublicationAdoption`). Read-only: the verdict is taken on
/// a transient authority recovered from the live state, so the registry is
/// never changed and no lifecycle audit fires. A lease the registry never
/// held requires no new sign-in and answers Keep: the caller's own rule for
/// an absent lease decides.
fn classify_stored_publication(
    registry: &AuthLeaseRegistry,
    lease_key: &LeaseKey,
    stored_published_at_millis: u64,
    context: &'static str,
) -> Result<meerkat_core::handles::StoredPublicationAdoption, DslTransitionError> {
    let Some(authority) = registry.authorities.get(lease_key) else {
        return Ok(meerkat_core::handles::StoredPublicationAdoption::Keep);
    };
    let mut transient =
        auth_dsl::AuthMachineAuthority::recover_from_state(authority.state().clone())
            .map_err(|err| map_auth_machine_error(err, context))?;
    let transition = auth_dsl::AuthMachineMutator::apply(
        &mut transient,
        auth_dsl::AuthMachineInput::ResolveStoredPublicationAdoption {
            stored_published_at_millis,
        },
    )
    .map_err(|err| map_auth_machine_error(err, context))?;

    let mut resolved = None;
    for effect in transition.effects() {
        if let auth_dsl::AuthMachineEffect::StoredPublicationAdoptionResolved { disposition } =
            effect
            && resolved.replace(*disposition).is_some()
        {
            return Err(DslTransitionError::no_matching(
                context,
                format!(
                    "AuthMachine emitted multiple stored-publication verdicts for `{lease_key}`"
                ),
            ));
        }
    }

    match resolved {
        Some(auth_dsl::StoredPublicationAdoptionDisposition::Take) => {
            Ok(meerkat_core::handles::StoredPublicationAdoption::Take)
        }
        Some(auth_dsl::StoredPublicationAdoptionDisposition::Keep) => {
            Ok(meerkat_core::handles::StoredPublicationAdoption::Keep)
        }
        None => Err(DslTransitionError::no_matching(
            context,
            format!("AuthMachine emitted no stored-publication verdict for `{lease_key}`"),
        )),
    }
}

fn apply_restore_input_to_registry(
    registry: &mut AuthLeaseRegistry,
    lease_key: &LeaseKey,
    input: auth_dsl::AuthMachineInput,
    context: &'static str,
) -> Result<(AuthLeasePhase, AuthLeaseTransition), DslTransitionError> {
    let authority = registry
        .authorities
        .entry(lease_key.clone())
        .or_insert_with(auth_dsl::AuthMachineAuthority::new);
    apply_restore_input(authority, lease_key, input, context)
}

// Test-only restore-path fixture plumbing: the production restore arm was
// deleted by K7 (clear+release is one AuthMachine-authorized transition);
// these helpers remain solely to drive the generated restore guards in tests.
#[cfg(test)]
fn restore_authority_from_registry(
    registry: &AuthLeaseRegistry,
    lease_key: &LeaseKey,
    context: &'static str,
) -> Result<auth_dsl::AuthMachineAuthority, DslTransitionError> {
    match registry.authorities.get(lease_key) {
        Some(authority) => {
            auth_dsl::AuthMachineAuthority::recover_from_state(authority.state().clone())
                .map_err(|err| map_auth_machine_error(err, context))
        }
        None => Ok(auth_dsl::AuthMachineAuthority::new()),
    }
}

// Test-only restore-path fixture plumbing: the production restore arm was
// deleted by K7 (clear+release is one AuthMachine-authorized transition);
// these helpers remain solely to drive the generated restore guards in tests.
#[cfg(test)]
fn apply_restore_inputs_to_registry(
    registry: &mut AuthLeaseRegistry,
    lease_key: &LeaseKey,
    lifecycle_input: auth_dsl::AuthMachineInput,
    oauth_inputs: Vec<auth_dsl::AuthMachineInput>,
    context: &'static str,
) -> Result<(AuthLeasePhase, AuthLeaseTransition), DslTransitionError> {
    let mut authority = restore_authority_from_registry(registry, lease_key, context)?;
    let restored = apply_restore_input(&mut authority, lease_key, lifecycle_input, context)?;
    for input in oauth_inputs {
        apply_restore_input(&mut authority, lease_key, input, context)?;
    }
    registry.authorities.insert(lease_key.clone(), authority);
    Ok(restored)
}

// Test-only restore-path fixture plumbing: the production restore arm was
// deleted by K7 (clear+release is one AuthMachine-authorized transition);
// these helpers remain solely to drive the generated restore guards in tests.
#[cfg(test)]
fn restore_state_to_registry(
    registry: &mut AuthLeaseRegistry,
    lease_key: &LeaseKey,
    state: &auth_dsl::AuthMachineState,
    context: &'static str,
) -> Result<(AuthLeasePhase, AuthLeaseTransition), DslTransitionError> {
    restore_state_with_oauth_sources_to_registry(registry, lease_key, state, &[state], context)
}

// Test-only restore-path fixture plumbing: the production restore arm was
// deleted by K7 (clear+release is one AuthMachine-authorized transition);
// these helpers remain solely to drive the generated restore guards in tests.
#[cfg(test)]
fn restore_state_with_oauth_sources_to_registry(
    registry: &mut AuthLeaseRegistry,
    lease_key: &LeaseKey,
    lifecycle_state: &auth_dsl::AuthMachineState,
    oauth_sources: &[&auth_dsl::AuthMachineState],
    context: &'static str,
) -> Result<(AuthLeasePhase, AuthLeaseTransition), DslTransitionError> {
    let oauth_inputs = restore_oauth_inputs_from_states(oauth_sources);
    apply_restore_inputs_to_registry(
        registry,
        lease_key,
        restore_credential_lifecycle_snapshot_input(
            Some(lifecycle_state.lifecycle_phase),
            lifecycle_state.expires_at,
            lifecycle_state.last_refresh,
            lifecycle_state.refresh_attempt,
            lifecycle_state.credential_present,
            lifecycle_state.credential_generation,
            lifecycle_state.credential_published_at_millis,
            restore_oauth_membership_observed(oauth_sources),
            lifecycle_state.adopted_marker_generation,
            lifecycle_state.released_publication_at_millis,
        ),
        oauth_inputs,
        context,
    )
}

fn auth_lease_transition_from_generated_publication(
    lease_key: &LeaseKey,
    authority: &auth_dsl::AuthMachineAuthority,
    transition: &auth_dsl::AuthMachineTransition,
    context: &'static str,
) -> Result<AuthLeaseTransition, DslTransitionError> {
    match maybe_auth_lease_transition_from_generated_publication(
        lease_key, authority, transition, context,
    )? {
        Some(transition) => Ok(transition),
        None => Err(DslTransitionError::no_matching(
            context,
            "AuthMachine transition emitted no lifecycle publication obligation",
        )),
    }
}

fn maybe_auth_lease_transition_from_generated_publication(
    lease_key: &LeaseKey,
    authority: &auth_dsl::AuthMachineAuthority,
    transition: &auth_dsl::AuthMachineTransition,
    context: &'static str,
) -> Result<Option<AuthLeaseTransition>, DslTransitionError> {
    let mut obligations =
        crate::protocol_auth_lease_lifecycle_publication::extract_obligations(transition);
    if obligations.is_empty() {
        return Ok(None);
    }
    if obligations.len() != 1 {
        return Err(DslTransitionError::no_matching(
            context,
            format!(
                "AuthMachine transition emitted {} lifecycle publication obligations",
                obligations.len()
            ),
        ));
    }
    let scope =
        crate::protocol_auth_lease_lifecycle_publication::AuthLeaseLifecyclePublicationScope::from_authority(
            lease_key.clone(),
            authority,
        );
    obligations
        .remove(0)
        .into_auth_lease_transition(scope)
        .map(Some)
        .map_err(|err| {
            DslTransitionError::no_matching(
                context,
                format!("AuthMachine lifecycle publication handoff failed: {err}"),
            )
        })
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) trait AuthLeaseReleaseObserver: Send + Sync {
    /// Retain the actual native owner's synchronous custody through Acquire.
    /// This is distinct from OAuth cleanup during release: no callback may
    /// perform I/O, and no copied absence observation authorizes replacement.
    fn with_auth_lease_replacement(
        &self,
        _lease_key: &LeaseKey,
        operation: &mut dyn FnMut() -> Result<AuthLeaseTransition, DslTransitionError>,
    ) -> Result<AuthLeaseTransition, DslTransitionError> {
        operation()
    }

    fn begin_auth_lease_release<'a>(
        &'a self,
        _lease_key: &LeaseKey,
    ) -> Result<Option<Box<dyn AuthLeaseReleasePermit + 'a>>, DslTransitionError> {
        Ok(None)
    }

    fn oauth_flows_for_release(
        &self,
        lease_key: &LeaseKey,
    ) -> Result<ReleasedOAuthFlows, DslTransitionError> {
        Ok(ReleasedOAuthFlows::empty(lease_key.clone()))
    }

    fn auth_lease_released(&self, released: &ReleasedOAuthFlows) -> Result<(), DslTransitionError>;
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) trait AuthLeaseReleasePermit {}

#[cfg(test)]
pub(crate) type ReleaseAfterAcceptHook = Arc<dyn Fn(&LeaseKey) + Send + Sync>;

#[cfg(test)]
static RELEASE_AFTER_ACCEPT_HOOK: std::sync::OnceLock<Mutex<Option<ReleaseAfterAcceptHook>>> =
    std::sync::OnceLock::new();

#[cfg(test)]
static RELEASE_AFTER_ACCEPT_HOOK_SERIAL: std::sync::OnceLock<Mutex<()>> =
    std::sync::OnceLock::new();

#[cfg(test)]
pub(crate) type ReleaseBeforeCommitHook = Arc<dyn Fn(&LeaseKey) + Send + Sync>;

#[cfg(test)]
static RELEASE_BEFORE_COMMIT_HOOK: std::sync::OnceLock<Mutex<Option<ReleaseBeforeCommitHook>>> =
    std::sync::OnceLock::new();

#[cfg(test)]
static RELEASE_BEFORE_COMMIT_HOOK_SERIAL: std::sync::OnceLock<Mutex<()>> =
    std::sync::OnceLock::new();

#[cfg(test)]
pub(crate) struct ReleaseAfterAcceptHookGuard {
    _serial: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl Drop for ReleaseAfterAcceptHookGuard {
    fn drop(&mut self) {
        set_release_after_accept_hook_for_test(None);
    }
}

#[cfg(test)]
pub(crate) struct ReleaseBeforeCommitHookGuard {
    _serial: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl Drop for ReleaseBeforeCommitHookGuard {
    fn drop(&mut self) {
        set_release_before_commit_hook_for_test(None);
    }
}

#[cfg(test)]
pub(crate) fn install_release_after_accept_hook_for_test(
    hook: ReleaseAfterAcceptHook,
) -> ReleaseAfterAcceptHookGuard {
    let serial = RELEASE_AFTER_ACCEPT_HOOK_SERIAL
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    set_release_after_accept_hook_for_test(Some(hook));
    ReleaseAfterAcceptHookGuard { _serial: serial }
}

#[cfg(test)]
pub(crate) fn install_release_before_commit_hook_for_test(
    hook: ReleaseBeforeCommitHook,
) -> ReleaseBeforeCommitHookGuard {
    let serial = RELEASE_BEFORE_COMMIT_HOOK_SERIAL
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    set_release_before_commit_hook_for_test(Some(hook));
    ReleaseBeforeCommitHookGuard { _serial: serial }
}

#[cfg(test)]
fn set_release_after_accept_hook_for_test(hook: Option<ReleaseAfterAcceptHook>) {
    *RELEASE_AFTER_ACCEPT_HOOK
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = hook;
}

#[cfg(test)]
fn set_release_before_commit_hook_for_test(hook: Option<ReleaseBeforeCommitHook>) {
    *RELEASE_BEFORE_COMMIT_HOOK
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = hook;
}

#[cfg(test)]
fn run_release_after_accept_hook(lease_key: &LeaseKey) {
    let hook = RELEASE_AFTER_ACCEPT_HOOK
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if let Some(hook) = hook {
        hook(lease_key);
    }
}

#[cfg(test)]
fn run_release_before_commit_hook(lease_key: &LeaseKey) {
    let hook = RELEASE_BEFORE_COMMIT_HOOK
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if let Some(hook) = hook {
        hook(lease_key);
    }
}

#[derive(Default)]
struct AuthLeaseRegistry {
    authorities: HashMap<LeaseKey, auth_dsl::AuthMachineAuthority>,
}

impl std::fmt::Debug for RuntimeAuthLeaseHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let guard = self
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f.debug_struct("RuntimeAuthLeaseHandle")
            .field("leases", &guard.authorities.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl RuntimeAuthLeaseHandle {
    pub fn new() -> Self {
        Self {
            machines: Arc::new(Mutex::new(AuthLeaseRegistry::default())),
            _execution_custody: None,
            #[cfg(not(target_arch = "wasm32"))]
            release_observers: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub(crate) fn with_execution_custody(
        &self,
        execution_custody: Option<Arc<crate::store::RuntimeStoreExecutionClaim>>,
    ) -> Self {
        Self {
            machines: Arc::clone(&self.machines),
            _execution_custody: execution_custody,
            #[cfg(not(target_arch = "wasm32"))]
            release_observers: Arc::clone(&self.release_observers),
        }
    }

    pub(crate) fn shares_authority_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.machines, &other.machines)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn with_empty_authority<T>(
        &self,
        publish: impl FnOnce() -> T,
    ) -> Result<T, crate::traits::ControllerReadinessFailure> {
        use crate::traits::ControllerReadinessFailure;
        let registry = self.machines.try_lock().map_err(|error| match error {
            std::sync::TryLockError::WouldBlock => ControllerReadinessFailure::Busy,
            std::sync::TryLockError::Poisoned(_) => {
                ControllerReadinessFailure::AuthorityUnavailable
            }
        })?;
        if !registry.authorities.is_empty() {
            return Err(ControllerReadinessFailure::ReplacementNotEmpty);
        }
        let result = publish();
        drop(registry);
        Ok(result)
    }

    fn release_lease_inner(&self, lease_key: &LeaseKey) -> Result<(), DslTransitionError> {
        let context = "AuthLeaseHandle::release_lease";
        // Two-phase machine-owned release drain (D1).
        //
        // Phase 1 - BeginRelease: fire the machine-owned drain input to record
        // release intent and obtain the typed CancelOAuthFlowsForRelease
        // obligation carrying the in-flight membership. Only fires if a local
        // machine exists; the stale-authority case (no local machine) has an
        // empty obligation and relies entirely on the observer's durable-store
        // scan (phase 2) for cleanup.
        //
        // Phase 2 - observer collect: gather registry-payload-only ids from the
        // durable store. Merged with the machine-emitted obligation so the
        // observer's auth_lease_released prune covers both the machine-owned
        // flows and any flows admitted by a stale authority that the local
        // machine never saw.
        //
        // Release-commit ordering: observer notify (phase 3) and drain discharge
        // (phase 4) are both fallible and both precede the Release commit
        // (phase 5). An error in either aborts the release - the machine stays
        // in release_draining (or un-created in the stale case) and the caller
        // retries. No credential Release committed: its prior generated
        // usability remains authoritative after the lease guard is dropped.
        // Partial OAuth-flow cleanup is not credential revocation. Retried release re-fires BeginRelease which re-emits the
        // remaining membership (idempotent). No machine entry is synthesized in
        // the registry for the stale-authority path until Release commits.
        #[cfg(not(target_arch = "wasm32"))]
        let release_observers = self.live_release_observers();
        #[cfg(not(target_arch = "wasm32"))]
        let release_permits = release_observers
            .iter()
            .map(|observer| observer.begin_auth_lease_release(lease_key))
            .collect::<Result<Vec<_>, _>>()?;
        #[cfg(not(target_arch = "wasm32"))]
        {
            // Phase 1: BeginRelease under the machines lock.
            // Extract the machine-owned drain obligation (empty for stale authority).
            let machine_drain_obligation = {
                let mut guard = self
                    .machines
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(entry) = guard.authorities.get_mut(lease_key) {
                    let transition = auth_dsl::AuthMachineMutator::apply(
                        entry,
                        auth_dsl::AuthMachineInput::BeginRelease,
                    )
                    .map_err(|err| map_auth_machine_error(err, context))?;
                    // BeginRelease emits no EmitLifecycleEvent; use the
                    // maybe_-variant (strict variant errors on missing
                    // publication which BeginRelease legitimately omits).
                    maybe_auth_lease_transition_from_generated_publication(
                        lease_key,
                        entry,
                        &transition,
                        context,
                    )?;
                    crate::protocol_auth_release_oauth_flow_drain::extract_obligations(&transition)
                        .into_iter()
                        .next()
                } else {
                    None
                }
            };

            // Phase 2: Observer-only durable-store scan (stale-authority
            // flows the local machine never admitted). Merged with the
            // machine-emitted obligation so observers see the full prune set.
            let mut released =
                self.collect_release_observer_flows(&release_observers, lease_key)?;
            if let Some(ref obligation) = machine_drain_obligation {
                released
                    .browser_flow_ids
                    .extend(obligation.browser_flow_ids.iter().cloned());
                released
                    .device_flow_ids
                    .extend(obligation.device_flow_ids.iter().cloned());
            }
            released.dedup();

            // Phase 3: Notify observers - prune payloads from registry and
            // durable store. Fallible: abort on error, machine stays draining.
            self.notify_release_observers(&release_observers, &released)?;

            // Phase 4: Discharge machine-owned drain obligations.
            // Fire typed terminal Expire* feedback per drained flow id.
            // Each is total (Released no-op + Absent no-op exist); Err is
            // a genuine fault (machine absent/poisoned), propagated.
            if let Some(obligation) = machine_drain_obligation {
                let mut guard = self
                    .machines
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(entry) = guard.authorities.get_mut(lease_key) {
                    for flow_id in obligation.browser_flow_ids {
                        let transition = auth_dsl::AuthMachineMutator::apply(
                            entry,
                            auth_dsl::AuthMachineInput::ExpireOAuthBrowserFlow { flow_id },
                        )
                        .map_err(|err| map_auth_machine_error(err, context))?;
                        maybe_auth_lease_transition_from_generated_publication(
                            lease_key,
                            entry,
                            &transition,
                            context,
                        )?;
                    }
                    for flow_id in obligation.device_flow_ids {
                        let transition = auth_dsl::AuthMachineMutator::apply(
                            entry,
                            auth_dsl::AuthMachineInput::ExpireOAuthDeviceFlow { flow_id },
                        )
                        .map_err(|err| map_auth_machine_error(err, context))?;
                        maybe_auth_lease_transition_from_generated_publication(
                            lease_key,
                            entry,
                            &transition,
                            context,
                        )?;
                    }
                }
            }
        }
        #[cfg(test)]
        run_release_before_commit_hook(lease_key);
        // Phase 5: Commit - Release transition through generated machine
        // authority. The oauth_release_drained guard passes (count == 0 after
        // the drain discharge above). For the stale-authority path (no local
        // machine), or_insert_with creates a fresh machine whose initial
        // count is already 0. Nothing fallible follows the Release commit.
        let (from_phase, to_phase) = {
            let mut guard = self
                .machines
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let entry = guard
                .authorities
                .entry(lease_key.clone())
                .or_insert_with(auth_dsl::AuthMachineAuthority::new);
            let from_phase = map_phase(entry.state().lifecycle_phase);
            let transition =
                auth_dsl::AuthMachineMutator::apply(entry, auth_dsl::AuthMachineInput::Release)
                    .map_err(|err| map_auth_machine_error(err, context))?;
            auth_lease_transition_from_generated_publication(
                lease_key,
                entry,
                &transition,
                context,
            )?;
            let to_phase = map_phase(entry.state().lifecycle_phase);
            (from_phase, to_phase)
        };
        #[cfg(not(target_arch = "wasm32"))]
        drop(release_permits);
        #[cfg(not(target_arch = "wasm32"))]
        drop(release_observers);
        emit_audit(lease_key, "release_lease", from_phase, to_phase);
        #[cfg(test)]
        run_release_after_accept_hook(lease_key);
        Ok(())
    }

    /// Alias for [`Self::new`]; kept for parity with other runtime
    /// handles that distinguish session-owned vs. ephemeral
    /// constructors. AuthMachine instances are always ephemeral from
    /// the registry's perspective — the registry itself is owned by
    /// the session bindings.
    pub fn ephemeral() -> Self {
        Self::new()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn add_release_observer(&self, observer: Weak<dyn AuthLeaseReleaseObserver>) {
        self.release_observers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(observer);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn live_release_observers(&self) -> Vec<Arc<dyn AuthLeaseReleaseObserver>> {
        {
            let mut guard = self
                .release_observers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut observers = Vec::new();
            guard.retain(|observer| match observer.upgrade() {
                Some(observer) => {
                    observers.push(observer);
                    true
                }
                None => false,
            });
            observers
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn collect_release_observer_flows(
        &self,
        observers: &[Arc<dyn AuthLeaseReleaseObserver>],
        lease_key: &LeaseKey,
    ) -> Result<ReleasedOAuthFlows, DslTransitionError> {
        let mut released = ReleasedOAuthFlows::empty(lease_key.clone());
        for observer in observers {
            let mut observed = observer.oauth_flows_for_release(lease_key)?;
            released
                .browser_flow_ids
                .append(&mut observed.browser_flow_ids);
            released
                .device_flow_ids
                .append(&mut observed.device_flow_ids);
        }
        released.dedup();
        Ok(released)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn notify_release_observers(
        &self,
        observers: &[Arc<dyn AuthLeaseReleaseObserver>],
        released: &ReleasedOAuthFlows,
    ) -> Result<(), DslTransitionError> {
        for observer in observers {
            observer.auth_lease_released(released)?;
        }
        Ok(())
    }

    fn apply(
        &self,
        lease_key: &LeaseKey,
        input: auth_dsl::AuthMachineInput,
        context: &'static str,
        create_if_missing: bool,
    ) -> Result<AuthLeaseTransition, DslTransitionError> {
        let action = Self::audit_action_for(&input);
        let freshness_observation = matches!(
            &input,
            auth_dsl::AuthMachineInput::ObserveCredentialFreshness { .. }
        );
        let mut guard = self
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !create_if_missing && !guard.authorities.contains_key(lease_key) {
            return Err(DslTransitionError::no_matching(
                context,
                format!("no auth lease registered for lease_key `{lease_key}`"),
            ));
        }
        let (from_phase, to_phase, auth_transition, changed_observation) = {
            let entry = if create_if_missing {
                guard
                    .authorities
                    .entry(lease_key.clone())
                    .or_insert_with(auth_dsl::AuthMachineAuthority::new)
            } else {
                match guard.authorities.get_mut(lease_key) {
                    Some(m) => m,
                    None => {
                        return Err(DslTransitionError::no_matching(
                            context,
                            format!("no auth lease registered for lease_key `{lease_key}`"),
                        ));
                    }
                }
            };
            let from_phase = map_phase(entry.state().lifecycle_phase);
            let freshness_before = freshness_observation.then(|| {
                let state = entry.state();
                (
                    state.lifecycle_phase,
                    state.expires_at,
                    state.last_refresh,
                    state.refresh_attempt,
                    state.credential_present,
                    state.credential_generation,
                    state.credential_published_at_millis,
                )
            });
            let transition = auth_dsl::AuthMachineMutator::apply(entry, input)
                .map_err(|err| map_auth_machine_error(err, context))?;
            let auth_transition = auth_lease_transition_from_generated_publication(
                lease_key,
                entry,
                &transition,
                context,
            )?;
            let to_phase = map_phase(entry.state().lifecycle_phase);
            let changed_observation = freshness_before.is_none_or(|before| {
                let state = entry.state();
                before
                    != (
                        state.lifecycle_phase,
                        state.expires_at,
                        state.last_refresh,
                        state.refresh_attempt,
                        state.credential_present,
                        state.credential_generation,
                        state.credential_published_at_millis,
                    )
            });
            (from_phase, to_phase, auth_transition, changed_observation)
        };
        if changed_observation {
            emit_audit(lease_key, action, from_phase, to_phase);
        }
        Ok(auth_transition)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn oauth_global_outstanding_flow_count(registry: &AuthLeaseRegistry) -> u64 {
        registry
            .authorities
            .values()
            .map(|authority| authority.state().oauth_outstanding_flow_count)
            .fold(0u64, u64::saturating_add)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn attach_oauth_global_observation(
        input: auth_dsl::AuthMachineInput,
        observed_global_outstanding_flows: u64,
    ) -> auth_dsl::AuthMachineInput {
        match input {
            auth_dsl::AuthMachineInput::AdmitOAuthBrowserFlow {
                flow_id,
                provider,
                redirect_uri,
                expires_at_millis,
                max_outstanding_flows,
                ..
            } => auth_dsl::AuthMachineInput::AdmitOAuthBrowserFlow {
                flow_id,
                provider,
                redirect_uri,
                expires_at_millis,
                max_outstanding_flows,
                observed_global_outstanding_flows,
            },
            auth_dsl::AuthMachineInput::AdmitOAuthDeviceFlow {
                flow_id,
                provider,
                expires_at_millis,
                max_outstanding_flows,
                ..
            } => auth_dsl::AuthMachineInput::AdmitOAuthDeviceFlow {
                flow_id,
                provider,
                expires_at_millis,
                max_outstanding_flows,
                observed_global_outstanding_flows,
            },
            other => other,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn apply_oauth_input(
        &self,
        target: &AuthCredentialIdentity,
        input: auth_dsl::AuthMachineInput,
        context: &'static str,
        create_if_missing: bool,
    ) -> Result<(), DslTransitionError> {
        let lease_key = LeaseKey::from_credential_identity(target);
        let mut guard = self
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let input = Self::attach_oauth_global_observation(
            input,
            Self::oauth_global_outstanding_flow_count(&guard),
        );
        let action = Self::audit_action_for(&input);
        if create_if_missing && !guard.authorities.contains_key(&lease_key) {
            let mut authority = auth_dsl::AuthMachineAuthority::new();
            let transition = auth_dsl::AuthMachineMutator::apply(
                &mut authority,
                auth_dsl::AuthMachineInput::MarkReauthRequired,
            )
            .map_err(|err| map_auth_machine_error(err, context))?;
            auth_lease_transition_from_generated_publication(
                &lease_key,
                &authority,
                &transition,
                context,
            )?;
            guard.authorities.insert(lease_key.clone(), authority);
        }
        let (from_phase, to_phase) = {
            let entry = match guard.authorities.get_mut(&lease_key) {
                Some(m) => m,
                None => {
                    return Err(DslTransitionError::no_matching(
                        context,
                        format!("no auth machine registered for lease_key `{lease_key}`"),
                    ));
                }
            };
            let from_phase = map_phase(entry.state().lifecycle_phase);
            let transition = auth_dsl::AuthMachineMutator::apply(entry, input)
                .map_err(|err| map_auth_machine_error(err, context))?;
            maybe_auth_lease_transition_from_generated_publication(
                &lease_key,
                entry,
                &transition,
                context,
            )?;
            let to_phase = map_phase(entry.state().lifecycle_phase);
            (from_phase, to_phase)
        };
        emit_audit(&lease_key, action, from_phase, to_phase);
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn confirm_oauth_durable_admission(
        &self,
        target: &AuthCredentialIdentity,
        observed_global_outstanding_flows: u64,
        max_outstanding_flows: u64,
        context: &'static str,
    ) -> Result<(), DslTransitionError> {
        let lease_key = LeaseKey::from_credential_identity(target);
        let input = auth_dsl::AuthMachineInput::ConfirmOAuthDurableAdmission {
            observed_global_outstanding_flows,
            max_outstanding_flows,
        };
        let mut guard = self
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (from_phase, to_phase) = {
            let entry = match guard.authorities.get_mut(&lease_key) {
                Some(m) => m,
                None => {
                    return Err(DslTransitionError::no_matching(
                        context,
                        format!("no auth machine registered for lease_key `{lease_key}`"),
                    ));
                }
            };
            let from_phase = map_phase(entry.state().lifecycle_phase);
            let transition = auth_dsl::AuthMachineMutator::apply(entry, input)
                .map_err(|err| map_auth_machine_error(err, context))?;
            maybe_auth_lease_transition_from_generated_publication(
                &lease_key,
                entry,
                &transition,
                context,
            )?;
            let to_phase = map_phase(entry.state().lifecycle_phase);
            (from_phase, to_phase)
        };
        emit_audit(
            &lease_key,
            "confirm_oauth_durable_admission",
            from_phase,
            to_phase,
        );
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn has_oauth_browser_flow(
        &self,
        target: &AuthCredentialIdentity,
        flow_id: &str,
    ) -> bool {
        let lease_key = LeaseKey::from_credential_identity(target);
        self.machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .authorities
            .get(&lease_key)
            .is_some_and(|authority| authority.state().oauth_browser_flow_ids.contains(flow_id))
    }

    /// Every browser flow the AuthMachine holds for `target`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn oauth_browser_flow_ids(&self, target: &AuthCredentialIdentity) -> Vec<String> {
        let lease_key = LeaseKey::from_credential_identity(target);
        self.machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .authorities
            .get(&lease_key)
            .map(|authority| {
                authority
                    .state()
                    .oauth_browser_flow_ids
                    .iter()
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Whether the AuthMachine holds browser flow `flow_id` for `target`
    /// admitted under `provider` (its binding key) with a redirect other
    /// than `redirect_uri`: a completion its redirect guard refuses once
    /// its provider guard has passed.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn oauth_browser_flow_admits_other_redirect(
        &self,
        target: &AuthCredentialIdentity,
        flow_id: &str,
        provider: &str,
        redirect_uri: &str,
    ) -> bool {
        let lease_key = LeaseKey::from_credential_identity(target);
        self.machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .authorities
            .get(&lease_key)
            .is_some_and(|authority| {
                let state = authority.state();
                state
                    .oauth_browser_flow_providers
                    .get(flow_id)
                    .is_some_and(|admitted| admitted == provider)
                    && state
                        .oauth_browser_flow_redirect_uris
                        .get(flow_id)
                        .is_some_and(|admitted| admitted != redirect_uri)
            })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn has_oauth_device_flow(
        &self,
        target: &AuthCredentialIdentity,
        flow_id: &str,
    ) -> bool {
        let lease_key = LeaseKey::from_credential_identity(target);
        self.machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .authorities
            .get(&lease_key)
            .is_some_and(|authority| authority.state().oauth_device_flow_ids.contains(flow_id))
    }

    #[cfg(test)]
    pub(crate) fn has_oauth_browser_flow_for_test(
        &self,
        target: &AuthCredentialIdentity,
        flow_id: &str,
    ) -> bool {
        self.has_oauth_browser_flow(target, flow_id)
    }

    #[cfg(test)]
    pub(crate) fn has_oauth_device_flow_for_test(
        &self,
        target: &AuthCredentialIdentity,
        flow_id: &str,
    ) -> bool {
        self.has_oauth_device_flow(target, flow_id)
    }

    fn audit_action_for(input: &auth_dsl::AuthMachineInput) -> &'static str {
        match input {
            auth_dsl::AuthMachineInput::Acquire { .. } => "acquire_lease",
            auth_dsl::AuthMachineInput::MarkExpiring => "mark_expiring",
            auth_dsl::AuthMachineInput::ObserveCredentialFreshness { .. } => {
                "observe_credential_freshness"
            }
            auth_dsl::AuthMachineInput::BeginRefresh => "begin_refresh",
            auth_dsl::AuthMachineInput::CompleteRefresh { .. } => "complete_refresh",
            auth_dsl::AuthMachineInput::RefreshFailed { .. } => "refresh_failed",
            auth_dsl::AuthMachineInput::MarkReauthRequired => "mark_reauth_required",
            auth_dsl::AuthMachineInput::ClearCredentialLifecycle => "clear_credential_lifecycle",
            auth_dsl::AuthMachineInput::ReleaseCredentialLifecycle => {
                "release_credential_lifecycle"
            }
            auth_dsl::AuthMachineInput::BeginRelease => "begin_release_lease",
            auth_dsl::AuthMachineInput::Release => "release_lease",
            auth_dsl::AuthMachineInput::RestoreAuthoritySnapshot { .. } => {
                "restore_authority_snapshot"
            }
            auth_dsl::AuthMachineInput::RestoreCredentialLifecycleSnapshot { .. } => {
                "restore_credential_lifecycle_snapshot"
            }
            auth_dsl::AuthMachineInput::RestoreOAuthBrowserFlow { .. } => {
                "restore_oauth_browser_flow"
            }
            auth_dsl::AuthMachineInput::RestoreOAuthDeviceFlow { .. } => {
                "restore_oauth_device_flow"
            }
            auth_dsl::AuthMachineInput::RestoreOAuthDevicePoll { .. } => {
                "restore_oauth_device_poll"
            }
            auth_dsl::AuthMachineInput::AdmitOAuthBrowserFlow { .. } => "admit_oauth_browser_flow",
            auth_dsl::AuthMachineInput::VerifyOAuthBrowserFlow { .. } => {
                "verify_oauth_browser_flow"
            }
            auth_dsl::AuthMachineInput::ConsumeOAuthBrowserFlow { .. } => {
                "consume_oauth_browser_flow"
            }
            auth_dsl::AuthMachineInput::ExpireOAuthBrowserFlow { .. } => {
                "expire_oauth_browser_flow"
            }
            auth_dsl::AuthMachineInput::AdmitOAuthDeviceFlow { .. } => "admit_oauth_device_flow",
            auth_dsl::AuthMachineInput::ConfirmOAuthDurableAdmission { .. } => {
                "confirm_oauth_durable_admission"
            }
            auth_dsl::AuthMachineInput::VerifyOAuthDeviceFlow { .. } => "verify_oauth_device_flow",
            auth_dsl::AuthMachineInput::BeginOAuthDevicePoll { .. } => "begin_oauth_device_poll",
            auth_dsl::AuthMachineInput::FinishOAuthDevicePoll { .. } => "finish_oauth_device_poll",
            auth_dsl::AuthMachineInput::ConsumeOAuthDeviceFlow { .. } => {
                "consume_oauth_device_flow"
            }
            auth_dsl::AuthMachineInput::ExpireOAuthDeviceFlow { .. } => "expire_oauth_device_flow",
            auth_dsl::AuthMachineInput::ResolveRefreshFailureDisposition { .. } => {
                "resolve_refresh_failure_disposition"
            }
            auth_dsl::AuthMachineInput::ResolveCredentialUseAdmission { .. } => {
                "resolve_credential_use_admission"
            }
            auth_dsl::AuthMachineInput::ResolveOAuthLoginCredentialDisposition { .. } => {
                "resolve_oauth_login_credential_disposition"
            }
            auth_dsl::AuthMachineInput::ResolveSourceCredentialPublication { .. } => {
                "resolve_source_credential_publication"
            }
            auth_dsl::AuthMachineInput::ResolveStoredPublicationAdoption { .. } => {
                "resolve_stored_publication_adoption"
            }
            auth_dsl::AuthMachineInput::ResolveFallbackResumeAdmission => {
                "resolve_fallback_resume_admission"
            }
            auth_dsl::AuthMachineInput::MarkPublicationRefused { .. } => "mark_publication_refused",
        }
    }
}

/// Exhaustive 1-to-1 projection of the AuthMachine DSL's typed lifecycle
/// phase into the cross-crate [`AuthLeasePhase`] contract. Compiler enforces
/// completeness.
fn map_phase(phase: auth_dsl::AuthLifecyclePhase) -> AuthLeasePhase {
    match phase {
        auth_dsl::AuthLifecyclePhase::Valid => AuthLeasePhase::Valid,
        auth_dsl::AuthLifecyclePhase::Expiring => AuthLeasePhase::Expiring,
        auth_dsl::AuthLifecyclePhase::Expired => AuthLeasePhase::Expired,
        auth_dsl::AuthLifecyclePhase::Refreshing => AuthLeasePhase::Refreshing,
        auth_dsl::AuthLifecyclePhase::ReauthRequired => AuthLeasePhase::ReauthRequired,
        auth_dsl::AuthLifecyclePhase::Released => AuthLeasePhase::Released,
    }
}

fn credential_use_intent_to_dsl(
    intent: meerkat_core::handles::CredentialUseIntent,
) -> auth_dsl::CredentialUseIntent {
    match intent {
        meerkat_core::handles::CredentialUseIntent::UseCredential => {
            auth_dsl::CredentialUseIntent::UseCredential
        }
        meerkat_core::handles::CredentialUseIntent::HoldAuthority => {
            auth_dsl::CredentialUseIntent::HoldAuthority
        }
        meerkat_core::handles::CredentialUseIntent::BeginRefresh => {
            auth_dsl::CredentialUseIntent::BeginRefresh
        }
    }
}

fn credential_use_disposition_from_dsl(
    disposition: auth_dsl::CredentialUseDisposition,
) -> meerkat_core::handles::CredentialUseDisposition {
    match disposition {
        auth_dsl::CredentialUseDisposition::Authorized => {
            meerkat_core::handles::CredentialUseDisposition::Authorized
        }
        auth_dsl::CredentialUseDisposition::RefreshRequired => {
            meerkat_core::handles::CredentialUseDisposition::RefreshRequired
        }
        auth_dsl::CredentialUseDisposition::RefreshDisallowed => {
            meerkat_core::handles::CredentialUseDisposition::RefreshDisallowed
        }
        auth_dsl::CredentialUseDisposition::ReauthRequired => {
            meerkat_core::handles::CredentialUseDisposition::ReauthRequired
        }
        auth_dsl::CredentialUseDisposition::LeaseAbsent => {
            meerkat_core::handles::CredentialUseDisposition::LeaseAbsent
        }
        auth_dsl::CredentialUseDisposition::AlreadyRefreshing => {
            meerkat_core::handles::CredentialUseDisposition::AlreadyRefreshing
        }
    }
}

fn refresh_failure_disposition_to_dsl(
    disposition: RefreshFailureDisposition,
) -> auth_dsl::RefreshFailureDisposition {
    match disposition {
        RefreshFailureDisposition::Transient => auth_dsl::RefreshFailureDisposition::Transient,
        RefreshFailureDisposition::ReauthRequired => {
            auth_dsl::RefreshFailureDisposition::ReauthRequired
        }
    }
}

fn refresh_failure_disposition_from_dsl(
    disposition: auth_dsl::RefreshFailureDisposition,
) -> RefreshFailureDisposition {
    match disposition {
        auth_dsl::RefreshFailureDisposition::Transient => RefreshFailureDisposition::Transient,
        auth_dsl::RefreshFailureDisposition::ReauthRequired => {
            RefreshFailureDisposition::ReauthRequired
        }
    }
}

fn restore_phase(phase: AuthLeasePhase) -> auth_dsl::AuthLifecyclePhase {
    match phase {
        AuthLeasePhase::Valid => auth_dsl::AuthLifecyclePhase::Valid,
        AuthLeasePhase::Expiring => auth_dsl::AuthLifecyclePhase::Expiring,
        AuthLeasePhase::Expired => auth_dsl::AuthLifecyclePhase::Expired,
        AuthLeasePhase::Refreshing => auth_dsl::AuthLifecyclePhase::Refreshing,
        AuthLeasePhase::ReauthRequired => auth_dsl::AuthLifecyclePhase::ReauthRequired,
        AuthLeasePhase::Released => auth_dsl::AuthLifecyclePhase::Released,
    }
}

impl Default for RuntimeAuthLeaseHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl AuthLeaseHandle for RuntimeAuthLeaseHandle {
    fn acquire_lease(
        &self,
        lease_key: &LeaseKey,
        expires_at: u64,
    ) -> Result<AuthLeaseTransition, DslTransitionError> {
        let expires_at_ts = if expires_at == u64::MAX {
            None
        } else {
            Some(expires_at)
        };
        self.apply(
            lease_key,
            auth_dsl::AuthMachineInput::Acquire {
                expires_at_ts,
                credential_published_at_millis: current_time_millis(),
                // A login, store or refresh writer names no credential value;
                // only `publish_source_credential` does.
                credential_material_fingerprint: None,
            },
            "AuthLeaseHandle::acquire_lease",
            true,
        )
    }

    fn acquire_lease_for_credential_publication(
        &self,
        lease_key: &LeaseKey,
        expires_at: u64,
    ) -> Result<AuthLeaseTransition, DslTransitionError> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            fn under_observers(
                observers: &[Arc<dyn AuthLeaseReleaseObserver>],
                key: &LeaseKey,
                operation: &mut dyn FnMut() -> Result<AuthLeaseTransition, DslTransitionError>,
            ) -> Result<AuthLeaseTransition, DslTransitionError> {
                match observers.split_first() {
                    Some((observer, remaining)) => observer
                        .with_auth_lease_replacement(key, &mut || {
                            under_observers(remaining, key, operation)
                        }),
                    None => operation(),
                }
            }
            let mut acquire = || self.acquire_lease(lease_key, expires_at);
            under_observers(&self.live_release_observers(), lease_key, &mut acquire)
        }
        #[cfg(target_arch = "wasm32")]
        self.acquire_lease(lease_key, expires_at)
    }

    fn mark_expiring(&self, lease_key: &LeaseKey) -> Result<(), DslTransitionError> {
        self.apply(
            lease_key,
            auth_dsl::AuthMachineInput::MarkExpiring,
            "AuthLeaseHandle::mark_expiring",
            false,
        )
        .map(|_| ())
    }

    fn observe_credential_freshness(
        &self,
        lease_key: &LeaseKey,
        now: u64,
        refresh_window_secs: u64,
    ) -> Result<(), DslTransitionError> {
        #[allow(clippy::unwrap_used)]
        if !self
            .machines
            .lock()
            .unwrap()
            .authorities
            .contains_key(lease_key)
        {
            return Ok(());
        }
        self.apply(
            lease_key,
            auth_dsl::AuthMachineInput::ObserveCredentialFreshness {
                now_ts: now,
                refresh_window_secs,
            },
            "AuthLeaseHandle::observe_credential_freshness",
            false,
        )
        .map(|_| ())
    }

    fn begin_refresh(&self, lease_key: &LeaseKey) -> Result<(), DslTransitionError> {
        self.apply(
            lease_key,
            auth_dsl::AuthMachineInput::BeginRefresh,
            "AuthLeaseHandle::begin_refresh",
            false,
        )
        .map(|_| ())
    }

    fn complete_refresh(
        &self,
        lease_key: &LeaseKey,
        new_expires_at: u64,
        now: u64,
    ) -> Result<AuthLeaseTransition, DslTransitionError> {
        let new_expires_at = if new_expires_at == u64::MAX {
            None
        } else {
            Some(new_expires_at)
        };
        self.apply(
            lease_key,
            auth_dsl::AuthMachineInput::CompleteRefresh {
                new_expires_at,
                now_ts: now,
                credential_published_at_millis: current_time_millis(),
            },
            "AuthLeaseHandle::complete_refresh",
            false,
        )
    }

    fn refresh_failed(
        &self,
        lease_key: &LeaseKey,
        observation: RefreshFailureObservation,
    ) -> Result<AuthLeaseTransition, DslTransitionError> {
        let disposition = self.resolve_refresh_failure_disposition(lease_key, observation)?;
        let input = auth_dsl::AuthMachineInput::RefreshFailed {
            disposition: refresh_failure_disposition_to_dsl(disposition),
        };
        self.apply(lease_key, input, "AuthLeaseHandle::refresh_failed", false)
    }

    fn mark_reauth_required(&self, lease_key: &LeaseKey) -> Result<(), DslTransitionError> {
        self.apply(
            lease_key,
            auth_dsl::AuthMachineInput::MarkReauthRequired,
            "AuthLeaseHandle::mark_reauth_required",
            false,
        )
        .map(|_| ())
    }

    fn release_lease(&self, lease_key: &LeaseKey) -> Result<(), DslTransitionError> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let guard = meerkat_core::try_acquire_auth_login_lifecycle_guard(lease_key)
                .ok_or_else(|| {
                    DslTransitionError::no_matching(
                        "AuthLeaseHandle::release_lease::Busy",
                        "credential lifecycle owner is busy",
                    )
                })?;
            self.release_lease_with_guard(lease_key, &guard)
        }
        #[cfg(target_arch = "wasm32")]
        self.release_lease_inner(lease_key)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn release_lease_with_guard(
        &self,
        lease_key: &LeaseKey,
        guard: &meerkat_core::auth::AuthLoginLifecycleGuard,
    ) -> Result<(), DslTransitionError> {
        if guard.lease_key() != lease_key {
            return Err(DslTransitionError::no_matching(
                "AuthLeaseHandle::release_lease_with_guard::LeaseMismatch",
                "credential lifecycle guard belongs to another lease",
            ));
        }
        self.release_lease_inner(lease_key)
    }

    fn release_credential_lifecycle(&self, lease_key: &LeaseKey) -> Result<(), DslTransitionError> {
        let context = "AuthLeaseHandle::release_credential_lifecycle";
        let mut guard = self
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (input, from_phase, to_phase) = {
            let entry = guard
                .authorities
                .entry(lease_key.clone())
                .or_insert_with(auth_dsl::AuthMachineAuthority::new);
            let input = auth_dsl::AuthMachineInput::ReleaseCredentialLifecycle;
            let from_phase = map_phase(entry.state().lifecycle_phase);
            let transition = auth_dsl::AuthMachineMutator::apply(entry, input.clone())
                .map_err(|err| map_auth_machine_error(err, context))?;
            auth_lease_transition_from_generated_publication(
                lease_key,
                entry,
                &transition,
                context,
            )?;
            let to_phase = map_phase(entry.state().lifecycle_phase);
            (input, from_phase, to_phase)
        };
        emit_audit(
            lease_key,
            Self::audit_action_for(&input),
            from_phase,
            to_phase,
        );
        Ok(())
    }

    fn restore_auth_lifecycle_snapshot(
        &self,
        captured: &AuthLeaseRestoreSnapshot,
    ) -> Result<Option<AuthLeaseTransition>, DslTransitionError> {
        if captured.captured_by_type_id() != std::any::TypeId::of::<RuntimeAuthLeaseHandle>()
            || captured.captured_by_instance_id() != self.auth_lifecycle_restore_instance_id()
        {
            return Err(DslTransitionError::no_matching(
                "AuthLeaseHandle::restore_auth_lifecycle_snapshot",
                "auth lifecycle restore snapshot was not captured from this RuntimeAuthLeaseHandle",
            ));
        }
        let lease_key = captured.lease_key();
        let snapshot = captured.snapshot();
        let mut guard = self
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let from_phase = guard
            .authorities
            .get(lease_key)
            .map(|authority| map_phase(authority.state().lifecycle_phase))
            .unwrap_or(AuthLeasePhase::Released);
        let (to_phase, auth_transition) = apply_restore_input_to_registry(
            &mut guard,
            lease_key,
            restore_credential_lifecycle_snapshot_input(
                snapshot.phase.map(restore_phase),
                snapshot.expires_at,
                None,
                0,
                snapshot.credential_present,
                snapshot.generation,
                snapshot.credential_published_at_millis,
                false,
                snapshot.adopted_marker_generation,
                snapshot.released_publication_at_millis,
            ),
            "AuthLeaseHandle::restore_auth_lifecycle_snapshot",
        )?;
        emit_audit(
            lease_key,
            "restore_auth_lifecycle_snapshot",
            from_phase,
            to_phase,
        );
        if snapshot.credential_present
            && snapshot.phase.is_some()
            && snapshot.phase != Some(AuthLeasePhase::Released)
        {
            Ok(Some(auth_transition))
        } else {
            Ok(None)
        }
    }

    fn auth_lifecycle_restore_instance_id(&self) -> usize {
        Arc::as_ptr(&self.machines) as usize
    }

    fn restore_published_credential_lifecycle(
        &self,
        lease_key: &LeaseKey,
        publication: &AuthLeaseDurableRestorePublication,
    ) -> Result<AuthLeaseTransition, DslTransitionError> {
        let context = "AuthLeaseHandle::restore_published_credential_lifecycle";
        let lease_token_key = lease_key.to_token_key();
        if publication.token_key() != &lease_token_key {
            return Err(DslTransitionError::no_matching(
                context,
                "durable auth lifecycle marker identity does not match restore lease key",
            ));
        }
        let mut guard = self
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let from_phase = guard
            .authorities
            .get(lease_key)
            .map(|authority| map_phase(authority.state().lifecycle_phase))
            .unwrap_or(AuthLeasePhase::Released);
        let (to_phase, auth_transition) = apply_restore_input_to_registry(
            &mut guard,
            lease_key,
            restore_input_from_lifecycle(
                restore_phase_to_dsl(publication.phase()),
                (publication.expires_at() != u64::MAX).then_some(publication.expires_at()),
                None,
                0,
                publication.phase() != AuthLeasePhase::Released,
                publication.generation(),
                Some(publication.credential_published_at_millis()),
            ),
            context,
        )?;
        emit_audit(
            lease_key,
            "restore_published_credential_lifecycle",
            from_phase,
            to_phase,
        );
        Ok(auth_transition)
    }

    fn resolve_refresh_failure_disposition(
        &self,
        lease_key: &LeaseKey,
        observation: RefreshFailureObservation,
    ) -> Result<RefreshFailureDisposition, DslTransitionError> {
        const CONTEXT: &str = "AuthLeaseHandle::resolve_refresh_failure_disposition";
        let guard = self
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let authority = guard.authorities.get(lease_key).ok_or_else(|| {
            DslTransitionError::no_matching(
                CONTEXT,
                format!("no AuthMachine authority exists for `{lease_key}`"),
            )
        })?;
        // Read-only classification: apply to recovered authority so neither
        // lifecycle state nor the registry changes before durable cleanup.
        let mut transient =
            auth_dsl::AuthMachineAuthority::recover_from_state(authority.state().clone())
                .map_err(|err| map_auth_machine_error(err, CONTEXT))?;
        let transition = auth_dsl::AuthMachineMutator::apply(
            &mut transient,
            auth_dsl::AuthMachineInput::ResolveRefreshFailureDisposition {
                http_status: observation.http_status,
                oauth_error_code: observation.oauth_error_code,
                local_credential_unusable: observation.local_credential_unusable,
            },
        )
        .map_err(|err| map_auth_machine_error(err, CONTEXT))?;

        let mut resolved = None;
        for effect in transition.effects() {
            if let auth_dsl::AuthMachineEffect::RefreshFailureDispositionResolved { disposition } =
                effect
                && resolved.replace(*disposition).is_some()
            {
                return Err(DslTransitionError::no_matching(
                    CONTEXT,
                    format!(
                        "AuthMachine emitted multiple refresh-failure dispositions for `{lease_key}`"
                    ),
                ));
            }
        }

        resolved
            .map(refresh_failure_disposition_from_dsl)
            .ok_or_else(|| {
                DslTransitionError::no_matching(
                    CONTEXT,
                    format!("AuthMachine emitted no refresh-failure disposition for `{lease_key}`"),
                )
            })
    }

    fn resolve_credential_use_admission(
        &self,
        lease_key: &LeaseKey,
        intent: meerkat_core::handles::CredentialUseIntent,
    ) -> Result<meerkat_core::handles::CredentialUseDisposition, DslTransitionError> {
        const CONTEXT: &str = "AuthLeaseHandle::resolve_credential_use_admission";
        let guard = self
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // No registered lease for this binding mirrors the resolver's prior
        // credential-filtered `None` phase: the lease is absent.
        let Some(authority) = guard.authorities.get(lease_key) else {
            return Ok(meerkat_core::handles::CredentialUseDisposition::LeaseAbsent);
        };
        // Read-only classification: recover a transient authority over the live
        // state so the registry is never mutated and no lifecycle audit fires.
        let mut transient =
            auth_dsl::AuthMachineAuthority::recover_from_state(authority.state().clone())
                .map_err(|err| map_auth_machine_error(err, CONTEXT))?;
        let transition = auth_dsl::AuthMachineMutator::apply(
            &mut transient,
            auth_dsl::AuthMachineInput::ResolveCredentialUseAdmission {
                intent: credential_use_intent_to_dsl(intent),
            },
        )
        .map_err(|err| map_auth_machine_error(err, CONTEXT))?;

        let mut resolved = None;
        for effect in transition.effects() {
            if let auth_dsl::AuthMachineEffect::CredentialUseAdmissionResolved { disposition } =
                effect
                && resolved.replace(*disposition).is_some()
            {
                return Err(DslTransitionError::no_matching(
                    CONTEXT,
                    format!(
                        "AuthMachine emitted multiple credential-use dispositions for `{lease_key}`"
                    ),
                ));
            }
        }

        resolved
            .map(credential_use_disposition_from_dsl)
            .ok_or_else(|| {
                DslTransitionError::no_matching(
                    CONTEXT,
                    format!("AuthMachine emitted no credential-use disposition for `{lease_key}`"),
                )
            })
    }

    fn resolve_stored_publication_adoption(
        &self,
        lease_key: &LeaseKey,
        stored_published_at_millis: u64,
    ) -> Result<meerkat_core::handles::StoredPublicationAdoption, DslTransitionError> {
        const CONTEXT: &str = "AuthLeaseHandle::resolve_stored_publication_adoption";
        let guard = self
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        classify_stored_publication(&guard, lease_key, stored_published_at_millis, CONTEXT)
    }

    fn take_stored_publication(
        &self,
        lease_key: &LeaseKey,
        publication: &AuthLeaseDurableRestorePublication,
    ) -> Result<meerkat_core::handles::StoredPublicationAdoption, DslTransitionError> {
        const CONTEXT: &str = "AuthLeaseHandle::take_stored_publication";
        if publication.token_key() != &lease_key.to_token_key() {
            return Err(DslTransitionError::no_matching(
                CONTEXT,
                "durable auth lifecycle marker identity does not match the lease key",
            ));
        }
        let mut guard = self
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // The verdict on the record's publication time and the restore it
        // asks for run under this one registry lock: the lease cannot change
        // between them, and the record restored is the record classified.
        let verdict = classify_stored_publication(
            &guard,
            lease_key,
            publication.credential_published_at_millis(),
            CONTEXT,
        )?;
        if verdict != meerkat_core::handles::StoredPublicationAdoption::Take {
            return Ok(verdict);
        }
        let from_phase = guard
            .authorities
            .get(lease_key)
            .map(|authority| map_phase(authority.state().lifecycle_phase))
            .unwrap_or(AuthLeasePhase::Released);
        let (to_phase, _) = apply_restore_input_to_registry(
            &mut guard,
            lease_key,
            restore_input_from_lifecycle(
                restore_phase_to_dsl(publication.phase()),
                (publication.expires_at() != u64::MAX).then_some(publication.expires_at()),
                None,
                0,
                publication.phase() != AuthLeasePhase::Released,
                publication.generation(),
                Some(publication.credential_published_at_millis()),
            ),
            CONTEXT,
        )?;
        drop(guard);
        emit_audit(lease_key, "take_stored_publication", from_phase, to_phase);
        Ok(verdict)
    }

    fn resolve_fallback_resume_admission(
        &self,
        lease_key: &LeaseKey,
    ) -> Result<meerkat_core::handles::FallbackResumeAdmission, DslTransitionError> {
        use meerkat_core::handles::FallbackResumeAdmission as Admission;

        const CONTEXT: &str = "AuthLeaseHandle::resolve_fallback_resume_admission";
        let guard = self
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A lease the registry never held holds no credential.
        let Some(authority) = guard.authorities.get(lease_key) else {
            return Ok(Admission::HoldNoCredential);
        };
        // Read-only classification: recover a transient authority over the live
        // state so the registry is never mutated and no lifecycle audit fires.
        let mut transient =
            auth_dsl::AuthMachineAuthority::recover_from_state(authority.state().clone())
                .map_err(|err| map_auth_machine_error(err, CONTEXT))?;
        let transition = auth_dsl::AuthMachineMutator::apply(
            &mut transient,
            auth_dsl::AuthMachineInput::ResolveFallbackResumeAdmission,
        )
        .map_err(|err| map_auth_machine_error(err, CONTEXT))?;

        let mut resolved = None;
        for effect in transition.effects() {
            if let auth_dsl::AuthMachineEffect::FallbackResumeAdmissionResolved { disposition } =
                effect
                && resolved.replace(*disposition).is_some()
            {
                return Err(DslTransitionError::no_matching(
                    CONTEXT,
                    format!(
                        "AuthMachine emitted multiple fallback-resume verdicts for `{lease_key}`"
                    ),
                ));
            }
        }

        match resolved {
            Some(auth_dsl::FallbackResumeAdmissionDisposition::Admit) => Ok(Admission::Admit),
            Some(auth_dsl::FallbackResumeAdmissionDisposition::HoldNewSignInRequired) => {
                Ok(Admission::HoldNewSignInRequired)
            }
            Some(auth_dsl::FallbackResumeAdmissionDisposition::HoldNoCredential) => {
                Ok(Admission::HoldNoCredential)
            }
            None => Err(DslTransitionError::no_matching(
                CONTEXT,
                format!("AuthMachine emitted no fallback-resume verdict for `{lease_key}`"),
            )),
        }
    }

    fn resolve_oauth_login_credential_disposition(
        &self,
        lease_key: &LeaseKey,
        facts: meerkat_core::handles::OAuthLoginCredentialFacts,
    ) -> Result<meerkat_core::handles::CredentialUseDisposition, DslTransitionError> {
        const CONTEXT: &str = "AuthLeaseHandle::resolve_oauth_login_credential_disposition";
        let guard = self
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // No registered lease for this binding mirrors the resolver's prior
        // credential-filtered `None` phase: the lease is absent.
        let Some(authority) = guard.authorities.get(lease_key) else {
            return Ok(meerkat_core::handles::CredentialUseDisposition::LeaseAbsent);
        };
        // Read-only classification: recover a transient authority over the live
        // state so the registry is never mutated and no lifecycle audit fires.
        let mut transient =
            auth_dsl::AuthMachineAuthority::recover_from_state(authority.state().clone())
                .map_err(|err| map_auth_machine_error(err, CONTEXT))?;
        let transition = auth_dsl::AuthMachineMutator::apply(
            &mut transient,
            auth_dsl::AuthMachineInput::ResolveOAuthLoginCredentialDisposition {
                credential_present: facts.credential_present,
                force_refresh: facts.force_refresh,
                refresh_allowed: facts.refresh_allowed,
            },
        )
        .map_err(|err| map_auth_machine_error(err, CONTEXT))?;

        let mut resolved = None;
        for effect in transition.effects() {
            if let auth_dsl::AuthMachineEffect::CredentialUseAdmissionResolved { disposition } =
                effect
                && resolved.replace(*disposition).is_some()
            {
                return Err(DslTransitionError::no_matching(
                    CONTEXT,
                    format!(
                        "AuthMachine emitted multiple OAuth-login credential dispositions for `{lease_key}`"
                    ),
                ));
            }
        }

        resolved
            .map(credential_use_disposition_from_dsl)
            .ok_or_else(|| {
                DslTransitionError::no_matching(
                    CONTEXT,
                    format!(
                        "AuthMachine emitted no OAuth-login credential disposition for `{lease_key}`"
                    ),
                )
            })
    }

    fn publish_source_credential(
        &self,
        lease_key: &LeaseKey,
        material: &CredentialFingerprint,
        expires_at: u64,
    ) -> Result<SourceCredentialPublication, DslTransitionError> {
        const CONTEXT: &str = "AuthLeaseHandle::publish_source_credential";
        let fingerprint = material.machine_material();
        let mut guard = self
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Read-only classification on a transient authority over the live
        // state (a fresh one for a lease not yet registered). The registry
        // changes only through the Acquire the verdict asks for, under this
        // same lock, so callers sharing the lease publish one value once.
        let mut transient = match guard.authorities.get(lease_key) {
            Some(authority) => {
                auth_dsl::AuthMachineAuthority::recover_from_state(authority.state().clone())
                    .map_err(|err| map_auth_machine_error(err, CONTEXT))?
            }
            None => auth_dsl::AuthMachineAuthority::new(),
        };
        let classified = auth_dsl::AuthMachineMutator::apply(
            &mut transient,
            auth_dsl::AuthMachineInput::ResolveSourceCredentialPublication {
                credential_material_fingerprint: fingerprint.clone(),
            },
        )
        .map_err(|err| map_auth_machine_error(err, CONTEXT))?;
        let mut resolved = None;
        for effect in classified.effects() {
            if let auth_dsl::AuthMachineEffect::SourceCredentialPublicationResolved { disposition } =
                effect
                && resolved.replace(*disposition).is_some()
            {
                return Err(DslTransitionError::no_matching(
                    CONTEXT,
                    format!(
                        "AuthMachine emitted multiple source-credential publication verdicts for `{lease_key}`"
                    ),
                ));
            }
        }
        match resolved {
            Some(auth_dsl::SourceCredentialPublicationDisposition::AlreadyPublished) => {
                Ok(SourceCredentialPublication::AlreadyPublished)
            }
            Some(auth_dsl::SourceCredentialPublicationDisposition::Publish) => {
                let entry = guard
                    .authorities
                    .entry(lease_key.clone())
                    .or_insert_with(auth_dsl::AuthMachineAuthority::new);
                let from_phase = map_phase(entry.state().lifecycle_phase);
                let transition = auth_dsl::AuthMachineMutator::apply(
                    entry,
                    auth_dsl::AuthMachineInput::Acquire {
                        expires_at_ts: (expires_at != u64::MAX).then_some(expires_at),
                        credential_published_at_millis: current_time_millis(),
                        credential_material_fingerprint: Some(fingerprint),
                    },
                )
                .map_err(|err| map_auth_machine_error(err, CONTEXT))?;
                auth_lease_transition_from_generated_publication(
                    lease_key,
                    entry,
                    &transition,
                    CONTEXT,
                )?;
                let to_phase = map_phase(entry.state().lifecycle_phase);
                drop(guard);
                emit_audit(lease_key, "publish_source_credential", from_phase, to_phase);
                Ok(SourceCredentialPublication::Published)
            }
            None => Err(DslTransitionError::no_matching(
                CONTEXT,
                format!(
                    "AuthMachine emitted no source-credential publication verdict for `{lease_key}`"
                ),
            )),
        }
    }

    fn mark_publication_refused(
        &self,
        lease_key: &LeaseKey,
        credential_generation: u64,
        material: Option<&CredentialFingerprint>,
    ) -> Result<(), DslTransitionError> {
        self.apply(
            lease_key,
            auth_dsl::AuthMachineInput::MarkPublicationRefused {
                refused_credential_generation: credential_generation,
                refused_credential_material_fingerprint: material
                    .map(CredentialFingerprint::machine_material),
            },
            "AuthLeaseHandle::mark_publication_refused",
            false,
        )
        .map(|_| ())
    }

    fn snapshot(&self, lease_key: &LeaseKey) -> AuthLeaseSnapshot {
        let guard = self
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match guard.authorities.get(lease_key) {
            Some(machine) => {
                let state = machine.state();
                let phase = (state.lifecycle_phase != auth_dsl::AuthLifecyclePhase::Released)
                    .then(|| map_phase(state.lifecycle_phase));
                AuthLeaseSnapshot {
                    phase,
                    expires_at: state.expires_at,
                    credential_present: state.credential_present,
                    generation: state.credential_generation,
                    credential_published_at_millis: state
                        .credential_present
                        .then_some(state.credential_published_at_millis)
                        .flatten(),
                    adopted_marker_generation: state
                        .credential_present
                        .then_some(state.adopted_marker_generation)
                        .flatten(),
                    released_publication_at_millis: state.released_publication_at_millis,
                }
            }
            None => AuthLeaseSnapshot {
                phase: None,
                expires_at: None,
                credential_present: false,
                generation: 0,
                credential_published_at_millis: None,
                adopted_marker_generation: None,
                released_publication_at_millis: None,
            },
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use meerkat_core::connection::{AuthBindingRef, BindingId, BindingOrigin, RealmId};

    fn lease(realm: &str, binding: &str) -> LeaseKey {
        LeaseKey::new(
            RealmId::parse(realm).expect("valid realm"),
            BindingId::parse(binding).expect("valid binding"),
            None,
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn auth_binding(realm: &str, binding: &str) -> AuthBindingRef {
        AuthBindingRef {
            realm: RealmId::parse(realm).expect("valid realm"),
            binding: BindingId::parse(binding).expect("valid binding"),
            profile: None,
            origin: BindingOrigin::Configured,
        }
    }

    fn empty_auth_state() -> auth_dsl::AuthMachineState {
        auth_dsl::AuthMachineAuthority::new().state().clone()
    }

    #[test]
    fn acquire_and_snapshot_roundtrip() {
        let h = RuntimeAuthLeaseHandle::new();
        let key = lease("dev", "default_openai");
        h.acquire_lease(&key, 1_800_000_000).unwrap();
        let snap = h.snapshot(&key);
        assert_eq!(snap.phase, Some(AuthLeasePhase::Valid));
        assert_eq!(snap.expires_at, Some(1_800_000_000));
    }

    #[test]
    fn lifecycle_transitions() {
        let h = RuntimeAuthLeaseHandle::new();
        let k = lease("dev", "default_anthropic");

        h.acquire_lease(&k, 1_800_000_000).unwrap();
        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::Valid));

        h.mark_expiring(&k).unwrap();
        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::Expiring));

        h.begin_refresh(&k).unwrap();
        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::Refreshing));

        h.complete_refresh(&k, 1_800_000_900, 1_800_000_000)
            .unwrap();
        let snap = h.snapshot(&k);
        assert_eq!(snap.phase, Some(AuthLeasePhase::Valid));
        assert_eq!(snap.expires_at, Some(1_800_000_900));
    }

    #[test]
    fn credential_use_admission_is_decided_by_authmachine() {
        use meerkat_core::handles::CredentialUseDisposition as Disp;
        use meerkat_core::handles::CredentialUseIntent as Intent;

        let h = RuntimeAuthLeaseHandle::new();
        let k = lease("dev", "creduse_openai");

        // No registered lease -> LeaseAbsent for every intent.
        for intent in [
            Intent::UseCredential,
            Intent::HoldAuthority,
            Intent::BeginRefresh,
        ] {
            assert_eq!(
                h.resolve_credential_use_admission(&k, intent).unwrap(),
                Disp::LeaseAbsent,
                "unregistered lease must classify LeaseAbsent for {intent:?}"
            );
        }

        // Valid + credential present.
        h.acquire_lease(&k, 1_800_000_000).unwrap();
        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::Valid));
        assert_eq!(
            h.resolve_credential_use_admission(&k, Intent::UseCredential)
                .unwrap(),
            Disp::Authorized
        );
        assert_eq!(
            h.resolve_credential_use_admission(&k, Intent::HoldAuthority)
                .unwrap(),
            Disp::Authorized
        );
        assert_eq!(
            h.resolve_credential_use_admission(&k, Intent::BeginRefresh)
                .unwrap(),
            Disp::RefreshRequired
        );

        // Expiring: UseCredential -> RefreshRequired, HoldAuthority -> Authorized,
        // BeginRefresh -> RefreshRequired.
        h.mark_expiring(&k).unwrap();
        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::Expiring));
        assert_eq!(
            h.resolve_credential_use_admission(&k, Intent::UseCredential)
                .unwrap(),
            Disp::RefreshRequired
        );
        assert_eq!(
            h.resolve_credential_use_admission(&k, Intent::HoldAuthority)
                .unwrap(),
            Disp::Authorized
        );
        assert_eq!(
            h.resolve_credential_use_admission(&k, Intent::BeginRefresh)
                .unwrap(),
            Disp::RefreshRequired
        );

        // Refreshing: UseCredential -> RefreshRequired, HoldAuthority -> Authorized,
        // BeginRefresh -> AlreadyRefreshing.
        h.begin_refresh(&k).unwrap();
        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::Refreshing));
        assert_eq!(
            h.resolve_credential_use_admission(&k, Intent::UseCredential)
                .unwrap(),
            Disp::RefreshRequired
        );
        assert_eq!(
            h.resolve_credential_use_admission(&k, Intent::HoldAuthority)
                .unwrap(),
            Disp::Authorized
        );
        assert_eq!(
            h.resolve_credential_use_admission(&k, Intent::BeginRefresh)
                .unwrap(),
            Disp::AlreadyRefreshing
        );

        // Expired: every intent -> RefreshRequired.
        let kx = lease("dev", "creduse_expired");
        h.acquire_lease(&kx, 1_800_000_000).unwrap();
        h.observe_credential_freshness(&kx, 1_800_000_001, 60)
            .unwrap();
        assert_eq!(h.snapshot(&kx).phase, Some(AuthLeasePhase::Expired));
        for intent in [
            Intent::UseCredential,
            Intent::HoldAuthority,
            Intent::BeginRefresh,
        ] {
            assert_eq!(
                h.resolve_credential_use_admission(&kx, intent).unwrap(),
                Disp::RefreshRequired,
                "expired lease must classify RefreshRequired for {intent:?}"
            );
        }

        // ReauthRequired: every intent -> ReauthRequired.
        let kr = lease("dev", "creduse_reauth");
        h.acquire_lease(&kr, 1_800_000_000).unwrap();
        h.mark_reauth_required(&kr).unwrap();
        assert_eq!(h.snapshot(&kr).phase, Some(AuthLeasePhase::ReauthRequired));
        for intent in [
            Intent::UseCredential,
            Intent::HoldAuthority,
            Intent::BeginRefresh,
        ] {
            assert_eq!(
                h.resolve_credential_use_admission(&kr, intent).unwrap(),
                Disp::ReauthRequired,
                "reauth-required lease must classify ReauthRequired for {intent:?}"
            );
        }

        // Released: every intent -> LeaseAbsent.
        let kl = lease("dev", "creduse_released");
        h.acquire_lease(&kl, 1_800_000_000).unwrap();
        h.release_lease(&kl).unwrap();
        for intent in [
            Intent::UseCredential,
            Intent::HoldAuthority,
            Intent::BeginRefresh,
        ] {
            assert_eq!(
                h.resolve_credential_use_admission(&kl, intent).unwrap(),
                Disp::LeaseAbsent,
                "released lease must classify LeaseAbsent for {intent:?}"
            );
        }

        // Classification is read-only: the live phase is unchanged after probing.
        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::Refreshing));
    }

    /// A session that already runs on its model fallback target asks before
    /// each request whether the target's credential lets the request go on.
    /// AuthMachine admits a lease that holds a credential and requires no new
    /// sign-in in every phase a refresh can settle, holds a lease that
    /// requires a new sign-in under that name, and holds a lease the
    /// registry never held and a released one as absent. The verdict
    /// changes nothing.
    #[test]
    fn fallback_resume_admission_is_decided_by_authmachine() {
        use meerkat_core::handles::FallbackResumeAdmission as Admission;

        let h = RuntimeAuthLeaseHandle::new();
        let k = lease("dev", "resume_admission");

        assert_eq!(
            h.resolve_fallback_resume_admission(&k).unwrap(),
            Admission::HoldNoCredential,
            "a lease the registry never held"
        );

        h.acquire_lease(&k, 1_800_000_000).unwrap();
        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::Valid));
        assert_eq!(
            h.resolve_fallback_resume_admission(&k).unwrap(),
            Admission::Admit,
            "valid"
        );

        h.mark_expiring(&k).unwrap();
        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::Expiring));
        assert_eq!(
            h.resolve_fallback_resume_admission(&k).unwrap(),
            Admission::Admit,
            "a refresh is due"
        );

        h.begin_refresh(&k).unwrap();
        let refreshing = h.snapshot(&k);
        assert_eq!(refreshing.phase, Some(AuthLeasePhase::Refreshing));
        assert_eq!(
            h.resolve_fallback_resume_admission(&k).unwrap(),
            Admission::Admit,
            "a refresh is under way"
        );
        assert_eq!(h.snapshot(&k), refreshing, "the verdict changes nothing");

        let expired = lease("dev", "resume_admission_expired");
        h.acquire_lease(&expired, 1_800_000_000).unwrap();
        h.observe_credential_freshness(&expired, 1_800_000_001, 60)
            .unwrap();
        assert_eq!(h.snapshot(&expired).phase, Some(AuthLeasePhase::Expired));
        assert_eq!(
            h.resolve_fallback_resume_admission(&expired).unwrap(),
            Admission::Admit,
            "expired: a refresh can settle it"
        );

        let refused = lease("dev", "resume_admission_refused");
        h.acquire_lease(&refused, 1_800_000_000).unwrap();
        h.mark_reauth_required(&refused).unwrap();
        let refused_before = h.snapshot(&refused);
        assert_eq!(refused_before.phase, Some(AuthLeasePhase::ReauthRequired));
        assert_eq!(
            h.resolve_fallback_resume_admission(&refused).unwrap(),
            Admission::HoldNewSignInRequired,
            "a new sign-in is required"
        );
        assert_eq!(
            h.snapshot(&refused),
            refused_before,
            "the verdict changes nothing"
        );

        let released = lease("dev", "resume_admission_released");
        h.acquire_lease(&released, 1_800_000_000).unwrap();
        h.release_lease(&released).unwrap();
        assert_eq!(
            h.resolve_fallback_resume_admission(&released).unwrap(),
            Admission::HoldNoCredential,
            "released"
        );
    }

    /// The fallback-resume admission in the states the handle's own acts do
    /// not reach: a lease in a phase a refresh can settle that holds no
    /// credential is held as absent, and a lease that requires a new sign-in
    /// is held under that name whether or not it still holds a credential.
    /// Each state is recovered from a live one with the credential removed,
    /// so the arm is asked directly.
    #[test]
    fn fallback_resume_admission_holds_a_lease_without_a_credential() {
        use auth_dsl::FallbackResumeAdmissionDisposition as Disposition;

        fn verdicts(state: auth_dsl::AuthMachineState) -> Vec<Disposition> {
            let mut authority = auth_dsl::AuthMachineAuthority::recover_from_state(state)
                .expect("the state without a credential is a machine state");
            let transition = auth_dsl::AuthMachineMutator::apply(
                &mut authority,
                auth_dsl::AuthMachineInput::ResolveFallbackResumeAdmission,
            )
            .expect("the machine answers");
            transition
                .effects()
                .iter()
                .filter_map(|effect| match effect {
                    auth_dsl::AuthMachineEffect::FallbackResumeAdmissionResolved {
                        disposition,
                    } => Some(*disposition),
                    _ => None,
                })
                .collect()
        }

        fn live_state(h: &RuntimeAuthLeaseHandle, key: &LeaseKey) -> auth_dsl::AuthMachineState {
            h.machines
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .authorities
                .get(key)
                .expect("the lease is registered")
                .state()
                .clone()
        }

        let h = RuntimeAuthLeaseHandle::new();
        let valid = lease("dev", "resume_no_credential_valid");
        h.acquire_lease(&valid, 1_800_000_000).unwrap();
        let expiring = lease("dev", "resume_no_credential_expiring");
        h.acquire_lease(&expiring, 1_800_000_000).unwrap();
        h.mark_expiring(&expiring).unwrap();
        let expired = lease("dev", "resume_no_credential_expired");
        h.acquire_lease(&expired, 1_800_000_000).unwrap();
        h.observe_credential_freshness(&expired, 1_800_000_001, 60)
            .unwrap();
        let refreshing = lease("dev", "resume_no_credential_refreshing");
        h.acquire_lease(&refreshing, 1_800_000_000).unwrap();
        h.mark_expiring(&refreshing).unwrap();
        h.begin_refresh(&refreshing).unwrap();
        let refused = lease("dev", "resume_no_credential_refused");
        h.acquire_lease(&refused, 1_800_000_000).unwrap();
        h.mark_reauth_required(&refused).unwrap();

        for (case, key, with, without) in [
            (
                "valid",
                &valid,
                Disposition::Admit,
                Disposition::HoldNoCredential,
            ),
            (
                "expiring",
                &expiring,
                Disposition::Admit,
                Disposition::HoldNoCredential,
            ),
            (
                "expired",
                &expired,
                Disposition::Admit,
                Disposition::HoldNoCredential,
            ),
            (
                "refreshing",
                &refreshing,
                Disposition::Admit,
                Disposition::HoldNoCredential,
            ),
            (
                "a new sign-in is required",
                &refused,
                Disposition::HoldNewSignInRequired,
                Disposition::HoldNewSignInRequired,
            ),
        ] {
            let state = live_state(&h, key);
            assert!(state.credential_present, "{case}: control");
            assert_eq!(
                verdicts(state.clone()),
                vec![with],
                "{case}, with a credential"
            );
            let mut state = state;
            state.credential_present = false;
            assert_eq!(
                verdicts(state),
                vec![without],
                "{case}, without a credential"
            );
        }
    }

    /// A credential value read from a source is published only when
    /// AuthMachine says the lease does not carry it: once per distinct value,
    /// again when a declared freshness window ran out, and never for a value
    /// that was refused or logged out until another value appears. A
    /// publisher that names no value (a login) leaves none recorded.
    #[test]
    fn source_credential_publication_is_decided_by_authmachine() {
        use meerkat_core::handles::SourceCredentialPublication as Publication;

        let h = RuntimeAuthLeaseHandle::new();
        let k = lease("dev", "source_publication");
        let first = CredentialFingerprint::of_secret("first-source-token");
        let second = CredentialFingerprint::of_secret("second-source-token");
        let third = CredentialFingerprint::of_secret("third-source-token");
        let fourth = CredentialFingerprint::of_secret("fourth-source-token");
        let publish = |key: &LeaseKey, material: &CredentialFingerprint, expires_at: u64| {
            h.publish_source_credential(key, material, expires_at)
                .expect("the classifier answers")
        };

        assert_eq!(publish(&k, &first, u64::MAX), Publication::Published);
        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::Valid));
        assert_eq!(h.snapshot(&k).generation, 1);
        assert_eq!(publish(&k, &first, u64::MAX), Publication::AlreadyPublished);
        assert_eq!(h.snapshot(&k).generation, 1, "one publication per value");
        assert_eq!(publish(&k, &second, u64::MAX), Publication::Published);
        assert_eq!(h.snapshot(&k).generation, 2);

        // A refused value stays refused; a different value heals the lease.
        h.mark_reauth_required(&k).unwrap();
        assert_eq!(
            publish(&k, &second, u64::MAX),
            Publication::AlreadyPublished
        );
        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::ReauthRequired));
        assert_eq!(h.snapshot(&k).generation, 2);
        assert_eq!(publish(&k, &third, u64::MAX), Publication::Published);
        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::Valid));
        assert_eq!(h.snapshot(&k).generation, 3);

        // A logged-out value stays logged out; a different value heals it.
        h.release_lease(&k).unwrap();
        assert_eq!(publish(&k, &third, u64::MAX), Publication::AlreadyPublished);
        assert_eq!(h.snapshot(&k).phase, None);
        assert_eq!(publish(&k, &fourth, u64::MAX), Publication::Published);
        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::Valid));
        assert_eq!(h.snapshot(&k).generation, 4);

        // A declared freshness window that ran out republishes the same value
        // with its new expiry.
        let window = lease("dev", "source_publication_window");
        assert_eq!(
            publish(&window, &first, 1_800_000_030),
            Publication::Published
        );
        h.observe_credential_freshness(&window, 1_800_000_000, 60)
            .unwrap();
        assert_eq!(h.snapshot(&window).phase, Some(AuthLeasePhase::Expiring));
        assert_eq!(
            publish(&window, &first, 1_800_003_600),
            Publication::Published
        );
        let renewed = h.snapshot(&window);
        assert_eq!(renewed.phase, Some(AuthLeasePhase::Valid));
        assert_eq!(renewed.generation, 2);
        assert_eq!(renewed.expires_at, Some(1_800_003_600));

        // A login publishes without naming a value, so the source's value is
        // a new publication again.
        h.acquire_lease(&window, u64::MAX).unwrap();
        assert_eq!(publish(&window, &first, u64::MAX), Publication::Published);
        assert_eq!(h.snapshot(&window).generation, 4);
    }

    /// The stored-publication verdict in every phase, from the machine: a
    /// lease takes a stored record of its credential only when it requires
    /// a new sign-in for a credential it holds and the record was published
    /// strictly after that credential. A record published at the lease's
    /// own time or before it is kept out, and so is every record in every
    /// other phase, for a lease that holds no credential, and for a lease
    /// that was never registered. Classifying changes no state.
    ///
    /// One take per record: the restore that takes a record makes its time
    /// the lease's own, so once that credential is refused in turn the same
    /// record is no longer later, and only a still later record is taken.
    #[test]
    fn stored_publication_adoption_is_decided_by_authmachine() {
        use meerkat_core::handles::StoredPublicationAdoption::{Keep, Take};

        fn lease_in_phase(
            phase: AuthLeasePhase,
            binding: &str,
        ) -> (RuntimeAuthLeaseHandle, LeaseKey) {
            let h = RuntimeAuthLeaseHandle::new();
            let k = lease("dev", binding);
            h.acquire_lease(&k, 1_800_000_000).unwrap();
            match phase {
                AuthLeasePhase::Valid => {}
                AuthLeasePhase::Expiring => h.mark_expiring(&k).unwrap(),
                AuthLeasePhase::Expired => {
                    h.observe_credential_freshness(&k, 1_800_000_001, 60)
                        .unwrap();
                }
                AuthLeasePhase::Refreshing => h.begin_refresh(&k).unwrap(),
                AuthLeasePhase::ReauthRequired => h.mark_reauth_required(&k).unwrap(),
                AuthLeasePhase::Released => h.release_lease(&k).unwrap(),
            }
            (h, k)
        }

        for (index, phase) in [
            AuthLeasePhase::Valid,
            AuthLeasePhase::Expiring,
            AuthLeasePhase::Expired,
            AuthLeasePhase::Refreshing,
            AuthLeasePhase::ReauthRequired,
            AuthLeasePhase::Released,
        ]
        .into_iter()
        .enumerate()
        {
            let (handle, key) = lease_in_phase(phase, &format!("stored_adoption_{index}"));
            let before = handle.snapshot(&key);
            // A released lease keeps no publication time of its own; every
            // other phase here holds the credential it acquired.
            let own = before.credential_published_at_millis;
            let times = match own {
                Some(own) => vec![own.saturating_sub(1), own, own + 1, u64::MAX],
                None => vec![0, 1, u64::MAX],
            };
            for stored in times {
                let expected = if phase == AuthLeasePhase::ReauthRequired
                    && own.is_some_and(|own| own < stored)
                {
                    Take
                } else {
                    Keep
                };
                assert_eq!(
                    handle
                        .resolve_stored_publication_adoption(&key, stored)
                        .expect("the machine answers"),
                    expected,
                    "{phase:?}: own publication {own:?}, stored record at {stored}"
                );
            }
            assert_eq!(
                handle.snapshot(&key),
                before,
                "{phase:?}: classifying changes no state"
            );
        }

        // A lease this registry never held: nothing to take over.
        let handle = RuntimeAuthLeaseHandle::new();
        assert_eq!(
            handle
                .resolve_stored_publication_adoption(&lease("dev", "stored_adoption_absent"), 7)
                .expect("an absent lease is answered"),
            Keep
        );

        // One take per record. The lease is restored from the record it
        // took (its time becomes the lease's own), then that credential is
        // refused in turn.
        let (handle, key) = lease_in_phase(AuthLeasePhase::ReauthRequired, "stored_adoption_once");
        let own = handle
            .snapshot(&key)
            .credential_published_at_millis
            .expect("the refused credential's publication time");
        let record_at = own + 10;
        assert_eq!(
            handle
                .resolve_stored_publication_adoption(&key, record_at)
                .unwrap(),
            Take
        );
        let mut machines = handle
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        apply_restore_input_to_registry(
            &mut machines,
            &key,
            restore_input_from_lifecycle(
                auth_dsl::AuthLifecyclePhase::Valid,
                Some(1_800_000_000),
                None,
                0,
                true,
                1,
                Some(record_at),
            ),
            "stored_publication_adoption_is_decided_by_authmachine",
        )
        .expect("the lease is restored from the record it took");
        drop(machines);
        let taken = handle.snapshot(&key);
        assert_eq!(taken.phase, Some(AuthLeasePhase::Valid));
        assert_eq!(taken.credential_published_at_millis, Some(record_at));
        assert_eq!(
            handle
                .resolve_stored_publication_adoption(&key, record_at)
                .unwrap(),
            Keep,
            "a valid lease takes no record"
        );
        handle.mark_reauth_required(&key).unwrap();
        assert_eq!(
            handle.snapshot(&key).credential_published_at_millis,
            Some(record_at),
            "a refusal keeps the publication time"
        );
        assert_eq!(
            handle
                .resolve_stored_publication_adoption(&key, record_at)
                .unwrap(),
            Keep,
            "the record whose credential was refused is not taken again"
        );
        assert_eq!(
            handle
                .resolve_stored_publication_adoption(&key, record_at + 1)
                .unwrap(),
            Take,
            "a still later record is taken in its turn"
        );
    }

    /// A stored record of `key`'s credential as another process publishes
    /// it after `after_millis`: marked by that process's own lease, at its
    /// own generation one. Waits until the clock has passed `after_millis`
    /// (a wait on that fact), so the record's publication is strictly later.
    #[cfg(not(target_arch = "wasm32"))]
    fn record_another_process_stores(
        key: &LeaseKey,
        after_millis: u64,
    ) -> meerkat_core::auth::PersistedTokens {
        while current_time_millis() <= after_millis {
            std::thread::yield_now();
        }
        let other = RuntimeAuthLeaseHandle::new();
        let transition = other.acquire_lease(key, 1_800_000_000).unwrap();
        let tokens = meerkat_core::auth::PersistedTokens {
            auth_mode: meerkat_core::auth::PersistedAuthMode::ChatgptOauth,
            primary_secret: Some("another-process-access".into()),
            refresh_token: Some("another-process-refresh".into()),
            id_token: None,
            expires_at: Some(
                chrono::DateTime::from_timestamp(transition.expires_at() as i64, 0)
                    .expect("fixture expiry is representable"),
            ),
            last_refresh: None,
            scopes: Vec::new(),
            account_id: None,
            metadata: serde_json::Value::Null,
        };
        meerkat_core::mark_tokens_lifecycle_published_for_transition(
            &key.to_token_key(),
            &tokens,
            &transition,
        )
        .expect("the other process's transition marks its record")
    }

    /// A refusal that names the EARLIER publication and arrives after the
    /// lease took a later stored sign-in does not withdraw the sign-in just
    /// taken. The take advances the lease's generation by one, as a sign-in
    /// made in this process does, and the record keeps the generation its
    /// own process marked it with; so the late refusal names a superseded
    /// publication and changes nothing, the taken sign-in is admitted for
    /// use, and a refusal that names the taken publication withdraws it.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_late_refusal_of_the_earlier_publication_leaves_the_sign_in_just_taken() {
        let host = Arc::new(RuntimeAuthLeaseHandle::new());
        let generated =
            crate::protocol_auth_lease_lifecycle_publication::generated_auth_lease_handle(
                Arc::clone(&host),
            )
            .expect("test AuthLeaseHandle must be generated-authority certified");
        let key = lease("dev", "stored_take_late_refusal");
        let earlier = host.acquire_lease(&key, 1_800_000_000).unwrap();
        // Two requests are in flight on this publication; the first one's
        // refusal arrives.
        host.mark_publication_refused(&key, earlier.generation(), None)
            .unwrap();
        let refused = host.snapshot(&key);
        assert_eq!(refused.phase, Some(AuthLeasePhase::ReauthRequired));

        // Another process signs in; the host takes its record.
        let record = record_another_process_stores(
            &key,
            refused
                .credential_published_at_millis
                .expect("the refused publication's time"),
        );
        assert!(
            meerkat_core::take_marked_tokens_over_refused_credential_for_identity(
                &generated,
                key.credential_identity(),
                &record,
            )
            .expect("the machine answers"),
            "a later record over a refused credential is taken"
        );
        let taken = host.snapshot(&key);
        assert_eq!(taken.phase, Some(AuthLeasePhase::Valid));
        assert_eq!(
            taken.generation,
            earlier.generation() + 1,
            "the take advances the generation, as a sign-in made in this process does"
        );
        assert_eq!(
            taken.adopted_marker_generation,
            Some(1),
            "the record keeps its own process's marker generation"
        );
        assert!(taken.credential_published_at_millis > refused.credential_published_at_millis);

        // The second request's refusal of the earlier publication arrives
        // late.
        host.mark_publication_refused(&key, earlier.generation(), None)
            .unwrap();
        assert_eq!(
            host.snapshot(&key),
            taken,
            "a refusal of the earlier publication does not withdraw the sign-in just taken"
        );
        assert_eq!(
            host.resolve_credential_use_admission(
                &key,
                meerkat_core::handles::CredentialUseIntent::UseCredential,
            )
            .unwrap(),
            meerkat_core::handles::CredentialUseDisposition::Authorized,
            "the taken sign-in is tried"
        );

        // Taking the same record again changes nothing: it is not later.
        assert!(
            !meerkat_core::take_marked_tokens_over_refused_credential_for_identity(
                &generated,
                key.credential_identity(),
                &record,
            )
            .expect("the machine answers")
        );
        assert_eq!(host.snapshot(&key), taken);

        // A refusal that names the taken publication withdraws it.
        host.mark_publication_refused(&key, taken.generation, None)
            .unwrap();
        assert_eq!(
            host.snapshot(&key).phase,
            Some(AuthLeasePhase::ReauthRequired)
        );
    }

    /// One restore of a valid credential record into `key`'s lease, asked
    /// of the restore arm directly; answers the lease's generation and the
    /// marker generation it adopted.
    fn restore_valid_record(
        handle: &RuntimeAuthLeaseHandle,
        key: &LeaseKey,
        record_generation: u64,
        record_published_at_millis: u64,
    ) -> (u64, Option<u64>) {
        let mut machines = handle
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        apply_restore_input_to_registry(
            &mut machines,
            key,
            restore_input_from_lifecycle(
                auth_dsl::AuthLifecyclePhase::Valid,
                Some(1_800_000_000),
                None,
                0,
                true,
                record_generation,
                Some(record_published_at_millis),
            ),
            "restore_valid_record",
        )
        .expect("the restore is accepted");
        drop(machines);
        let snapshot = handle.snapshot(key);
        (snapshot.generation, snapshot.adopted_marker_generation)
    }

    /// The restore advances the lease's generation by one exactly when the
    /// record gives the lease another publication than the last one it
    /// carried (the credential it holds, or the one it withdrew) and the
    /// record's generation is not higher than the lease's. The record keeps
    /// its own marker generation whenever the lease ends above it. A restore
    /// of the publication the lease carries or withdrew, a record of a
    /// higher generation, and a restore into a lease that never carried a
    /// publication advance nothing.
    #[test]
    fn a_restore_advances_the_generation_only_for_another_publication() {
        let handle = RuntimeAuthLeaseHandle::new();
        let key = lease("dev", "restore_generation_rule");
        let first = handle.acquire_lease(&key, 1_800_000_000).unwrap();
        assert_eq!(first.generation(), 1);
        let own = handle
            .snapshot(&key)
            .credential_published_at_millis
            .expect("the lease records its publication time");

        assert_eq!(
            restore_valid_record(&handle, &key, 1, own),
            (1, None),
            "the publication the lease holds"
        );
        assert_eq!(
            restore_valid_record(&handle, &key, 1, own + 1),
            (2, Some(1)),
            "another publication at the lease's generation"
        );
        assert_eq!(
            restore_valid_record(&handle, &key, 5, own + 2),
            (5, None),
            "a record of a higher generation gives the lease that generation"
        );
        assert_eq!(
            restore_valid_record(&handle, &key, 2, own + 3),
            (6, Some(2)),
            "another publication at a lower generation"
        );
        assert_eq!(
            restore_valid_record(&handle, &key, 2, own + 3),
            (6, Some(2)),
            "the same publication again"
        );

        handle.release_lease(&key).unwrap();
        assert!(!handle.snapshot(&key).credential_present);
        assert_eq!(
            restore_valid_record(&handle, &key, 2, own + 3),
            (6, Some(2)),
            "the publication the lease withdrew"
        );
        handle.release_lease(&key).unwrap();
        assert_eq!(
            restore_valid_record(&handle, &key, 6, own + 4),
            (7, Some(6)),
            "another publication than the withdrawn one"
        );

        let fresh = lease("dev", "restore_generation_rule_fresh");
        assert_eq!(
            restore_valid_record(&handle, &fresh, 3, own),
            (3, None),
            "a lease that never carried a publication"
        );
    }

    /// One status read of `key`'s credential that found `record` in the
    /// store, at a time well before the record's expiry.
    #[cfg(not(target_arch = "wasm32"))]
    async fn status_read_finds(
        generated: &meerkat_core::handles::GeneratedAuthLeaseHandle,
        key: &LeaseKey,
        record: &meerkat_core::auth::PersistedTokens,
    ) -> Option<meerkat_core::auth::PersistedTokens> {
        let guard = meerkat_core::acquire_auth_login_lifecycle_guard(key).await;
        meerkat_core::rehydrate_loaded_marked_tokens_with_guard(
            Some(record.clone()),
            generated,
            key.credential_identity(),
            meerkat_core::auth::PersistedAuthMode::ChatgptOauth,
            chrono::DateTime::from_timestamp(1_700_000_000, 0).expect("a representable time"),
            &guard,
        )
        .expect("the status read answers")
    }

    /// A refusal that names a publication the lease WITHDREW and arrives
    /// after the lease restored another process's later sign-in does not
    /// withdraw that sign-in. The restore gives the lease another
    /// publication than the one it withdrew, so its generation advances by
    /// one; the late refusal then names a superseded publication and
    /// changes nothing, and a refusal that names the restored publication
    /// withdraws it.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_late_refusal_of_a_withdrawn_publication_leaves_the_sign_in_restored_after_it() {
        let host = Arc::new(RuntimeAuthLeaseHandle::new());
        let generated =
            crate::protocol_auth_lease_lifecycle_publication::generated_auth_lease_handle(
                Arc::clone(&host),
            )
            .expect("test AuthLeaseHandle must be generated-authority certified");
        let key = lease("dev", "withdrawn_late_refusal");
        let earlier = host.acquire_lease(&key, 1_800_000_000).unwrap();
        let held_at = host
            .snapshot(&key)
            .credential_published_at_millis
            .expect("the held publication's time");
        // A request is in flight on this publication when the lease
        // withdraws its credential.
        host.release_lease(&key).unwrap();
        let withdrawn = host.snapshot(&key);
        assert!(!withdrawn.credential_present);
        assert_eq!(withdrawn.generation, earlier.generation());

        // Another process signs in; a read of the store restores the lease
        // from its record.
        let record = record_another_process_stores(&key, held_at);
        assert!(
            status_read_finds(&generated, &key, &record).await.is_some(),
            "a record published after the withdrawn publication is restored"
        );
        let restored = host.snapshot(&key);
        assert_eq!(restored.phase, Some(AuthLeasePhase::Valid));
        assert!(restored.credential_present);
        assert_eq!(
            restored.generation,
            earlier.generation() + 1,
            "the restore of another publication advances the generation"
        );
        assert_eq!(
            restored.adopted_marker_generation,
            Some(1),
            "the record keeps its own process's marker generation"
        );

        // The in-flight request's refusal of the withdrawn publication
        // arrives late.
        host.mark_publication_refused(&key, earlier.generation(), None)
            .unwrap();
        assert_eq!(
            host.snapshot(&key),
            restored,
            "a refusal of the withdrawn publication does not withdraw the sign-in restored after it"
        );

        // A refusal that names the restored publication withdraws it.
        host.mark_publication_refused(&key, restored.generation, None)
            .unwrap();
        assert_eq!(
            host.snapshot(&key).phase,
            Some(AuthLeasePhase::ReauthRequired)
        );
    }

    /// A status read keeps the verdict of a lease that requires a new
    /// sign-in over the credential it holds, as a use does: a stored record
    /// published BEFORE that credential is not given to the lease (the read
    /// still answers the record), and a record published after it, another
    /// process's later sign-in, is taken.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_status_read_gives_a_refused_lease_no_older_record() {
        let host = Arc::new(RuntimeAuthLeaseHandle::new());
        let generated =
            crate::protocol_auth_lease_lifecycle_publication::generated_auth_lease_handle(
                Arc::clone(&host),
            )
            .expect("test AuthLeaseHandle must be generated-authority certified");
        let key = lease("dev", "status_read_refused_lease");

        // Another process stored a record; this host signs in after it and
        // its credential is refused.
        let older = record_another_process_stores(&key, 0);
        let older_at = meerkat_core::tokens_lifecycle_publication(&older)
            .and_then(|publication| publication.credential_published_at_millis)
            .expect("the record carries its publication time");
        while current_time_millis() <= older_at {
            std::thread::yield_now();
        }
        let held = host.acquire_lease(&key, 1_800_000_000).unwrap();
        host.mark_publication_refused(&key, held.generation(), None)
            .unwrap();
        let refused = host.snapshot(&key);
        assert_eq!(refused.phase, Some(AuthLeasePhase::ReauthRequired));
        assert!(refused.credential_published_at_millis > Some(older_at));

        assert_eq!(
            status_read_finds(&generated, &key, &older).await,
            Some(older.clone()),
            "the read answers the stored record"
        );
        assert_eq!(
            host.snapshot(&key),
            refused,
            "a record published before the refused credential is not given to the lease"
        );

        let later = record_another_process_stores(
            &key,
            refused
                .credential_published_at_millis
                .expect("the refused publication's time"),
        );
        assert!(status_read_finds(&generated, &key, &later).await.is_some());
        let taken = host.snapshot(&key);
        assert_eq!(taken.phase, Some(AuthLeasePhase::Valid));
        assert_eq!(taken.generation, held.generation() + 1);
        assert!(taken.credential_published_at_millis > refused.credential_published_at_millis);
    }

    /// The two other ways a lease that requires a new sign-in keeps a
    /// stored record out, whatever the record's time: it holds no
    /// credential (the durable marker relation decides for a lease that
    /// withdrew its credential), or it records no publication time of its
    /// own. The second state is not one the handle's own acts reach (every
    /// publication records its time); it is recovered here from a state
    /// with the time removed, so the arm is asked directly.
    #[test]
    fn a_refused_lease_without_a_credential_or_an_own_time_takes_no_record() {
        use meerkat_core::handles::StoredPublicationAdoption::Keep;

        // No credential: a lease restored as requiring a new sign-in with
        // its credential withdrawn.
        let handle = RuntimeAuthLeaseHandle::new();
        let key = lease("dev", "stored_adoption_no_credential");
        let mut machines = handle
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        apply_restore_input_to_registry(
            &mut machines,
            &key,
            restore_input_from_lifecycle(
                auth_dsl::AuthLifecyclePhase::ReauthRequired,
                None,
                None,
                0,
                false,
                1,
                None,
            ),
            "a_refused_lease_without_a_credential_or_an_own_time_takes_no_record",
        )
        .expect("a refused lease without a credential is restored");
        drop(machines);
        let before = handle.snapshot(&key);
        assert_eq!(before.phase, Some(AuthLeasePhase::ReauthRequired));
        assert!(!before.credential_present);
        for stored in [0, 1, u64::MAX] {
            assert_eq!(
                handle
                    .resolve_stored_publication_adoption(&key, stored)
                    .expect("the machine answers"),
                Keep,
                "no credential, stored record at {stored}"
            );
        }
        assert_eq!(handle.snapshot(&key), before);

        // No own publication time: the refused lease holds a credential
        // whose publication time is not recorded.
        let handle = RuntimeAuthLeaseHandle::new();
        let key = lease("dev", "stored_adoption_no_own_time");
        handle.acquire_lease(&key, 1_800_000_000).unwrap();
        handle.mark_reauth_required(&key).unwrap();
        let mut state = handle
            .machines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .authorities
            .get(&key)
            .expect("the lease is registered")
            .state()
            .clone();
        state.credential_published_at_millis = None;
        let mut authority = auth_dsl::AuthMachineAuthority::recover_from_state(state)
            .expect("the state without a publication time is a machine state");
        for stored in [0, 1, u64::MAX] {
            let transition = auth_dsl::AuthMachineMutator::apply(
                &mut authority,
                auth_dsl::AuthMachineInput::ResolveStoredPublicationAdoption {
                    stored_published_at_millis: stored,
                },
            )
            .expect("the machine answers");
            let verdicts: Vec<_> = transition
                .effects()
                .iter()
                .filter_map(|effect| match effect {
                    auth_dsl::AuthMachineEffect::StoredPublicationAdoptionResolved {
                        disposition,
                    } => Some(*disposition),
                    _ => None,
                })
                .collect();
            assert_eq!(
                verdicts,
                vec![auth_dsl::StoredPublicationAdoptionDisposition::Keep],
                "no own time, stored record at {stored}"
            );
        }
    }

    /// The publication verdict is the Acquire arms read ahead: in every
    /// phase, for the value the lease records and for another one,
    /// `ResolveSourceCredentialPublication` answers Publish exactly when an
    /// `Acquire` input naming that value is accepted (by `Acquire`, or by
    /// `AcquireFromExpiring` or `AcquireFromExpired` in a run-out window),
    /// and classifying changes no state.
    #[test]
    fn source_credential_verdict_matches_the_acquire_guard() {
        use auth_dsl::SourceCredentialPublicationDisposition::{AlreadyPublished, Publish};

        fn apply(
            authority: &mut auth_dsl::AuthMachineAuthority,
            input: auth_dsl::AuthMachineInput,
        ) {
            auth_dsl::AuthMachineMutator::apply(authority, input).expect("scenario input applies");
        }
        fn copy(authority: &auth_dsl::AuthMachineAuthority) -> auth_dsl::AuthMachineAuthority {
            auth_dsl::AuthMachineAuthority::recover_from_state(authority.state().clone())
                .expect("a reachable state recovers")
        }
        fn acquire(
            material: Option<&str>,
            expires_at_ts: Option<u64>,
        ) -> auth_dsl::AuthMachineInput {
            auth_dsl::AuthMachineInput::Acquire {
                expires_at_ts,
                credential_published_at_millis: 1,
                credential_material_fingerprint: material.map(str::to_string),
            }
        }
        fn observe(now_ts: u64) -> auth_dsl::AuthMachineInput {
            auth_dsl::AuthMachineInput::ObserveCredentialFreshness {
                now_ts,
                refresh_window_secs: 60,
            }
        }

        let mut valid = auth_dsl::AuthMachineAuthority::new();
        apply(&mut valid, acquire(Some("recorded"), Some(100)));
        let mut expiring = copy(&valid);
        apply(&mut expiring, observe(50));
        let mut expired = copy(&valid);
        apply(&mut expired, observe(100));
        let mut refreshing = copy(&valid);
        apply(&mut refreshing, auth_dsl::AuthMachineInput::BeginRefresh);
        let mut refused = copy(&valid);
        apply(&mut refused, auth_dsl::AuthMachineInput::MarkReauthRequired);
        let mut released = copy(&valid);
        apply(&mut released, auth_dsl::AuthMachineInput::BeginRelease);
        apply(&mut released, auth_dsl::AuthMachineInput::Release);
        let mut cleared = copy(&valid);
        apply(
            &mut cleared,
            auth_dsl::AuthMachineInput::ClearCredentialLifecycle,
        );
        let fresh = auth_dsl::AuthMachineAuthority::new();

        // (state, phase, verdict for the recorded value, for another value)
        let cases = [
            (
                "valid",
                &valid,
                auth_dsl::AuthLifecyclePhase::Valid,
                AlreadyPublished,
                Publish,
            ),
            (
                "expiring",
                &expiring,
                auth_dsl::AuthLifecyclePhase::Expiring,
                Publish,
                Publish,
            ),
            (
                "expired",
                &expired,
                auth_dsl::AuthLifecyclePhase::Expired,
                Publish,
                Publish,
            ),
            (
                "refreshing",
                &refreshing,
                auth_dsl::AuthLifecyclePhase::Refreshing,
                AlreadyPublished,
                Publish,
            ),
            (
                "refused",
                &refused,
                auth_dsl::AuthLifecyclePhase::ReauthRequired,
                AlreadyPublished,
                Publish,
            ),
            (
                "released",
                &released,
                auth_dsl::AuthLifecyclePhase::Released,
                AlreadyPublished,
                Publish,
            ),
            (
                "cleared",
                &cleared,
                auth_dsl::AuthLifecyclePhase::ReauthRequired,
                AlreadyPublished,
                Publish,
            ),
            (
                "fresh",
                &fresh,
                auth_dsl::AuthLifecyclePhase::Valid,
                Publish,
                Publish,
            ),
        ];
        for (label, authority, phase, recorded, other) in cases {
            assert_eq!(authority.state().lifecycle_phase, phase, "{label}");
            for (material, expected) in [("recorded", recorded), ("other", other)] {
                let mut classifier = copy(authority);
                let before = classifier.state().clone();
                let transition = auth_dsl::AuthMachineMutator::apply(
                    &mut classifier,
                    auth_dsl::AuthMachineInput::ResolveSourceCredentialPublication {
                        credential_material_fingerprint: material.to_string(),
                    },
                )
                .expect("the classifier answers in every phase");
                assert_eq!(
                    classifier.state(),
                    &before,
                    "{label}/{material}: classifying changes no state"
                );
                let verdicts = transition
                    .effects()
                    .iter()
                    .filter_map(|effect| match effect {
                        auth_dsl::AuthMachineEffect::SourceCredentialPublicationResolved {
                            disposition,
                        } => Some(*disposition),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                assert_eq!(verdicts, [expected], "{label}/{material}");

                let mut acquirer = copy(authority);
                let accepted = auth_dsl::AuthMachineMutator::apply(
                    &mut acquirer,
                    acquire(Some(material), None),
                )
                .is_ok();
                assert_eq!(
                    accepted,
                    expected == Publish,
                    "{label}/{material}: Acquire naming the value"
                );
            }
        }
    }

    /// A consumer's refusal withdraws only the publication it names. A
    /// refusal of an earlier publication (a newer value was published since)
    /// or of another value at the same generation leaves the lease valid;
    /// the refusal of the current one withdraws it, and refusing again
    /// changes nothing. A publication that names no value is refused by its
    /// generation alone, and a released lease is left released.
    #[test]
    fn publication_refusal_withdraws_only_the_publication_it_names() {
        let h = RuntimeAuthLeaseHandle::new();
        let k = lease("dev", "publication_refusal");
        let earlier = CredentialFingerprint::of_secret("earlier-source-token");
        let newer = CredentialFingerprint::of_secret("newer-source-token");
        h.publish_source_credential(&k, &earlier, u64::MAX)
            .expect("the earlier value publishes");
        h.publish_source_credential(&k, &newer, u64::MAX)
            .expect("the newer value publishes");
        assert_eq!(h.snapshot(&k).generation, 2);
        let refuse = |generation: u64, material: Option<&CredentialFingerprint>| {
            h.mark_publication_refused(&k, generation, material)
                .expect("every refusal is accepted");
        };

        refuse(1, Some(&earlier));
        assert_eq!(
            h.snapshot(&k).phase,
            Some(AuthLeasePhase::Valid),
            "a late refusal of the earlier publication"
        );
        refuse(2, Some(&earlier));
        assert_eq!(
            h.snapshot(&k).phase,
            Some(AuthLeasePhase::Valid),
            "a refusal of another value at the current generation"
        );
        refuse(2, None);
        assert_eq!(
            h.snapshot(&k).phase,
            Some(AuthLeasePhase::Valid),
            "a refusal that names no value, of a publication that names one"
        );
        assert_eq!(
            h.resolve_credential_use_admission(
                &k,
                meerkat_core::handles::CredentialUseIntent::UseCredential
            )
            .unwrap(),
            meerkat_core::handles::CredentialUseDisposition::Authorized
        );

        refuse(2, Some(&newer));
        let refused = h.snapshot(&k);
        assert_eq!(refused.phase, Some(AuthLeasePhase::ReauthRequired));
        assert_eq!(refused.generation, 2, "a refusal publishes nothing");
        refuse(2, Some(&newer));
        assert_eq!(h.snapshot(&k), refused, "refusing again changes nothing");
        assert_eq!(
            h.publish_source_credential(&k, &newer, u64::MAX).unwrap(),
            meerkat_core::handles::SourceCredentialPublication::AlreadyPublished,
            "the refused value is not published again"
        );

        // A login names no value: its publication is refused by generation.
        h.acquire_lease(&k, u64::MAX).unwrap();
        assert_eq!(h.snapshot(&k).generation, 3);
        refuse(2, Some(&newer));
        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::Valid));
        refuse(3, None);
        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::ReauthRequired));

        // A released lease stays released.
        h.release_lease(&k).unwrap();
        refuse(3, None);
        assert_eq!(h.snapshot(&k).phase, None);
    }

    /// `MarkPublicationRefused` is total and partitions every phase: in a
    /// live phase (Valid, Expiring, Expired, Refreshing) the refusal of the
    /// publication the lease carries withdraws it to ReauthRequired and
    /// keeps its generation, fingerprint and expiry; a refusal of an
    /// earlier generation or of another value, and any refusal of a lease
    /// already refused or released, changes no state.
    #[test]
    fn publication_refusal_arms_partition_every_phase() {
        fn apply(
            authority: &mut auth_dsl::AuthMachineAuthority,
            input: auth_dsl::AuthMachineInput,
        ) {
            auth_dsl::AuthMachineMutator::apply(authority, input).expect("scenario input applies");
        }
        fn copy(authority: &auth_dsl::AuthMachineAuthority) -> auth_dsl::AuthMachineAuthority {
            auth_dsl::AuthMachineAuthority::recover_from_state(authority.state().clone())
                .expect("a reachable state recovers")
        }
        fn acquire(material: &str) -> auth_dsl::AuthMachineInput {
            auth_dsl::AuthMachineInput::Acquire {
                expires_at_ts: Some(100),
                credential_published_at_millis: 1,
                credential_material_fingerprint: Some(material.to_string()),
            }
        }
        fn refusal(generation: u64, material: Option<&str>) -> auth_dsl::AuthMachineInput {
            auth_dsl::AuthMachineInput::MarkPublicationRefused {
                refused_credential_generation: generation,
                refused_credential_material_fingerprint: material.map(str::to_string),
            }
        }
        fn observe(now_ts: u64) -> auth_dsl::AuthMachineInput {
            auth_dsl::AuthMachineInput::ObserveCredentialFreshness {
                now_ts,
                refresh_window_secs: 60,
            }
        }

        // Two publications: the lease carries generation 2, value "current".
        let mut valid = auth_dsl::AuthMachineAuthority::new();
        apply(&mut valid, acquire("earlier"));
        apply(&mut valid, acquire("current"));
        let mut expiring = copy(&valid);
        apply(&mut expiring, observe(50));
        let mut expired = copy(&valid);
        apply(&mut expired, observe(100));
        let mut refreshing = copy(&valid);
        apply(&mut refreshing, auth_dsl::AuthMachineInput::BeginRefresh);
        let mut refused = copy(&valid);
        apply(&mut refused, auth_dsl::AuthMachineInput::MarkReauthRequired);
        let mut released = copy(&valid);
        apply(&mut released, auth_dsl::AuthMachineInput::BeginRelease);
        apply(&mut released, auth_dsl::AuthMachineInput::Release);

        // (state, phase, whether the current publication's refusal withdraws it)
        let cases = [
            ("valid", &valid, auth_dsl::AuthLifecyclePhase::Valid, true),
            (
                "expiring",
                &expiring,
                auth_dsl::AuthLifecyclePhase::Expiring,
                true,
            ),
            (
                "expired",
                &expired,
                auth_dsl::AuthLifecyclePhase::Expired,
                true,
            ),
            (
                "refreshing",
                &refreshing,
                auth_dsl::AuthLifecyclePhase::Refreshing,
                true,
            ),
            (
                "refused",
                &refused,
                auth_dsl::AuthLifecyclePhase::ReauthRequired,
                false,
            ),
            (
                "released",
                &released,
                auth_dsl::AuthLifecyclePhase::Released,
                false,
            ),
        ];
        for (label, authority, phase, live) in cases {
            assert_eq!(authority.state().lifecycle_phase, phase, "{label}");
            assert_eq!(authority.state().credential_generation, 2, "{label}");
            for (name, input, withdraws) in [
                ("current", refusal(2, Some("current")), live),
                ("earlier generation", refusal(1, Some("earlier")), false),
                ("earlier value", refusal(2, Some("earlier")), false),
                ("no value", refusal(2, None), false),
                ("next generation", refusal(3, Some("current")), false),
            ] {
                let mut refuser = copy(authority);
                let before = refuser.state().clone();
                let applied = auth_dsl::AuthMachineMutator::apply(&mut refuser, input)
                    .map(|_| ())
                    .map_err(|error| error.to_string());
                assert_eq!(applied, Ok(()), "{label}/{name}: every refusal is accepted");
                let after = refuser.state();
                if withdraws {
                    assert_eq!(
                        after.lifecycle_phase,
                        auth_dsl::AuthLifecyclePhase::ReauthRequired,
                        "{label}/{name}"
                    );
                    assert_eq!(after.credential_generation, before.credential_generation);
                    assert_eq!(
                        after.credential_material_fingerprint,
                        before.credential_material_fingerprint
                    );
                    assert_eq!(after.expires_at, before.expires_at);
                } else {
                    assert_eq!(after, &before, "{label}/{name}: no state changes");
                }
            }
        }
    }

    // P0 Dogma Invariant 1, FOLD 2: the OAuth-login cached-vs-refresh
    // disposition is now owned by the AuthMachine
    // `ResolveOAuthLoginCredentialDisposition` classifier. This test pins EXACT
    // behavioral parity with the prior provider-runtime shell composite
    // (`lifecycle == Authorized && primary_secret.is_some() && !force_refresh`
    // use-cached; else `refresh_allowed ? begin-refresh : Err(RefreshRequired)`)
    // for every combination of phase, persisted-secret presence, force_refresh,
    // and refresh_allowed — including the four required cases (cached-use;
    // force_refresh -> refresh; lifecycle RefreshRequired -> refresh;
    // refresh-not-allowed -> Err).
    #[test]
    fn oauth_login_credential_disposition_matches_legacy_composite() {
        use meerkat_core::handles::CredentialUseDisposition as Disp;
        use meerkat_core::handles::OAuthLoginCredentialFacts;

        // Drive a lease into each lifecycle phase and return its handle/key. The
        // machine's own `credential_present` is true in all of these (acquired
        // leases carry a published credential), exactly as in production where
        // the provider composite is only reached for credential-bearing leases.
        fn lease_in_phase(
            phase: AuthLeasePhase,
            binding: &str,
        ) -> (RuntimeAuthLeaseHandle, LeaseKey) {
            let h = RuntimeAuthLeaseHandle::new();
            let k = lease("dev", binding);
            h.acquire_lease(&k, 1_800_000_000).unwrap();
            match phase {
                AuthLeasePhase::Valid => {}
                AuthLeasePhase::Expiring => h.mark_expiring(&k).unwrap(),
                AuthLeasePhase::Expired => {
                    h.observe_credential_freshness(&k, 1_800_000_001, 60)
                        .unwrap();
                }
                AuthLeasePhase::Refreshing => h.begin_refresh(&k).unwrap(),
                AuthLeasePhase::ReauthRequired => h.mark_reauth_required(&k).unwrap(),
                AuthLeasePhase::Released => h.release_lease(&k).unwrap(),
            }
            (h, k)
        }

        let phases = [
            AuthLeasePhase::Valid,
            AuthLeasePhase::Expiring,
            AuthLeasePhase::Expired,
            AuthLeasePhase::Refreshing,
            AuthLeasePhase::ReauthRequired,
            AuthLeasePhase::Released,
        ];
        let mut counter = 0u32;
        for phase in phases {
            for credential_present in [false, true] {
                for force_refresh in [false, true] {
                    for refresh_allowed in [false, true] {
                        counter += 1;
                        let (h, k) = lease_in_phase(phase, &format!("oauthdisp_{counter}"));
                        let got = h
                            .resolve_oauth_login_credential_disposition(
                                &k,
                                OAuthLoginCredentialFacts {
                                    credential_present,
                                    force_refresh,
                                    refresh_allowed,
                                },
                            )
                            .unwrap();

                        // Reference composite: use-cached iff lifecycle==Authorized
                        // (phase Valid with the machine's published credential) AND
                        // a persisted secret is present AND not force-refreshing;
                        // else refresh_allowed ? begin-refresh : refresh-disallowed.
                        let use_cached =
                            phase == AuthLeasePhase::Valid && credential_present && !force_refresh;
                        let expected = if use_cached {
                            Disp::Authorized
                        } else if refresh_allowed {
                            Disp::RefreshRequired
                        } else {
                            Disp::RefreshDisallowed
                        };
                        assert_eq!(
                            got, expected,
                            "phase={phase:?} cred_present={credential_present} \
                             force_refresh={force_refresh} refresh_allowed={refresh_allowed}"
                        );
                    }
                }
            }
        }

        // Unregistered lease -> LeaseAbsent regardless of observations.
        let h = RuntimeAuthLeaseHandle::new();
        let absent = lease("dev", "oauthdisp_absent");
        assert_eq!(
            h.resolve_oauth_login_credential_disposition(
                &absent,
                OAuthLoginCredentialFacts {
                    credential_present: true,
                    force_refresh: false,
                    refresh_allowed: true,
                },
            )
            .unwrap(),
            Disp::LeaseAbsent
        );
    }

    #[test]
    fn observe_credential_freshness_marks_expired_through_authmachine() {
        let h = RuntimeAuthLeaseHandle::new();
        let k = lease("dev", "expired_openai");

        h.acquire_lease(&k, 1_800_000_000).unwrap();
        h.observe_credential_freshness(&k, 1_800_000_001, 60)
            .unwrap();

        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::Expired));
        h.begin_refresh(&k).unwrap();
        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::Refreshing));
    }

    #[test]
    fn refresh_failed_permanent_routes_to_reauth() {
        let h = RuntimeAuthLeaseHandle::new();
        let k = lease("dev", "default_google");

        h.acquire_lease(&k, 1_800_000_000).unwrap();
        h.begin_refresh(&k).unwrap();
        let before = h.snapshot(&k);
        let disposition = h
            .resolve_refresh_failure_disposition(
                &k,
                RefreshFailureObservation::oauth_error_code("invalid_grant"),
            )
            .unwrap();

        assert_eq!(
            disposition,
            meerkat_core::auth::RefreshFailureDisposition::ReauthRequired
        );
        assert_eq!(
            h.snapshot(&k),
            before,
            "the generated classifier must be read-only before durable cleanup"
        );
        let transition = h
            .refresh_failed(&k, RefreshFailureObservation::local_credential_unusable())
            .unwrap();

        assert_eq!(transition.lease_key(), &k);
        assert_eq!(transition.phase(), AuthLeasePhase::ReauthRequired);
        assert_eq!(transition.generation(), h.snapshot(&k).generation);
        assert_eq!(
            transition.credential_published_at_millis(),
            h.snapshot(&k).credential_published_at_millis
        );
        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::ReauthRequired));
    }

    /// A token endpoint's refusal of the refresh token itself
    /// (`bad_refresh_token`) is a permanent refresh failure, as the other
    /// refusal codes the classifier lists are. A code it does not list stays
    /// transient. The verdict changes nothing.
    #[test]
    fn a_refused_refresh_token_is_a_permanent_refresh_failure() {
        let h = RuntimeAuthLeaseHandle::new();
        let k = lease("dev", "refused_refresh_token");

        h.acquire_lease(&k, 1_800_000_000).unwrap();
        h.begin_refresh(&k).unwrap();
        let before = h.snapshot(&k);
        assert_eq!(
            h.resolve_refresh_failure_disposition(
                &k,
                RefreshFailureObservation::oauth_error_code("a_code_the_lifecycle_does_not_list"),
            )
            .unwrap(),
            meerkat_core::auth::RefreshFailureDisposition::Transient,
            "control: a code the classifier does not list stays transient"
        );
        assert_eq!(
            h.resolve_refresh_failure_disposition(
                &k,
                RefreshFailureObservation::oauth_error_code("invalid_grant"),
            )
            .unwrap(),
            meerkat_core::auth::RefreshFailureDisposition::ReauthRequired,
            "control: a listed refusal is permanent"
        );
        assert_eq!(
            h.resolve_refresh_failure_disposition(
                &k,
                RefreshFailureObservation::oauth_error_code("bad_refresh_token"),
            )
            .unwrap(),
            meerkat_core::auth::RefreshFailureDisposition::ReauthRequired,
            "a refused refresh token is permanent"
        );
        assert_eq!(h.snapshot(&k), before, "the verdict changes nothing");
    }

    #[test]
    fn refresh_failed_transient_routes_to_expiring() {
        let h = RuntimeAuthLeaseHandle::new();
        let k = lease("dev", "foo");

        h.acquire_lease(&k, 1_800_000_000).unwrap();
        h.begin_refresh(&k).unwrap();
        let before = h.snapshot(&k);
        let disposition = h
            .resolve_refresh_failure_disposition(&k, RefreshFailureObservation::transient())
            .unwrap();

        assert_eq!(
            disposition,
            meerkat_core::auth::RefreshFailureDisposition::Transient
        );
        assert_eq!(
            h.snapshot(&k),
            before,
            "the generated classifier must be read-only before lifecycle commit"
        );
        let transition = h
            .refresh_failed(&k, RefreshFailureObservation::transient())
            .unwrap();

        assert_eq!(transition.lease_key(), &k);
        assert_eq!(transition.phase(), AuthLeasePhase::Expiring);
        assert_eq!(transition.generation(), h.snapshot(&k).generation);
        assert_eq!(
            transition.credential_published_at_millis(),
            h.snapshot(&k).credential_published_at_millis
        );
        assert_eq!(h.snapshot(&k).phase, Some(AuthLeasePhase::Expiring));
    }

    #[test]
    fn transient_refresh_failure_preserves_credential_marker_generation() {
        let h = RuntimeAuthLeaseHandle::new();
        let k = lease("dev", "retryable_refresh");

        h.acquire_lease(&k, 1_800_000_000).unwrap();
        let before = h.snapshot(&k);
        h.begin_refresh(&k).unwrap();
        h.refresh_failed(&k, RefreshFailureObservation::transient())
            .unwrap();
        let after = h.snapshot(&k);

        assert_eq!(after.phase, Some(AuthLeasePhase::Expiring));
        assert_eq!(after.expires_at, before.expires_at);
        assert_eq!(after.generation, before.generation);
        assert_eq!(
            after.credential_published_at_millis,
            before.credential_published_at_millis
        );
    }

    #[test]
    fn snapshot_for_unknown_binding_is_none() {
        let h = RuntimeAuthLeaseHandle::new();
        let snap = h.snapshot(&lease("dev", "never_registered"));
        assert!(snap.phase.is_none());
        assert!(snap.expires_at.is_none());
    }

    #[test]
    fn mark_expiring_before_acquire_errors() {
        let h = RuntimeAuthLeaseHandle::new();
        let err = h.mark_expiring(&lease("dev", "ghost")).unwrap_err();
        assert_eq!(err.context, "AuthLeaseHandle::mark_expiring");
    }

    #[test]
    fn release_before_acquire_is_idempotent() {
        let h = RuntimeAuthLeaseHandle::new();
        let key = lease("dev", "ghost");

        h.release_lease(&key).unwrap();

        let snap = h.snapshot(&key);
        assert!(snap.phase.is_none());
        assert!(snap.expires_at.is_none());
    }

    #[test]
    fn release_does_not_remove_concurrent_reacquire() {
        let h = RuntimeAuthLeaseHandle::new();
        // A key no other row uses. The release asks for the process-wide
        // lifecycle guard of its lease and answers busy while another holder
        // has it, and the hook below runs for every release in the process.
        let key = lease("dev", "release_meets_reacquire");
        h.acquire_lease(&key, 1_800_000_000).unwrap();

        let acquire_handle = h.clone();
        let acquire_key = key.clone();
        let hook_key = key.clone();
        let acquired_generation = Arc::new(Mutex::new(None));
        let hook_generation = Arc::clone(&acquired_generation);
        let _hook_guard =
            install_release_after_accept_hook_for_test(Arc::new(move |released_key| {
                if released_key != &hook_key {
                    return;
                }
                let generation = acquire_handle
                    .acquire_lease(&acquire_key, 1_800_000_000)
                    .unwrap()
                    .generation();
                *hook_generation.lock().unwrap() = Some(generation);
            }));

        h.release_lease(&key).unwrap();

        let acquired_generation = acquired_generation
            .lock()
            .unwrap()
            .expect("release hook should reacquire the lease");

        let snap = h.snapshot(&key);
        assert_eq!(
            snap.phase,
            Some(AuthLeasePhase::Valid),
            "accepted reacquire generation {acquired_generation} must remain visible after release completes; snapshot was {snap:?}"
        );
        assert_eq!(snap.expires_at, Some(1_800_000_000));
        assert_eq!(snap.generation, acquired_generation);
    }

    #[cfg(not(target_arch = "wasm32"))]
    struct FailingReleaseObserver;

    #[cfg(not(target_arch = "wasm32"))]
    impl AuthLeaseReleaseObserver for FailingReleaseObserver {
        fn auth_lease_released(
            &self,
            _released: &ReleasedOAuthFlows,
        ) -> Result<(), DslTransitionError> {
            Err(DslTransitionError::no_matching(
                "test_release_observer",
                "injected release observer failure",
            ))
        }
    }

    /// An observer fault aborts the release BEFORE the authoritative Release
    /// transition: the typed fault propagates and the original live lease is
    /// untouched — no transition happened, so there is nothing to restore.
    /// (Regression pin for the deleted post-transition restore arm, which
    /// could resurrect a live lease over a credential the token-clear flow
    /// was destroying.)
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn release_observer_failure_aborts_release_fail_closed() {
        let h = RuntimeAuthLeaseHandle::new();
        let key = lease("dev", "staged_failure");
        let acquired = h.acquire_lease(&key, 1_800_000_000).unwrap();

        let observer: Arc<dyn AuthLeaseReleaseObserver> = Arc::new(FailingReleaseObserver);
        h.add_release_observer(Arc::downgrade(&observer));

        // The after-accept hook must NOT fire: the release aborts before the
        // Release transition is ever applied.
        let hook_key = key.clone();
        let hook_fired = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let hook_fired_flag = Arc::clone(&hook_fired);
        let _hook_guard =
            install_release_after_accept_hook_for_test(Arc::new(move |released_key| {
                if released_key == &hook_key {
                    hook_fired_flag.store(true, std::sync::atomic::Ordering::Release);
                }
            }));

        let err = h
            .release_lease(&key)
            .expect_err("observer fault must surface typed");
        assert!(
            err.to_string()
                .contains("injected release observer failure"),
            "typed fault must carry the observer failure, got: {err}"
        );
        assert!(
            !hook_fired.load(std::sync::atomic::Ordering::Acquire),
            "Release transition must not be applied when an observer faulted"
        );

        // Fail-closed: the original lease is fully intact and retryable.
        let snap = h.snapshot(&key);
        assert_eq!(snap.phase, Some(AuthLeasePhase::Valid));
        assert_eq!(snap.expires_at, Some(1_800_000_000));
        assert!(snap.credential_present);
        assert_eq!(snap.generation, acquired.generation());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn oauth_global_capacity_rejection_comes_from_generated_authority() {
        let h = RuntimeAuthLeaseHandle::new();
        let first = AuthCredentialIdentity::from_auth_binding(&auth_binding("dev", "oauth_a"));
        let second = AuthCredentialIdentity::from_auth_binding(&auth_binding("dev", "oauth_b"));

        h.apply_oauth_input(
            &first,
            auth_dsl::AuthMachineInput::AdmitOAuthBrowserFlow {
                flow_id: "first".to_string(),
                provider: "provider".to_string(),
                redirect_uri: "http://localhost/first".to_string(),
                expires_at_millis: 1_900_000_000,
                max_outstanding_flows: 1,
                observed_global_outstanding_flows: u64::MAX,
            },
            "test_admit_oauth_browser_flow",
            true,
        )
        .unwrap();

        let err = h
            .apply_oauth_input(
                &second,
                auth_dsl::AuthMachineInput::AdmitOAuthBrowserFlow {
                    flow_id: "second".to_string(),
                    provider: "provider".to_string(),
                    redirect_uri: "http://localhost/second".to_string(),
                    expires_at_millis: 1_900_000_000,
                    max_outstanding_flows: 1,
                    observed_global_outstanding_flows: 0,
                },
                "test_admit_oauth_browser_flow",
                true,
            )
            .unwrap_err();

        assert!(
            err.is_guard_rejected(),
            "expected generated guard rejection: {err:?}"
        );
        assert_eq!(err.context, "test_admit_oauth_browser_flow");
        assert!(
            err.reason.contains("AdmitOAuthBrowserFlow"),
            "guard rejection should come from the generated AuthMachine transition: {err:?}"
        );
        assert!(h.has_oauth_browser_flow_for_test(&first, "first"));
        assert!(!h.has_oauth_browser_flow_for_test(&second, "second"));
    }

    #[test]
    fn restore_oauth_missing_payload_rejected_by_generated_authority() {
        let mut registry = AuthLeaseRegistry::default();
        let key = lease("dev", "restore_missing_provider");
        let mut state = empty_auth_state();
        state.lifecycle_phase = auth_dsl::AuthLifecyclePhase::ReauthRequired;
        state
            .oauth_browser_flow_ids
            .insert("browser-flow".to_string());
        state.oauth_browser_flow_redirect_uris.insert(
            "browser-flow".to_string(),
            "http://localhost/callback".to_string(),
        );
        state
            .oauth_browser_flow_expires_at_millis
            .insert("browser-flow".to_string(), 1_900_000_000);
        state.oauth_outstanding_flow_count = 1;

        let err = restore_state_to_registry(
            &mut registry,
            &key,
            &state,
            "test_restore_oauth_missing_payload",
        )
        .unwrap_err();

        assert!(
            err.is_guard_rejected(),
            "missing restored OAuth payload must be rejected by generated guards: {err:?}"
        );
        assert!(
            err.reason.contains("RestoreOAuthBrowserFlow"),
            "rejection should name the generated restore input: {err:?}"
        );
        assert!(!registry.authorities.contains_key(&key));
    }

    #[test]
    fn restore_oauth_orphan_device_poll_rejected_by_generated_authority() {
        let mut registry = AuthLeaseRegistry::default();
        let key = lease("dev", "restore_orphan_poll");
        let mut state = empty_auth_state();
        state.lifecycle_phase = auth_dsl::AuthLifecyclePhase::ReauthRequired;
        state
            .oauth_device_poll_ids
            .insert("orphan-device".to_string());

        let err = restore_state_to_registry(
            &mut registry,
            &key,
            &state,
            "test_restore_oauth_orphan_device_poll",
        )
        .unwrap_err();

        assert!(
            err.is_guard_rejected(),
            "orphan restored OAuth poll must be rejected by generated guards: {err:?}"
        );
        assert!(
            err.reason.contains("RestoreOAuthDevicePoll"),
            "rejection should name the generated restore input: {err:?}"
        );
        assert!(!registry.authorities.contains_key(&key));
    }

    #[test]
    fn restore_released_oauth_membership_reauths_through_generated_authority() {
        let mut registry = AuthLeaseRegistry::default();
        let key = lease("dev", "restore_released_oauth");
        let mut state = empty_auth_state();
        state.lifecycle_phase = auth_dsl::AuthLifecyclePhase::Released;
        state
            .oauth_browser_flow_ids
            .insert("browser-flow".to_string());
        state
            .oauth_browser_flow_providers
            .insert("browser-flow".to_string(), "provider".to_string());
        state.oauth_browser_flow_redirect_uris.insert(
            "browser-flow".to_string(),
            "http://localhost/callback".to_string(),
        );
        state
            .oauth_browser_flow_expires_at_millis
            .insert("browser-flow".to_string(), 1_900_000_000);
        state.oauth_outstanding_flow_count = 1;

        let (phase, transition) = restore_state_to_registry(
            &mut registry,
            &key,
            &state,
            "test_restore_released_oauth_membership",
        )
        .unwrap();

        assert_eq!(phase, AuthLeasePhase::ReauthRequired);
        assert_eq!(transition.phase(), AuthLeasePhase::ReauthRequired);
        let restored = registry.authorities.get(&key).unwrap().state();
        assert_eq!(
            restored.lifecycle_phase,
            auth_dsl::AuthLifecyclePhase::ReauthRequired
        );
        assert!(restored.oauth_browser_flow_ids.contains("browser-flow"));
        assert_eq!(restored.oauth_outstanding_flow_count, 1);
    }

    #[test]
    fn repeated_acquire_updates_existing_lease() {
        let h = RuntimeAuthLeaseHandle::new();
        let key = lease("dev", "default");

        h.acquire_lease(&key, 1_800_000_000).unwrap();
        h.acquire_lease(&key, 1_900_000_000).unwrap();

        let snap = h.snapshot(&key);
        assert_eq!(snap.phase, Some(AuthLeasePhase::Valid));
        assert_eq!(snap.expires_at, Some(1_900_000_000));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn administrative_publication_veto_does_not_enter_normal_acquire_or_refresh() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Veto(AtomicUsize);
        impl AuthLeaseReleaseObserver for Veto {
            fn with_auth_lease_replacement(
                &self,
                _: &LeaseKey,
                _: &mut dyn FnMut() -> Result<AuthLeaseTransition, DslTransitionError>,
            ) -> Result<AuthLeaseTransition, DslTransitionError> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Err(DslTransitionError::no_matching(
                    "native-custody",
                    "controller in use",
                ))
            }
            fn auth_lease_released(
                &self,
                _: &ReleasedOAuthFlows,
            ) -> Result<(), DslTransitionError> {
                Ok(())
            }
        }
        let handle = RuntimeAuthLeaseHandle::new();
        let key = lease("dev", "normal-owner");
        let veto = Arc::new(Veto(AtomicUsize::new(0)));
        let observer: Arc<dyn AuthLeaseReleaseObserver> = veto.clone();
        handle.add_release_observer(Arc::downgrade(&observer));
        handle.acquire_lease(&key, 1_800_000_000).unwrap();
        handle.begin_refresh(&key).unwrap();
        handle
            .complete_refresh(&key, 1_900_000_000, 1_700_000_000)
            .unwrap();
        assert_eq!(
            veto.0.load(Ordering::SeqCst),
            0,
            "ordinary preparation and refresh perform no administration scan"
        );
        let before = handle.snapshot(&key);
        assert!(
            handle
                .acquire_lease_for_credential_publication(&key, u64::MAX)
                .is_err()
        );
        assert_eq!(veto.0.load(Ordering::SeqCst), 1);
        assert_eq!(
            handle.snapshot(&key),
            before,
            "veto precedes lifecycle publication"
        );
        handle.acquire_lease(&key, u64::MAX).unwrap();
        assert_eq!(veto.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn restore_snapshot_preserves_publication_marker_without_lowering_generation() {
        let h = RuntimeAuthLeaseHandle::new();
        let key = lease("dev", "shared");

        h.acquire_lease(&key, 1_800_000_000).unwrap();
        let before = h.snapshot(&key);
        let before_restore = h.capture_auth_lifecycle_restore_snapshot(&key);
        assert_eq!(before.phase, Some(AuthLeasePhase::Valid));
        assert!(before.credential_present);
        assert!(before.credential_published_at_millis.is_some());

        h.acquire_lease(&key, 1_900_000_000).unwrap();
        let advanced = h.snapshot(&key);
        assert!(advanced.generation > before.generation);

        h.restore_auth_lifecycle_snapshot(&before_restore).unwrap();

        let restored = h.snapshot(&key);
        assert_eq!(restored.phase, before.phase);
        assert_eq!(restored.expires_at, before.expires_at);
        assert_eq!(restored.credential_present, before.credential_present);
        assert_eq!(
            restored.credential_published_at_millis,
            before.credential_published_at_millis
        );
        assert_eq!(restored.generation, advanced.generation);
    }

    /// The marker generation a lease records for its current publication: a
    /// durable record adopted below the lease's generation keeps its own, a
    /// rollback restores the captured publication's, and the lease generation
    /// never goes back.
    #[test]
    fn restores_record_the_marker_generation_of_a_publication_below_the_lease() {
        fn apply(
            authority: &mut auth_dsl::AuthMachineAuthority,
            input: auth_dsl::AuthMachineInput,
        ) -> Result<(), auth_dsl::AuthMachineTransitionError> {
            auth_dsl::AuthMachineMutator::apply(authority, input).map(|_| ())
        }
        fn acquire(published_at: u64) -> auth_dsl::AuthMachineInput {
            auth_dsl::AuthMachineInput::Acquire {
                expires_at_ts: Some(100),
                credential_published_at_millis: published_at,
                credential_material_fingerprint: None,
            }
        }
        fn adopt(generation: u64, published_at: u64) -> auth_dsl::AuthMachineInput {
            restore_input_from_lifecycle(
                auth_dsl::AuthLifecyclePhase::Valid,
                Some(100),
                None,
                0,
                true,
                generation,
                Some(published_at),
            )
        }
        fn roll_back_to(
            state: &auth_dsl::AuthMachineState,
            adopted: Option<u64>,
        ) -> auth_dsl::AuthMachineInput {
            restore_credential_lifecycle_snapshot_input(
                Some(state.lifecycle_phase),
                state.expires_at,
                None,
                0,
                state.credential_present,
                state.credential_generation,
                state.credential_published_at_millis,
                false,
                adopted,
                state.released_publication_at_millis,
            )
        }
        let recorded = |authority: &auth_dsl::AuthMachineAuthority| {
            (
                authority.state().credential_generation,
                authority.state().adopted_marker_generation,
            )
        };

        // Two publications of its own: generation 2, no other marker
        // generation.
        let mut lease = auth_dsl::AuthMachineAuthority::new();
        apply(&mut lease, acquire(1)).unwrap();
        apply(&mut lease, acquire(2)).unwrap();
        assert_eq!(recorded(&lease), (2, None));

        // A record another process published at its generation 1 is another
        // publication than the one the lease holds: the lease advances to 3
        // and records the record's 1.
        apply(&mut lease, adopt(1, 3)).unwrap();
        assert_eq!(recorded(&lease), (3, Some(1)));
        let adopted = lease.state().clone();

        // A record at the lease's generation is another publication too:
        // the lease advances past it and records the record's generation.
        // A record above the lease's gives the lease that generation and
        // records none.
        let mut equal =
            auth_dsl::AuthMachineAuthority::recover_from_state(adopted.clone()).unwrap();
        apply(&mut equal, adopt(3, 4)).unwrap();
        assert_eq!(recorded(&equal), (4, Some(3)));
        apply(&mut equal, adopt(6, 5)).unwrap();
        assert_eq!(recorded(&equal), (6, None));

        // A refresh of the adopted publication is the lease's own (4, none);
        // its rollback restores the adopted one under the lease's generation.
        apply(&mut lease, auth_dsl::AuthMachineInput::BeginRefresh).unwrap();
        apply(
            &mut lease,
            auth_dsl::AuthMachineInput::CompleteRefresh {
                new_expires_at: Some(200),
                now_ts: 10,
                credential_published_at_millis: 6,
            },
        )
        .unwrap();
        assert_eq!(recorded(&lease), (4, None));
        apply(&mut lease, roll_back_to(&adopted, Some(1))).unwrap();
        assert_eq!(recorded(&lease), (4, Some(1)));
        assert_eq!(lease.state().credential_published_at_millis, Some(3));

        // A rollback of a publication the lease made at a generation it has
        // since passed records that publication's generation too.
        let mut own = auth_dsl::AuthMachineAuthority::new();
        apply(&mut own, acquire(1)).unwrap();
        let captured = own.state().clone();
        apply(&mut own, acquire(2)).unwrap();
        apply(&mut own, roll_back_to(&captured, None)).unwrap();
        assert_eq!(recorded(&own), (2, Some(1)));

        // A captured marker generation must be below the captured generation.
        let mut refused =
            auth_dsl::AuthMachineAuthority::recover_from_state(adopted.clone()).unwrap();
        assert!(apply(&mut refused, roll_back_to(&adopted, Some(3))).is_err());
        assert_eq!(recorded(&refused), (3, Some(1)));

        // A publication of its own, and a release, record none.
        let mut published =
            auth_dsl::AuthMachineAuthority::recover_from_state(adopted.clone()).unwrap();
        apply(&mut published, acquire(7)).unwrap();
        assert_eq!(recorded(&published), (4, None));
        let mut released = auth_dsl::AuthMachineAuthority::recover_from_state(adopted).unwrap();
        apply(
            &mut released,
            auth_dsl::AuthMachineInput::ReleaseCredentialLifecycle,
        )
        .unwrap();
        assert_eq!(recorded(&released), (3, None));
    }

    /// The publication time a lease keeps after withdrawing its credential:
    /// a release or a clear while a credential is held records it, a release
    /// with none held keeps it, a publication or a restore with a credential
    /// clears it, and a rollback to a captured snapshot with no credential
    /// restores the captured one.
    #[test]
    fn releases_keep_the_withdrawn_publication_time_until_a_publication() {
        fn apply(
            authority: &mut auth_dsl::AuthMachineAuthority,
            input: auth_dsl::AuthMachineInput,
        ) {
            auth_dsl::AuthMachineMutator::apply(authority, input).expect("scenario input applies");
        }
        fn acquire(published_at: u64) -> auth_dsl::AuthMachineInput {
            auth_dsl::AuthMachineInput::Acquire {
                expires_at_ts: Some(100),
                credential_published_at_millis: published_at,
                credential_material_fingerprint: None,
            }
        }
        let bound = |authority: &auth_dsl::AuthMachineAuthority| {
            (
                authority.state().credential_present,
                authority.state().released_publication_at_millis,
            )
        };

        // A release while a credential is held records its publication time;
        // a release with none held keeps it.
        let mut lease = auth_dsl::AuthMachineAuthority::new();
        apply(&mut lease, acquire(7));
        assert_eq!(bound(&lease), (true, None));
        apply(
            &mut lease,
            auth_dsl::AuthMachineInput::ReleaseCredentialLifecycle,
        );
        assert_eq!(bound(&lease), (false, Some(7)));
        let released = lease.state().clone();
        apply(&mut lease, auth_dsl::AuthMachineInput::BeginRelease);
        apply(&mut lease, auth_dsl::AuthMachineInput::Release);
        assert_eq!(
            bound(&lease),
            (false, Some(7)),
            "a repeated release keeps the bound"
        );

        // A clear while a credential is held records it too.
        let mut cleared = auth_dsl::AuthMachineAuthority::new();
        apply(&mut cleared, acquire(9));
        apply(
            &mut cleared,
            auth_dsl::AuthMachineInput::ClearCredentialLifecycle,
        );
        assert_eq!(bound(&cleared), (false, Some(9)));

        // A restore of a record with a credential clears it.
        let mut restored =
            auth_dsl::AuthMachineAuthority::recover_from_state(released.clone()).unwrap();
        apply(
            &mut restored,
            restore_input_from_lifecycle(
                auth_dsl::AuthLifecyclePhase::Valid,
                Some(100),
                None,
                0,
                true,
                1,
                Some(8),
            ),
        );
        assert_eq!(bound(&restored), (true, None));

        // A publication clears it; a rollback to the captured released
        // snapshot restores the captured bound.
        let mut login =
            auth_dsl::AuthMachineAuthority::recover_from_state(released.clone()).unwrap();
        apply(&mut login, acquire(10));
        assert_eq!(bound(&login), (true, None));
        apply(
            &mut login,
            auth_dsl::AuthMachineInput::ReleaseCredentialLifecycle,
        );
        apply(
            &mut login,
            restore_credential_lifecycle_snapshot_input(
                None,
                None,
                None,
                0,
                false,
                released.credential_generation,
                None,
                false,
                None,
                released.released_publication_at_millis,
            ),
        );
        assert_eq!(bound(&login), (false, Some(7)));
    }

    #[test]
    fn restore_empty_zero_generation_snapshot_releases_through_generated_authority() {
        let h = RuntimeAuthLeaseHandle::new();
        let key = lease("dev", "shared");
        let empty = h.capture_auth_lifecycle_restore_snapshot(&key);
        h.acquire_lease(&key, 1_800_000_000).unwrap();
        let acquired_generation = h.snapshot(&key).generation;
        assert!(acquired_generation > empty.snapshot().generation);

        h.restore_auth_lifecycle_snapshot(&empty).unwrap();

        let restored = h.snapshot(&key);
        assert_eq!(restored.phase, None);
        assert_eq!(restored.expires_at, None);
        assert!(!restored.credential_present);
        assert_eq!(restored.generation, acquired_generation);
        assert_eq!(restored.credential_published_at_millis, None);
    }

    #[test]
    fn restore_snapshot_rejects_capture_from_different_runtime_handle() {
        let first = RuntimeAuthLeaseHandle::new();
        let second = RuntimeAuthLeaseHandle::new();
        let key = lease("dev", "shared");
        first.acquire_lease(&key, 1_800_000_000).unwrap();
        let captured = first.capture_auth_lifecycle_restore_snapshot(&key);

        let err = second
            .restore_auth_lifecycle_snapshot(&captured)
            .unwrap_err();

        assert_eq!(
            err.context,
            "AuthLeaseHandle::restore_auth_lifecycle_snapshot"
        );
        assert!(
            err.reason.contains("this RuntimeAuthLeaseHandle"),
            "restore must reject snapshots captured from a different runtime handle: {err:?}"
        );
        assert_eq!(second.snapshot(&key).phase, None);
    }

    #[tokio::test]
    async fn restore_published_credential_lifecycle_uses_generated_authority() {
        struct SingleTokenStore {
            key: meerkat_core::auth::TokenKey,
            tokens: meerkat_core::auth::PersistedTokens,
        }

        #[async_trait::async_trait]
        impl meerkat_core::auth::TokenStore for SingleTokenStore {
            async fn load(
                &self,
                key: &meerkat_core::auth::TokenKey,
            ) -> Result<
                Option<meerkat_core::auth::PersistedTokens>,
                meerkat_core::auth::TokenStoreError,
            > {
                Ok((key == &self.key).then(|| self.tokens.clone()))
            }

            async fn save(
                &self,
                _fence: &meerkat_core::AdmissionGuard,
                _key: &meerkat_core::auth::TokenKey,
                _tokens: &meerkat_core::auth::PersistedTokens,
            ) -> Result<(), meerkat_core::auth::TokenStoreError> {
                Ok(())
            }

            async fn clear(
                &self,
                _fence: &meerkat_core::AdmissionGuard,
                _key: &meerkat_core::auth::TokenKey,
            ) -> Result<(), meerkat_core::auth::TokenStoreError> {
                Ok(())
            }

            async fn list(
                &self,
            ) -> Result<Vec<meerkat_core::auth::TokenKey>, meerkat_core::auth::TokenStoreError>
            {
                Ok(vec![self.key.clone()])
            }

            fn backend_name(&self) -> &'static str {
                "single-token-test"
            }
        }

        let source = Arc::new(RuntimeAuthLeaseHandle::new());
        let restored = Arc::new(RuntimeAuthLeaseHandle::new());
        let generated_restored =
            crate::protocol_auth_lease_lifecycle_publication::generated_auth_lease_handle(
                Arc::clone(&restored),
            )
            .expect("test AuthLeaseHandle must be generated-authority certified");
        // A key no other row uses: the status read below holds the
        // process-wide lifecycle guard of its lease while it restores.
        let key = lease("dev", "restore_published_lifecycle");
        let transition = source.acquire_lease(&key, 1_800_000_000).unwrap();
        let published_at = transition
            .credential_published_at_millis()
            .expect("acquire transition carries publication time");
        let key_for_tokens = key.to_token_key();
        let tokens = meerkat_core::auth::PersistedTokens {
            auth_mode: meerkat_core::auth::PersistedAuthMode::ChatgptOauth,
            primary_secret: Some("access-token".into()),
            refresh_token: Some("refresh-token".into()),
            id_token: None,
            expires_at: Some(
                chrono::DateTime::from_timestamp(transition.expires_at() as i64, 0)
                    .expect("fixture expiry is representable"),
            ),
            last_refresh: None,
            scopes: Vec::new(),
            account_id: None,
            metadata: serde_json::Value::Null,
        };
        let marked = meerkat_core::mark_tokens_lifecycle_published_for_transition(
            &key_for_tokens,
            &tokens,
            &transition,
        )
        .expect("generated transition marks durable publication");

        let auth_binding = match key.credential_identity() {
            AuthCredentialIdentity::Binding(binding) => binding.clone(),
            AuthCredentialIdentity::Account(_) => panic!("test fixture must be binding-backed"),
        };
        let store = SingleTokenStore {
            key: key_for_tokens,
            tokens: marked,
        };
        meerkat_core::rehydrate_marked_tokens_for_status(
            &store,
            &generated_restored,
            &auth_binding,
            meerkat_core::auth::PersistedAuthMode::ChatgptOauth,
            chrono::Utc::now(),
        )
        .await
        .expect("generated marker restores through AuthMachine")
        .expect("marker is present");

        let snapshot = restored.snapshot(&key);
        assert_eq!(snapshot.phase, Some(AuthLeasePhase::Valid));
        assert_eq!(snapshot.expires_at, Some(transition.expires_at()));
        assert_eq!(snapshot.generation, transition.generation());
        assert_eq!(snapshot.credential_published_at_millis, Some(published_at));
        assert!(snapshot.credential_present);
    }

    #[test]
    fn per_binding_isolation() {
        let h = RuntimeAuthLeaseHandle::new();
        let openai = lease("dev", "openai");
        let anthropic = lease("dev", "anthropic");
        h.acquire_lease(&openai, 1_800_000_000).unwrap();
        h.acquire_lease(&anthropic, 1_900_000_000).unwrap();
        h.mark_expiring(&openai).unwrap();

        assert_eq!(h.snapshot(&openai).phase, Some(AuthLeasePhase::Expiring));
        assert_eq!(h.snapshot(&anthropic).phase, Some(AuthLeasePhase::Valid));
        assert_eq!(h.snapshot(&anthropic).expires_at, Some(1_900_000_000));
    }
    /// K7 interleaving pin: the token-clear flow stages the lease release
    /// BEFORE the durable clear commits, and the release itself notifies
    /// observers before its authoritative transition. A release-observer
    /// fault therefore aborts the whole clear fail-closed: the typed fault
    /// surfaces, the durable clear never ran, and the lease is untouched —
    /// no interleaving can produce a live lease over a cleared credential,
    /// and no post-clear lease operation (the old restore arm) exists.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn clear_flow_observer_failure_fails_closed_and_never_clears_durable() {
        use std::sync::Mutex as StdMutex;

        struct RecordingStore {
            tokens: StdMutex<Option<meerkat_core::auth::PersistedTokens>>,
            key: meerkat_core::auth::TokenKey,
            clear_called: std::sync::atomic::AtomicBool,
        }

        #[async_trait::async_trait]
        impl meerkat_core::auth::TokenStore for RecordingStore {
            async fn load(
                &self,
                key: &meerkat_core::auth::TokenKey,
            ) -> Result<
                Option<meerkat_core::auth::PersistedTokens>,
                meerkat_core::auth::TokenStoreError,
            > {
                if key == &self.key {
                    Ok(self.tokens.lock().unwrap().clone())
                } else {
                    Ok(None)
                }
            }

            async fn save(
                &self,
                _fence: &meerkat_core::AdmissionGuard,
                _key: &meerkat_core::auth::TokenKey,
                tokens: &meerkat_core::auth::PersistedTokens,
            ) -> Result<(), meerkat_core::auth::TokenStoreError> {
                *self.tokens.lock().unwrap() = Some(tokens.clone());
                Ok(())
            }

            async fn clear(
                &self,
                _fence: &meerkat_core::AdmissionGuard,
                _key: &meerkat_core::auth::TokenKey,
            ) -> Result<(), meerkat_core::auth::TokenStoreError> {
                self.clear_called
                    .store(true, std::sync::atomic::Ordering::Release);
                *self.tokens.lock().unwrap() = None;
                Ok(())
            }

            async fn list(
                &self,
            ) -> Result<Vec<meerkat_core::auth::TokenKey>, meerkat_core::auth::TokenStoreError>
            {
                Ok(vec![self.key.clone()])
            }

            fn backend_name(&self) -> &'static str {
                "recording-clear-test"
            }
        }

        let handle = Arc::new(RuntimeAuthLeaseHandle::new());
        let generated =
            crate::protocol_auth_lease_lifecycle_publication::generated_auth_lease_handle(
                Arc::clone(&handle),
            )
            .expect("test AuthLeaseHandle must be generated-authority certified");
        let binding = auth_binding("dev", "clear_stage");
        let key = meerkat_core::auth::TokenKey::from_auth_binding(&binding);

        let tokens = meerkat_core::auth::PersistedTokens {
            auth_mode: meerkat_core::auth::PersistedAuthMode::ChatgptOauth,
            primary_secret: Some("access-token".into()),
            refresh_token: Some("refresh-token".into()),
            id_token: None,
            expires_at: None,
            last_refresh: None,
            scopes: Vec::new(),
            account_id: None,
            metadata: serde_json::Value::Null,
        };
        let acquired =
            meerkat_core::publish_token_lifecycle_acquired(&generated, &binding, &tokens)
                .expect("acquire lease");
        let tokens =
            meerkat_core::mark_tokens_lifecycle_published_for_transition(&key, &tokens, &acquired)
                .expect("owned clear validates the actual durable predecessor");
        let before_tokens = tokens.clone();
        let lease_key = meerkat_core::handles::LeaseKey::from_auth_binding(&binding);
        let before_snapshot = handle.snapshot(&lease_key);
        let store = Arc::new(RecordingStore {
            tokens: StdMutex::new(Some(tokens)),
            key: key.clone(),
            clear_called: std::sync::atomic::AtomicBool::new(false),
        });

        let observer: Arc<dyn AuthLeaseReleaseObserver> = Arc::new(FailingReleaseObserver);
        handle.add_release_observer(Arc::downgrade(&observer));

        let err = meerkat_core::clear_tokens_and_publish_lifecycle_released_coordinated(
            meerkat_core::auth::ProviderAuthPersistence::new(
                store.clone(),
                Arc::new(meerkat_auth_core::InMemoryCoordinator::new()),
            ),
            generated.clone(),
            binding.clone(),
        )
        .await
        .expect_err("staged release observer fault must fail the owned clear typed");
        assert!(
            matches!(
                err,
                meerkat_core::auth::CredentialMutationError::AuthLifecycle(_)
            ),
            "expected typed coordinated AuthLifecycle fault, got: {err:?}"
        );

        // The durable clear must never run after a staging fault: fail closed.
        assert!(
            !store
                .clear_called
                .load(std::sync::atomic::Ordering::Acquire),
            "durable clear must not run when release staging faulted"
        );
        assert_eq!(store.tokens.lock().unwrap().as_ref(), Some(&before_tokens));
        assert_eq!(handle.snapshot(&lease_key), before_snapshot);

        // Fail-closed consistency: durable truth still holds the credential
        // and the lease projection still matches it (live) — the clear is
        // retryable; nothing diverged. In particular no interleaving exists
        // where a live lease outlives a CLEARED credential: the durable clear
        // only commits after the release fully succeeded.
        let lease_key = meerkat_core::handles::LeaseKey::from_auth_binding(&binding);
        let snap = handle.snapshot(&lease_key);
        assert_eq!(snap.phase, Some(AuthLeasePhase::Valid));
        assert!(
            snap.credential_present,
            "aborted clear must leave the live lease aligned with the retained durable record, got {snap:?}"
        );
    }

    // --- 0.7.2 disciplined shell inputs (lane L3 auth-release) ---
    //
    // Machine-level pins for the two-phase release drain (D1) and the
    // post-teardown totality of observation/cleanup-shaped OAuth inputs
    // (D2a). These drive the generated authority directly.

    fn apply_machine(
        authority: &mut auth_dsl::AuthMachineAuthority,
        input: auth_dsl::AuthMachineInput,
    ) -> Result<auth_dsl::AuthMachineTransition, auth_dsl::AuthMachineTransitionError> {
        auth_dsl::AuthMachineMutator::apply(authority, input)
    }

    fn admit_browser_flow_input(flow_id: &str) -> auth_dsl::AuthMachineInput {
        auth_dsl::AuthMachineInput::AdmitOAuthBrowserFlow {
            flow_id: flow_id.to_string(),
            provider: "openai-chatgpt".to_string(),
            redirect_uri: "http://127.0.0.1/callback".to_string(),
            expires_at_millis: u64::MAX,
            max_outstanding_flows: 16,
            observed_global_outstanding_flows: 0,
        }
    }

    fn admit_device_flow_input(flow_id: &str) -> auth_dsl::AuthMachineInput {
        auth_dsl::AuthMachineInput::AdmitOAuthDeviceFlow {
            flow_id: flow_id.to_string(),
            provider: "openai-chatgpt".to_string(),
            expires_at_millis: u64::MAX,
            max_outstanding_flows: 16,
            observed_global_outstanding_flows: 0,
        }
    }

    /// D1: release is two-phase. With flows in flight, Release alone is
    /// rejected (drain obligations open); BeginRelease records the draining
    /// intent and emits the typed cancellation obligation carrying exactly
    /// the in-flight membership; the Expire* feedback inputs close the
    /// obligations; only then does Release commit.
    #[test]
    fn begin_release_emits_machine_owned_drain_obligation_and_guards_release() {
        let mut machine = auth_dsl::AuthMachineAuthority::new();
        apply_machine(
            &mut machine,
            auth_dsl::AuthMachineInput::Acquire {
                expires_at_ts: Some(2_000_000_000),
                credential_published_at_millis: 1,
                credential_material_fingerprint: None,
            },
        )
        .expect("acquire");
        apply_machine(&mut machine, admit_browser_flow_input("b-1")).expect("admit browser flow");
        apply_machine(&mut machine, admit_device_flow_input("d-1")).expect("admit device flow");

        // Release with in-flight flows is guard-rejected: the drain
        // obligations are still open.
        let err = apply_machine(&mut machine, auth_dsl::AuthMachineInput::Release)
            .expect_err("Release must not commit while flows are in flight");
        assert!(
            matches!(
                err,
                auth_dsl::AuthMachineTransitionError::GuardRejected { .. }
            ),
            "expected guard rejection, got: {err:?}"
        );

        // BeginRelease enters the draining sub-state and emits the typed
        // cancellation obligation with the exact in-flight membership.
        let transition = apply_machine(&mut machine, auth_dsl::AuthMachineInput::BeginRelease)
            .expect("begin release");
        assert!(machine.state().release_draining);
        let cancel = transition
            .effects()
            .iter()
            .find_map(|effect| match effect {
                auth_dsl::AuthMachineEffect::CancelOAuthFlowsForRelease {
                    browser_flow_ids,
                    device_flow_ids,
                } => Some((browser_flow_ids.clone(), device_flow_ids.clone())),
                _ => None,
            })
            .expect("BeginRelease with in-flight flows must emit CancelOAuthFlowsForRelease");
        assert_eq!(
            cancel.0.iter().collect::<Vec<_>>(),
            vec!["b-1"],
            "cancellation obligation must carry the in-flight browser flow"
        );
        assert_eq!(
            cancel.1.iter().collect::<Vec<_>>(),
            vec!["d-1"],
            "cancellation obligation must carry the in-flight device flow"
        );

        // New admissions are refused while the drain is in flight, so the
        // obligation set cannot grow behind the shell's back.
        let err = apply_machine(&mut machine, admit_browser_flow_input("b-2"))
            .expect_err("admission during release drain must be refused");
        assert!(
            matches!(
                err,
                auth_dsl::AuthMachineTransitionError::GuardRejected { .. }
            ),
            "expected guard rejection, got: {err:?}"
        );

        // Typed terminal cancellation closes each obligation.
        apply_machine(
            &mut machine,
            auth_dsl::AuthMachineInput::ExpireOAuthBrowserFlow {
                flow_id: "b-1".to_string(),
            },
        )
        .expect("terminal browser cancellation");
        apply_machine(
            &mut machine,
            auth_dsl::AuthMachineInput::ExpireOAuthDeviceFlow {
                flow_id: "d-1".to_string(),
            },
        )
        .expect("terminal device cancellation");
        assert_eq!(machine.state().oauth_outstanding_flow_count, 0);

        // All drain obligations closed: Release commits.
        apply_machine(&mut machine, auth_dsl::AuthMachineInput::Release).expect("drained release");
        assert!(matches!(
            machine.state().lifecycle_phase,
            auth_dsl::AuthLifecyclePhase::Released
        ));
        assert!(!machine.state().release_draining);
        assert_eq!(machine.state().oauth_outstanding_flow_count, 0);
        assert!(machine.state().oauth_browser_flow_ids.is_empty());
        assert!(machine.state().oauth_device_flow_ids.is_empty());
    }

    /// D1: with no flows in flight, BeginRelease records the drain intent
    /// without emitting a cancellation obligation, and Release commits
    /// immediately.
    #[test]
    fn begin_release_without_flows_emits_no_drain_obligation() {
        let mut machine = auth_dsl::AuthMachineAuthority::new();
        apply_machine(
            &mut machine,
            auth_dsl::AuthMachineInput::Acquire {
                expires_at_ts: Some(2_000_000_000),
                credential_published_at_millis: 1,
                credential_material_fingerprint: None,
            },
        )
        .expect("acquire");

        let transition = apply_machine(&mut machine, auth_dsl::AuthMachineInput::BeginRelease)
            .expect("begin release");
        assert!(machine.state().release_draining);
        assert!(
            transition.effects().iter().all(|effect| !matches!(
                effect,
                auth_dsl::AuthMachineEffect::CancelOAuthFlowsForRelease { .. }
            )),
            "no cancellation obligation without in-flight flows"
        );

        apply_machine(&mut machine, auth_dsl::AuthMachineInput::Release).expect("release");
        assert!(matches!(
            machine.state().lifecycle_phase,
            auth_dsl::AuthLifecyclePhase::Released
        ));
        assert!(!machine.state().release_draining);
    }

    /// D2a: late poll/prune/compensation arrivals after teardown — Expire*,
    /// durable-admission Confirm, poll Finish, and a release retry — are
    /// accepted as no-ops in Released with zero state change and zero
    /// emitted effects, never a guard rejection (worklist entries 24-30).
    #[test]
    fn post_release_oauth_observation_inputs_are_total_noops() {
        let mut machine = auth_dsl::AuthMachineAuthority::new();
        apply_machine(&mut machine, auth_dsl::AuthMachineInput::Release).expect("release");
        assert!(matches!(
            machine.state().lifecycle_phase,
            auth_dsl::AuthLifecyclePhase::Released
        ));
        let before = machine.state().clone();

        for input in [
            auth_dsl::AuthMachineInput::ExpireOAuthBrowserFlow {
                flow_id: "ghost-browser".to_string(),
            },
            auth_dsl::AuthMachineInput::ExpireOAuthDeviceFlow {
                flow_id: "ghost-device".to_string(),
            },
            auth_dsl::AuthMachineInput::FinishOAuthDevicePoll {
                flow_id: "ghost-poll".to_string(),
            },
            auth_dsl::AuthMachineInput::ConfirmOAuthDurableAdmission {
                observed_global_outstanding_flows: 0,
                max_outstanding_flows: 16,
            },
            auth_dsl::AuthMachineInput::BeginRelease,
        ] {
            let description = format!("{input:?}");
            let transition = apply_machine(&mut machine, input).unwrap_or_else(|err| {
                panic!("`{description}` must be a total no-op in Released, got: {err:?}")
            });
            assert!(
                transition.effects().is_empty(),
                "`{description}` must not emit effects in Released"
            );
            assert_eq!(
                machine.state(),
                &before,
                "`{description}` must not mutate Released state"
            );
        }
    }

    /// D2a: stale expiry/finish observations for flows that are no longer
    /// members are total no-ops in live phases too — a consume or release
    /// drain legitimately removes the flow between a producer's membership
    /// observation and its input delivery.
    #[test]
    fn stale_oauth_cleanup_observations_are_total_noops_in_live_phases() {
        let mut machine = auth_dsl::AuthMachineAuthority::new();
        apply_machine(
            &mut machine,
            auth_dsl::AuthMachineInput::Acquire {
                expires_at_ts: Some(2_000_000_000),
                credential_published_at_millis: 1,
                credential_material_fingerprint: None,
            },
        )
        .expect("acquire");
        apply_machine(&mut machine, admit_browser_flow_input("b-1")).expect("admit browser flow");
        let before = machine.state().clone();

        for input in [
            auth_dsl::AuthMachineInput::ExpireOAuthBrowserFlow {
                flow_id: "ghost-browser".to_string(),
            },
            auth_dsl::AuthMachineInput::ExpireOAuthDeviceFlow {
                flow_id: "ghost-device".to_string(),
            },
            auth_dsl::AuthMachineInput::FinishOAuthDevicePoll {
                flow_id: "ghost-poll".to_string(),
            },
        ] {
            let description = format!("{input:?}");
            apply_machine(&mut machine, input).unwrap_or_else(|err| {
                panic!("stale `{description}` must be a total no-op, got: {err:?}")
            });
            assert_eq!(
                machine.state(),
                &before,
                "stale `{description}` must not mutate live-phase state"
            );
        }

        // The genuine member is still expirable afterwards.
        apply_machine(
            &mut machine,
            auth_dsl::AuthMachineInput::ExpireOAuthBrowserFlow {
                flow_id: "b-1".to_string(),
            },
        )
        .expect("present flow still expires");
        assert_eq!(machine.state().oauth_outstanding_flow_count, 0);
    }

    // These are observer-boundary controls, not a replacement for the native
    // controller-use inventory exercised in local_authorization tests.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn credential_pre_release_veto_preserves_exact_machine_and_vault_for_both_clear_apis() {
        use meerkat_auth_core::auth_store::{EphemeralTokenStore, InMemoryCoordinator};
        use meerkat_core::auth::{
            PersistedTokens, ProviderAuthPersistence, TokenKey, TokenStore, TokenStoreError,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Veto {
            begin: AtomicUsize,
            collect: AtomicUsize,
            notify: AtomicUsize,
        }
        impl AuthLeaseReleaseObserver for Veto {
            fn begin_auth_lease_release<'a>(
                &'a self,
                _: &LeaseKey,
            ) -> Result<Option<Box<dyn AuthLeaseReleasePermit + 'a>>, DslTransitionError>
            {
                self.begin.fetch_add(1, Ordering::SeqCst);
                Err(DslTransitionError::no_matching(
                    "credential_custody_test",
                    "retained controller use",
                ))
            }
            fn oauth_flows_for_release(
                &self,
                key: &LeaseKey,
            ) -> Result<ReleasedOAuthFlows, DslTransitionError> {
                self.collect.fetch_add(1, Ordering::SeqCst);
                Ok(ReleasedOAuthFlows::empty(key.clone()))
            }
            fn auth_lease_released(
                &self,
                _: &ReleasedOAuthFlows,
            ) -> Result<(), DslTransitionError> {
                self.notify.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }
        struct Vault {
            actual: EphemeralTokenStore,
            clears: AtomicUsize,
        }
        #[async_trait::async_trait]
        impl TokenStore for Vault {
            async fn load(
                &self,
                key: &TokenKey,
            ) -> Result<Option<PersistedTokens>, TokenStoreError> {
                self.actual.load(key).await
            }
            async fn save(
                &self,
                fence: &meerkat_core::AdmissionGuard,
                key: &TokenKey,
                tokens: &PersistedTokens,
            ) -> Result<(), TokenStoreError> {
                self.actual.save(fence, key, tokens).await
            }
            async fn clear(
                &self,
                fence: &meerkat_core::AdmissionGuard,
                key: &TokenKey,
            ) -> Result<(), TokenStoreError> {
                self.clears.fetch_add(1, Ordering::SeqCst);
                self.actual.clear(fence, key).await
            }
            async fn list(&self) -> Result<Vec<TokenKey>, TokenStoreError> {
                self.actual.list().await
            }
            fn backend_name(&self) -> &'static str {
                "credential-custody-test"
            }
        }
        for binding_route in [true, false] {
            let raw = Arc::new(RuntimeAuthLeaseHandle::new());
            let handle =
                crate::protocol_auth_lease_lifecycle_publication::generated_auth_lease_handle(
                    raw.clone(),
                )
                .unwrap();
            let binding = auth_binding(
                "credential-pre-veto",
                if binding_route {
                    "owned-binding"
                } else {
                    "owned-account-alias"
                },
            );
            let identity = if binding_route {
                AuthCredentialIdentity::from_auth_binding(&binding)
            } else {
                AuthCredentialIdentity::Account(meerkat_core::CredentialAccountRef {
                    realm: binding.realm.clone(),
                    account: meerkat_core::CredentialAccountId::parse("owned-account").unwrap(),
                })
            };
            let key = TokenKey::from_credential_identity(&identity);
            let lease_key = LeaseKey::from_credential_identity(&identity);
            let tokens = PersistedTokens::api_key("synthetic-pre-release-veto");
            let acquired = meerkat_core::publish_token_lifecycle_acquired_for_identity(
                &handle, &identity, &tokens,
            )
            .unwrap();
            let tokens = meerkat_core::mark_tokens_lifecycle_published_for_transition(
                &key, &tokens, &acquired,
            )
            .unwrap();
            let vault = Arc::new(Vault {
                actual: EphemeralTokenStore::new(),
                clears: AtomicUsize::new(0),
            });
            vault
                .save(&meerkat_core::AdmissionGuard::none(), &key, &tokens)
                .await
                .unwrap();
            let before_bytes = serde_json::to_vec(&vault.load(&key).await.unwrap()).unwrap();
            let before_state = raw
                .machines
                .lock()
                .unwrap()
                .authorities
                .get(&lease_key)
                .unwrap()
                .state()
                .clone();
            let before_snapshot = raw.snapshot(&lease_key);
            let veto = Arc::new(Veto {
                begin: AtomicUsize::new(0),
                collect: AtomicUsize::new(0),
                notify: AtomicUsize::new(0),
            });
            let observer: Arc<dyn AuthLeaseReleaseObserver> = veto.clone();
            raw.add_release_observer(Arc::downgrade(&observer));
            let persistence =
                ProviderAuthPersistence::new(vault.clone(), Arc::new(InMemoryCoordinator::new()));
            let result = if binding_route {
                meerkat_core::clear_tokens_and_publish_lifecycle_released_coordinated(
                    persistence,
                    handle.clone(),
                    binding.clone(),
                )
                .await
            } else {
                assert_ne!(lease_key, LeaseKey::from_auth_binding(&binding));
                meerkat_core::clear_tokens_and_publish_lifecycle_released_coordinated_for_identity(
                    persistence,
                    handle.clone(),
                    identity.clone(),
                )
                .await
            };
            assert!(matches!(
                result,
                Err(meerkat_core::auth::CredentialMutationError::AuthLifecycle(
                    _
                ))
            ));
            assert_eq!(veto.begin.load(Ordering::SeqCst), 1);
            assert_eq!(
                veto.collect.load(Ordering::SeqCst),
                0,
                "no OAuth collection after the pre-release veto"
            );
            assert_eq!(
                veto.notify.load(Ordering::SeqCst),
                0,
                "no OAuth cleanup after the pre-release veto"
            );
            assert_eq!(vault.clears.load(Ordering::SeqCst), 0);
            assert_eq!(
                serde_json::to_vec(&vault.load(&key).await.unwrap()).unwrap(),
                before_bytes
            );
            assert_eq!(raw.snapshot(&lease_key), before_snapshot);
            assert_eq!(
                raw.machines
                    .lock()
                    .unwrap()
                    .authorities
                    .get(&lease_key)
                    .unwrap()
                    .state(),
                &before_state,
                "including release_draining and all OAuth membership, no BeginRelease occurred"
            );
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod credential_freshness_audit_tests {
    use super::*;
    use tracing_subscriber::layer::SubscriberExt;

    #[derive(Debug, Default, PartialEq, Eq)]
    struct AuditRecord {
        action: String,
        from_phase: String,
        to_phase: String,
    }

    impl tracing::field::Visit for AuditRecord {
        fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
            match field.name() {
                "action" => self.action = value.to_owned(),
                "from_phase" => self.from_phase = value.to_owned(),
                "to_phase" => self.to_phase = value.to_owned(),
                _ => {}
            }
        }

        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            if matches!(field.name(), "action" | "from_phase" | "to_phase") {
                self.record_str(field, &format!("{value:?}"));
            }
        }
    }

    #[derive(Clone)]
    struct AuditLayer(Arc<Mutex<Vec<AuditRecord>>>);

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for AuditLayer {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _context: tracing_subscriber::layer::Context<'_, S>,
        ) {
            if event.metadata().target() == "meerkat::auth::audit" {
                let mut record = AuditRecord::default();
                event.record(&mut record);
                self.0.lock().unwrap().push(record);
            }
        }
    }

    #[test]
    fn unchanged_freshness_is_quiet_but_real_lifecycle_changes_remain_observable() {
        use meerkat_core::handles::{CredentialUseDisposition, CredentialUseIntent};

        let records = Arc::new(Mutex::new(Vec::new()));
        let capture = tracing::Dispatch::new(
            tracing_subscriber::Registry::default().with(AuditLayer(Arc::clone(&records))),
        );
        // A second, separately registered Dispatch: with more than one,
        // tracing computes callsite interest from every registered Dispatch
        // rather than from the registering thread's current default.
        let anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
        // An uncaptured emitter on another key reaches the shared audit
        // callsite first, and rebuilds interest, under no subscriber.
        std::thread::spawn(|| {
            tracing::dispatcher::with_default(&tracing::Dispatch::none(), || {
                let owner = RuntimeAuthLeaseHandle::new();
                let key = LeaseKey::new(
                    meerkat_core::RealmId::parse("managed-current-audit").unwrap(),
                    meerkat_core::BindingId::parse("uncaptured-owner").unwrap(),
                    None,
                );
                owner.acquire_lease(&key, 1000).unwrap();
                tracing::callsite::rebuild_interest_cache();
            });
        })
        .join()
        .expect("uncaptured audit emitter must finish");
        tracing::dispatcher::with_default(&capture, || {
            let owner = RuntimeAuthLeaseHandle::new();
            let key = LeaseKey::new(
                meerkat_core::RealmId::parse("managed-current-audit").unwrap(),
                meerkat_core::BindingId::parse("counted-owner").unwrap(),
                None,
            );
            owner.acquire_lease(&key, 1000).unwrap();
            let current = owner.snapshot(&key);
            for now in [100, 200, 300] {
                owner.observe_credential_freshness(&key, now, 60).unwrap();
                assert_eq!(owner.snapshot(&key), current);
                assert_eq!(
                    owner
                        .resolve_credential_use_admission(&key, CredentialUseIntent::UseCredential,)
                        .unwrap(),
                    CredentialUseDisposition::Authorized,
                );
            }
            owner.observe_credential_freshness(&key, 941, 60).unwrap();
            assert_eq!(owner.snapshot(&key).phase, Some(AuthLeasePhase::Expiring));
            owner.observe_credential_freshness(&key, 950, 60).unwrap();
            owner.observe_credential_freshness(&key, 1001, 60).unwrap();
            assert_eq!(owner.snapshot(&key).phase, Some(AuthLeasePhase::Expired));
            owner.observe_credential_freshness(&key, 1002, 60).unwrap();
            owner.begin_refresh(&key).unwrap();
            owner.observe_credential_freshness(&key, 1100, 60).unwrap();
            owner.complete_refresh(&key, 2000, 1100).unwrap();
            owner.observe_credential_freshness(&key, 1200, 60).unwrap();
            let generation = owner.snapshot(&key).generation;
            // Same phase, new actual credential publication: this must still log.
            owner.acquire_lease(&key, 3000).unwrap();
            assert!(owner.snapshot(&key).generation > generation);
            owner.begin_refresh(&key).unwrap();
            owner
                .refresh_failed(&key, RefreshFailureObservation::transient())
                .unwrap();
            owner.mark_reauth_required(&key).unwrap();
            owner.observe_credential_freshness(&key, 1300, 60).unwrap();
            assert_eq!(
                owner
                    .resolve_credential_use_admission(&key, CredentialUseIntent::UseCredential)
                    .unwrap(),
                CredentialUseDisposition::ReauthRequired,
            );
            owner.release_lease(&key).unwrap();
            owner.observe_credential_freshness(&key, 1400, 60).unwrap();
            assert_eq!(
                owner
                    .resolve_credential_use_admission(&key, CredentialUseIntent::UseCredential)
                    .unwrap(),
                CredentialUseDisposition::LeaseAbsent,
            );
        });
        let records = records.lock().unwrap();
        let actions = records
            .iter()
            .map(|record| record.action.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            actions,
            [
                "acquire_lease",
                "observe_credential_freshness",
                "observe_credential_freshness",
                "begin_refresh",
                "complete_refresh",
                "acquire_lease",
                "begin_refresh",
                "refresh_failed",
                "mark_reauth_required",
                "release_lease",
            ],
            "unchanged checks must be quiet; mutation/revocation logs must survive: {records:?}",
        );
        let observed_changes = records
            .iter()
            .filter(|record| record.action == "observe_credential_freshness")
            .map(|record| (record.from_phase.as_str(), record.to_phase.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            observed_changes,
            [("Valid", "Expiring"), ("Expiring", "Expired")]
        );
        drop(anchor);
        drop(capture);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod credential_freshness_boundary_tests {
    use super::*;
    use meerkat_core::handles::{
        AUTH_LEASE_TTL_REFRESH_WINDOW_SECS, CredentialUseDisposition, CredentialUseIntent,
    };

    fn boundary_lease(binding: &str) -> LeaseKey {
        LeaseKey::new(
            meerkat_core::RealmId::parse("freshness-boundary-owner").unwrap(),
            meerkat_core::BindingId::parse(binding).unwrap(),
            None,
        )
    }

    #[test]
    fn zero_window_expires_at_exact_boundary() {
        let owner = RuntimeAuthLeaseHandle::new();
        let key = boundary_lease("zero-window");
        owner.acquire_lease(&key, 1_000).unwrap();

        owner.observe_credential_freshness(&key, 999, 0).unwrap();
        assert_eq!(owner.snapshot(&key).phase, Some(AuthLeasePhase::Valid));
        assert_eq!(
            owner
                .resolve_credential_use_admission(&key, CredentialUseIntent::UseCredential)
                .unwrap(),
            CredentialUseDisposition::Authorized,
        );

        owner.observe_credential_freshness(&key, 1_000, 0).unwrap();
        assert_eq!(
            owner.snapshot(&key).phase,
            Some(AuthLeasePhase::Expired),
            "a zero refresh window cannot extend the actual credential expiry",
        );
        assert_eq!(
            owner
                .resolve_credential_use_admission(&key, CredentialUseIntent::UseCredential)
                .unwrap(),
            CredentialUseDisposition::RefreshRequired,
        );
    }

    #[test]
    fn normal_window_expires_at_exact_boundary() {
        let owner = RuntimeAuthLeaseHandle::new();
        let key = boundary_lease("normal-window");
        owner.acquire_lease(&key, 1_000).unwrap();

        owner
            .observe_credential_freshness(&key, 940, AUTH_LEASE_TTL_REFRESH_WINDOW_SECS)
            .unwrap();
        assert_eq!(owner.snapshot(&key).phase, Some(AuthLeasePhase::Valid));
        assert_eq!(
            owner
                .resolve_credential_use_admission(&key, CredentialUseIntent::UseCredential)
                .unwrap(),
            CredentialUseDisposition::Authorized,
        );

        owner
            .observe_credential_freshness(&key, 1_000, AUTH_LEASE_TTL_REFRESH_WINDOW_SECS)
            .unwrap();
        assert_eq!(owner.snapshot(&key).phase, Some(AuthLeasePhase::Expired));
        assert_eq!(
            owner
                .resolve_credential_use_admission(&key, CredentialUseIntent::UseCredential)
                .unwrap(),
            CredentialUseDisposition::RefreshRequired,
        );
    }
}

#[cfg(test)]
mod obligation_member_feedback_tests {
    #![allow(clippy::expect_used)]
    use crate::auth_machine::dsl::{AuthMachineAuthority, AuthMachineInput, AuthMachineMutator};
    use crate::protocol_auth_release_oauth_flow_drain::{
        ObligationMemberFeedbackError, extract_obligations, submit_expire_o_auth_browser_flow,
    };

    /// The generated drain submitter only accepts feedback naming a flow the
    /// release obligation actually carries.
    #[test]
    fn drain_feedback_must_name_a_flow_the_obligation_carries() {
        let mut authority = AuthMachineAuthority::new();
        AuthMachineMutator::apply(
            &mut authority,
            AuthMachineInput::Acquire {
                expires_at_ts: Some(2),
                credential_published_at_millis: 1,
                credential_material_fingerprint: None,
            },
        )
        .expect("acquire");
        AuthMachineMutator::apply(
            &mut authority,
            AuthMachineInput::AdmitOAuthBrowserFlow {
                flow_id: "flow_1".into(),
                provider: "provider_1".into(),
                redirect_uri: "uri_1".into(),
                expires_at_millis: 2,
                max_outstanding_flows: 1,
                observed_global_outstanding_flows: 0,
            },
        )
        .expect("admit browser flow");
        let transition = AuthMachineMutator::apply(&mut authority, AuthMachineInput::BeginRelease)
            .expect("begin release");
        let obligation = extract_obligations(&transition)
            .into_iter()
            .next()
            .expect("drain obligation");

        let rejected =
            submit_expire_o_auth_browser_flow(&mut authority, obligation.clone(), "flow_2".into());
        assert!(
            matches!(
                rejected,
                Err(ObligationMemberFeedbackError::NotObligationMember {
                    field: "browser_flow_ids"
                })
            ),
            "{rejected:?}"
        );
        submit_expire_o_auth_browser_flow(&mut authority, obligation, "flow_1".into())
            .expect("the obligation's own flow is accepted");
    }
}
