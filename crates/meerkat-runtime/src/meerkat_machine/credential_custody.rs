//! Credential custody joins the existing lease owner to native admission.
//!
//! Lock order: acquire the per-lease guard before normal asynchronous native
//! entry. Native map, session mutation and driver locks follow. A direct driver
//! caller already holds native custody, so it only tries the lease once. Release
//! observers only try native custody for the controller-reference scan. The
//! existing normalized lease guard, not native custody, excludes admission
//! through OAuth cleanup and the generated Release. No native guard spans I/O.
use std::sync::Arc;

use crate::input::Input;
use crate::input_authority::{NativeWorkAuthorizationHost, NativeWorkAuthorizationSlot};
use crate::traits::{ControllerReadinessFailure, RuntimeDriverError};
#[cfg(not(target_arch = "wasm32"))]
use meerkat_core::handles::{CredentialUseDisposition, CredentialUseIntent};
use meerkat_core::handles::{GeneratedAuthLeaseHandle, LeaseKey};

pub(crate) fn unavailable(reason: ControllerReadinessFailure) -> RuntimeDriverError {
    RuntimeDriverError::ControllerReadinessUnavailable { reason }
}

/// One process-only attachment in the existing native authorization slot.
/// The actual machine owns credential selection; policy callbacks cannot choose
/// a second lifecycle owner. A detached driver does not keep the machine alive.
pub(crate) struct NativeWorkAuthorizationAttachment {
    host: Arc<dyn NativeWorkAuthorizationHost>,
    owner: std::sync::Weak<super::MeerkatMachineShared>,
}

impl NativeWorkAuthorizationAttachment {
    pub(crate) fn new(
        host: Arc<dyn NativeWorkAuthorizationHost>,
        owner: &super::MeerkatMachine,
    ) -> Self {
        Self {
            host,
            owner: Arc::downgrade(&owner.shared),
        }
    }

    pub(crate) fn host(&self) -> &Arc<dyn NativeWorkAuthorizationHost> {
        &self.host
    }

    fn credential_authority(&self) -> Result<GeneratedAuthLeaseHandle, RuntimeDriverError> {
        let owner = self
            .owner
            .upgrade()
            .ok_or_else(|| unavailable(ControllerReadinessFailure::AuthorityUnavailable))?;
        owner.require_governed_execution_custody()?;
        let authority = owner
            .auth_lease
            .read()
            .map_err(|_| unavailable(ControllerReadinessFailure::AuthorityUnavailable))?
            .clone();
        Ok(authority)
    }
}

/// What native admission holds for the credential of the controller an
/// input selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CredentialHold {
    /// The route's credential lifecycle: its lease must be Authorized.
    Lease,
    /// Nothing: the route has no credential lifecycle. Its resolved
    /// connection is explicitly authless, or it is the synthetic env-var
    /// default, whose key is the host process's own environment and never
    /// has a lease
    /// ([`meerkat_core::ControllerModelSelection::uses_synthetic_env_default_credential`]).
    NoLifecycle,
}

impl CredentialHold {
    fn of(selection: &meerkat_core::ControllerModelSelection) -> Self {
        if selection.credential_requirement().is_required()
            && !selection.uses_synthetic_env_default_credential()
        {
            Self::Lease
        } else {
            Self::NoLifecycle
        }
    }
}

/// Stack-local custody, not a serializable permission or a reusable admission.
pub(crate) enum NativeCredentialCustody {
    Ungoverned,
    #[cfg(not(target_arch = "wasm32"))]
    Governed {
        guard: meerkat_core::AuthLoginLifecycleGuard,
        host: Arc<dyn NativeWorkAuthorizationHost>,
        authority: GeneratedAuthLeaseHandle,
        input_id: meerkat_core::InputId,
        hold: CredentialHold,
    },
}

/// The governed host, credential authority, lease key and credential hold of
/// the controller an input selects.
type SelectedCredential = (
    Arc<dyn NativeWorkAuthorizationHost>,
    GeneratedAuthLeaseHandle,
    LeaseKey,
    CredentialHold,
);

impl NativeCredentialCustody {
    fn selected(
        slot: &NativeWorkAuthorizationSlot,
        input: &Input,
    ) -> Result<Option<SelectedCredential>, RuntimeDriverError> {
        if slot.get().is_none()
            && input.header().authority_association.is_none()
            && input.header().retained_resume.is_none()
        {
            return Ok(None);
        }
        let host = slot
            .get()
            .ok_or_else(|| unavailable(ControllerReadinessFailure::AuthorityUnavailable))?;
        // A resume of retained work holds the client its governed host
        // supplied; any other governed input holds its ingress client.
        let controller = if let Some(grant) = input.header().retained_resume.as_ref() {
            if input.header().ingress_context.is_some()
                || input.header().authority_association.is_some()
            {
                return Err(crate::input_authority::unavailable());
            }
            grant.verify_submission(input)?;
            &grant.controller_client
        } else {
            let ingress = input
                .header()
                .ingress_context
                .as_ref()
                .ok_or_else(crate::input_authority::unavailable)?;
            ingress.verify_submission(input)?;
            ingress
                .controller_client()
                .ok_or_else(crate::input_authority::unavailable)?
        };
        let key = LeaseKey::from_credential_identity(controller.selection().credential());
        // The hold follows the actual resolved connection's requirement and
        // the factory's env-default route, both projected into the pinned
        // selection. A route held without a lease must still be the live
        // client's exact selection, so a pinned authless or env-default claim
        // cannot outlive its route.
        let hold = CredentialHold::of(controller.selection());
        if hold == CredentialHold::NoLifecycle
            && controller.client().controller_model_selection().as_ref()
                != Some(controller.selection())
        {
            return Err(unavailable(ControllerReadinessFailure::AuthorityChanged));
        }
        let authority = host.credential_authority()?;
        Ok(Some((host.host().clone(), authority, key, hold)))
    }

    pub(crate) async fn acquire(
        slot: &NativeWorkAuthorizationSlot,
        input: &Input,
        _persistent: bool,
    ) -> Result<Self, RuntimeDriverError> {
        let Some((host, authority, key, hold)) = Self::selected(slot, input)? else {
            return Ok(Self::Ungoverned);
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            // Native admission never waits behind an operating-system
            // credential call that holds the lease: it answers busy at once.
            #[cfg(not(test))]
            let guard = meerkat_core::acquire_auth_login_lifecycle_guard_for_unattended(&key).await;
            #[cfg(test)]
            let guard = acquisition_test_observer::observe(
                input.id(),
                meerkat_core::acquire_auth_login_lifecycle_guard_for_unattended(&key),
            )
            .await;
            let guard = guard.ok_or_else(|| unavailable(ControllerReadinessFailure::Busy))?;
            Ok(Self::Governed {
                guard,
                host,
                authority,
                input_id: input.id().clone(),
                hold,
            })
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (host, authority, key, hold);
            Err(unavailable(ControllerReadinessFailure::UnsupportedScope))
        }
    }

    pub(crate) fn try_acquire(
        slot: &NativeWorkAuthorizationSlot,
        input: &Input,
    ) -> Result<Self, RuntimeDriverError> {
        let Some((host, authority, key, hold)) = Self::selected(slot, input)? else {
            return Ok(Self::Ungoverned);
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            let guard = meerkat_core::try_acquire_auth_login_lifecycle_guard(&key)
                .ok_or_else(|| unavailable(ControllerReadinessFailure::Busy))?;
            Ok(Self::Governed {
                guard,
                host,
                authority,
                input_id: input.id().clone(),
                hold,
            })
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (host, authority, key, hold);
            Err(unavailable(ControllerReadinessFailure::UnsupportedScope))
        }
    }

    /// Call only under the actual native admission custody. The guard is held
    /// until the accepted row (or its synchronous rollback) has been published.
    pub(crate) fn validate(
        &self,
        slot: &NativeWorkAuthorizationSlot,
        input: &Input,
    ) -> Result<(), RuntimeDriverError> {
        match self {
            Self::Ungoverned
                if slot.get().is_none()
                    && input.header().authority_association.is_none()
                    && input.header().retained_resume.is_none() =>
            {
                Ok(())
            }
            Self::Ungoverned => Err(unavailable(ControllerReadinessFailure::AuthorityChanged)),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Governed {
                guard,
                host,
                authority,
                input_id,
                hold,
            } => {
                let Some((current_host, current_authority, current_key, current_hold)) =
                    Self::selected(slot, input)?
                else {
                    return Err(unavailable(ControllerReadinessFailure::AuthorityChanged));
                };
                if input_id != input.id()
                    || !Arc::ptr_eq(host, &current_host)
                    || !Arc::ptr_eq(&authority.clone_handle(), &current_authority.clone_handle())
                    || guard.lease_key() != &current_key
                    || *hold != current_hold
                {
                    return Err(unavailable(ControllerReadinessFailure::AuthorityChanged));
                }
                // An explicitly authless route and the env-var default have no
                // credential lifecycle to hold: their resolver published no
                // lease and none is synthesized. The host, selection, grant
                // and input checks above and in native admission still apply.
                if current_hold == CredentialHold::NoLifecycle {
                    return Ok(());
                }
                let disposition = authority
                    .resolve_credential_use_admission(
                        &current_key,
                        CredentialUseIntent::HoldAuthority,
                    )
                    .map_err(|_| unavailable(ControllerReadinessFailure::AuthorityUnavailable))?;
                if disposition != CredentialUseDisposition::Authorized {
                    return Err(unavailable(
                        ControllerReadinessFailure::CredentialUnusable { disposition },
                    ));
                }
                Ok(())
            }
        }
    }
}

impl super::MeerkatMachine {
    /// Ordinary Ready admission keeps the existing no-await custody handoff.
    /// Only RefreshRequired enters this separate, caller-authenticated cold path.
    pub(super) async fn acquire_prepared_input_credential(
        &self,
        session_id: &meerkat_core::SessionId,
        input: &Input,
        spawner: &super::MachineCleanupTaskSpawner,
    ) -> Result<NativeCredentialCustody, RuntimeDriverError> {
        let custody = NativeCredentialCustody::acquire(
            &self.native_work_authorization_host,
            input,
            self.store.is_some(),
        )
        .await?;
        let readiness = custody.validate(&self.native_work_authorization_host, input);
        #[cfg(not(target_arch = "wasm32"))]
        if matches!(
            &readiness,
            Err(RuntimeDriverError::ControllerReadinessUnavailable {
                reason: ControllerReadinessFailure::CredentialUnusable {
                    disposition: CredentialUseDisposition::RefreshRequired,
                },
            })
        ) {
            // Existing lock order: lease, current session mutation gate, driver.
            // Direct driver callers only try the lease and cannot wait on it.
            let controller = {
                let driver = {
                    let sessions = self.sessions.read().await;
                    sessions
                        .get(session_id)
                        .ok_or(RuntimeDriverError::NotReady {
                            state: crate::runtime_state::RuntimeState::Destroyed,
                        })?
                        .driver
                        .clone()
                };
                let _gate = self
                    .lock_current_session_driver_gate(session_id, &driver)
                    .await?;
                let driver = driver.lock().await;
                driver.authenticate_work(input)?;
                // Recheck the actual slot/classifier after waiting for native
                // custody. Only this exact refreshable owner may cause I/O.
                match custody.validate(&self.native_work_authorization_host, input) {
                    Ok(()) => return Ok(custody),
                    Err(RuntimeDriverError::ControllerReadinessUnavailable {
                        reason:
                            ControllerReadinessFailure::CredentialUnusable {
                                disposition: CredentialUseDisposition::RefreshRequired,
                            },
                    }) => {}
                    Err(error) => return Err(error),
                }
                match input.header().retained_resume.as_ref() {
                    Some(grant) => grant.controller_client.clone(),
                    None => input
                        .header()
                        .ingress_context
                        .as_ref()
                        .and_then(|ingress| ingress.controller_client())
                        .cloned()
                        .ok_or_else(crate::input_authority::unavailable)?,
                }
            };
            // No native or lease guard crosses HTTP. Retain the actual owner
            // through maintenance even if its waiting caller goes away. Input
            // admission remains in that caller until final custody is handed off.
            drop(custody);
            let owner = self.clone();
            spawner
                .spawn(async move {
                    let _owner = owner;
                    controller
                        .prepare_controller_credential()
                        .await
                        .map_err(|error| {
                            unavailable(ControllerReadinessFailure::CredentialPreparationFailed {
                                kind: error.kind(),
                            })
                        })
                })
                .await
                .map_err(|_| unavailable(ControllerReadinessFailure::AuthorityUnavailable))??;
            // The unchanged owned admission authenticates current policy and
            // validates this owner again before any generated accept or row write.
            // There is no suspension after this final acquisition returns.
            return NativeCredentialCustody::acquire(
                &self.native_work_authorization_host,
                input,
                self.store.is_some(),
            )
            .await;
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (session_id, spawner);
        readiness?;
        Ok(custody)
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::super::{MeerkatMachine, MeerkatMachineShared};
    use super::*;
    use crate::handles::{AuthLeaseReleaseObserver, AuthLeaseReleasePermit, ReleasedOAuthFlows};
    use meerkat_core::handles::DslTransitionError;
    use std::sync::Weak;

    struct NativeCredentialReleaseObserver {
        machine: Weak<MeerkatMachineShared>,
    }

    impl AuthLeaseReleaseObserver for NativeCredentialReleaseObserver {
        fn with_auth_lease_replacement(
            &self,
            key: &LeaseKey,
            operation: &mut dyn FnMut() -> Result<
                meerkat_core::handles::AuthLeaseTransition,
                DslTransitionError,
            >,
        ) -> Result<meerkat_core::handles::AuthLeaseTransition, DslTransitionError> {
            let Some(machine) = self.machine.upgrade() else {
                return operation();
            };
            let machine = MeerkatMachine { shared: machine };
            let custody = machine
                .try_controller_custody_for_readiness()
                .map_err(release_error)?;
            if custody
                .references_credential(Some(key))
                .map_err(release_error)?
            {
                return Err(release_error(RuntimeDriverError::ControllerInUse));
            }
            // Native admission and the durable writer remain excluded through
            // actual lifecycle publication. The coordinated token mutation's
            // normalized lease guard then spans its separate durable token I/O.
            let result = operation();
            drop(custody);
            result
        }

        fn begin_auth_lease_release<'a>(
            &'a self,
            key: &LeaseKey,
        ) -> Result<Option<Box<dyn AuthLeaseReleasePermit + 'a>>, DslTransitionError> {
            // Once the actual owner is gone it cannot admit or run work. Old
            // exported handles do not keep a second native owner alive.
            let Some(machine) = self.machine.upgrade() else {
                return Ok(None);
            };
            let machine = MeerkatMachine { shared: machine };
            let custody = machine
                .try_controller_custody_for_readiness()
                .map_err(release_error)?;
            if custody
                .references_credential(Some(key))
                .map_err(release_error)?
            {
                return Err(release_error(RuntimeDriverError::ControllerInUse));
            }
            // Full release already owns this exact normalized lease. The
            // persistent scan retains BEGIN IMMEDIATE through the reference
            // decision; the governed execution claim excludes other native
            // owners after it drops. All
            // supported admission paths must acquire it before publishing a row.
            // Returning no native permit keeps unrelated sessions out of OAuth I/O.
            Ok(None)
        }
        fn auth_lease_released(&self, _: &ReleasedOAuthFlows) -> Result<(), DslTransitionError> {
            Ok(())
        }
    }

    fn release_error(error: RuntimeDriverError) -> DslTransitionError {
        let context = match &error {
            RuntimeDriverError::ControllerInUse => "NativeControllerCredentialRelease::InUse",
            RuntimeDriverError::ControllerReadinessUnavailable {
                reason: ControllerReadinessFailure::Busy,
            } => "NativeControllerCredentialRelease::Busy",
            RuntimeDriverError::ControllerReadinessUnavailable {
                reason: ControllerReadinessFailure::UnsupportedScope,
            } => "NativeControllerCredentialRelease::UnsupportedScope",
            _ => "NativeControllerCredentialRelease::AuthorityUnavailable",
        };
        // The typed readiness cause crosses the auth seam as its own kind, so
        // a caller never classifies a native refusal by its text.
        match error {
            RuntimeDriverError::ControllerReadinessUnavailable { reason } => {
                DslTransitionError::controller_readiness_refused(context, reason, error.to_string())
            }
            error => DslTransitionError::no_matching(context, error.to_string()),
        }
    }

    impl MeerkatMachine {
        pub(crate) fn install_native_credential_observer(&self) -> Result<(), RuntimeDriverError> {
            let observer: Arc<dyn AuthLeaseReleaseObserver> =
                Arc::new(NativeCredentialReleaseObserver {
                    machine: Arc::downgrade(&self.shared),
                });
            let authority = self.generated_auth_lease_handle();
            let actual = (authority.as_handle() as &dyn std::any::Any)
                .downcast_ref::<crate::handles::RuntimeAuthLeaseHandle>()
                .ok_or_else(|| unavailable(ControllerReadinessFailure::AuthorityUnavailable))?;
            actual.add_release_observer(Arc::downgrade(&observer));
            self.credential_release_observer
                .set(observer)
                .map_err(|_| unavailable(ControllerReadinessFailure::AuthorityChanged))
        }

        pub(crate) fn with_credential_authority_replacement(
            &self,
            replacement: &Arc<crate::handles::RuntimeAuthLeaseHandle>,
            publish: impl FnOnce(),
        ) -> Result<(), RuntimeDriverError> {
            if self.store.is_some() {
                // Installing an unscoped clone would leave prior aliases able
                // to mutate the cached owner after execution custody expires.
                return if self.is_installed_credential_owner(replacement) {
                    Ok(())
                } else {
                    Err(unavailable(ControllerReadinessFailure::UnsupportedScope))
                };
            }
            let Some(observer) = self.credential_release_observer.get() else {
                publish();
                return Ok(());
            };
            let replacement_handle: Arc<dyn meerkat_core::handles::AuthLeaseHandle> =
                replacement.clone();
            if Arc::ptr_eq(
                &self.generated_auth_lease_handle().clone_handle(),
                &replacement_handle,
            ) {
                return Ok(());
            }
            let custody = self.try_controller_custody_for_readiness()?;
            if custody.references_credential(None)? {
                return Err(RuntimeDriverError::ControllerInUse);
            }
            // The replacement's actual registry remains locked through install.
            // Transfer of populated owners needs a separate verified host protocol.
            replacement
                .with_empty_authority(|| {
                    replacement.add_release_observer(Arc::downgrade(observer));
                    publish();
                })
                .map_err(unavailable)
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl super::MeerkatMachine {
    pub(crate) fn install_native_credential_observer(&self) -> Result<(), RuntimeDriverError> {
        Err(unavailable(ControllerReadinessFailure::UnsupportedScope))
    }
}

// This observer reads the real acquisition future only in native unit tests.
#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(clippy::expect_used, clippy::panic)]
pub(super) mod acquisition_test_observer;
