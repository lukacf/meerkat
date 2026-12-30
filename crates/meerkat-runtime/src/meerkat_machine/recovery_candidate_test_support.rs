//! Non-shipping, session-scoped fault injection before the real cold-recovery
//! validator. The hook changes a candidate, never the validator or its answer.
//!
//! In particular, finite-routing fields are not present in the durable
//! lifecycle carrier. Injecting them here tests outer recovery-error
//! propagation, not the representability or reachability of durable bytes.
//! Normal lifecycle convergence may already have written before this point.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use meerkat_core::SessionId;

use super::dsl::{MeerkatMachineState, SessionId as MachineSessionId};

type Transform = Box<dyn FnOnce(&mut MeerkatMachineState) + Send>;

#[derive(Debug, Clone)]
#[doc(hidden)]
pub struct RecoveryCandidateObservation {
    pub session_id: SessionId,
    pub before: MeerkatMachineState,
    pub after: MeerkatMachineState,
}

struct Hook {
    session_id: SessionId,
    transform: Mutex<Option<Transform>>,
    observation: Mutex<Option<RecoveryCandidateObservation>>,
}

fn hooks() -> &'static Mutex<HashMap<String, Weak<Hook>>> {
    static HOOKS: OnceLock<Mutex<HashMap<String, Weak<Hook>>>> = OnceLock::new();
    HOOKS.get_or_init(Mutex::default)
}

/// Owns one candidate transformation for one exact session. Dropping an unused
/// hook removes it; a consumed hook cannot transform a retry or another session.
#[doc(hidden)]
#[must_use = "keep the hook alive until the outer recovery request has finished"]
pub struct RecoveryCandidateHook {
    hook: Arc<Hook>,
}

impl RecoveryCandidateHook {
    pub fn install(
        session_id: SessionId,
        transform: impl FnOnce(&mut MeerkatMachineState) + Send + 'static,
    ) -> Result<Self, &'static str> {
        let hook = Arc::new(Hook {
            session_id,
            transform: Mutex::new(Some(Box::new(transform))),
            observation: Mutex::new(None),
        });
        let mut hooks = hooks()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = hook.session_id.to_string();
        if hooks.get(&key).and_then(Weak::upgrade).is_some() {
            return Err("a cold-recovery candidate hook already owns this session");
        }
        hooks.insert(key, Arc::downgrade(&hook));
        Ok(Self { hook })
    }

    /// `Some` proves the exact candidate reached the real validation boundary.
    /// There is at most one observation; a hook that was not reached stays None.
    pub fn observation(&self) -> Option<RecoveryCandidateObservation> {
        self.hook
            .observation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl Drop for RecoveryCandidateHook {
    fn drop(&mut self) {
        let mut hooks = hooks()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = self.hook.session_id.to_string();
        if hooks
            .get(&key)
            .is_some_and(|entry| entry.ptr_eq(&Arc::downgrade(&self.hook)))
        {
            hooks.remove(&key);
        }
    }
}

pub(super) fn transform_candidate(session_id: &MachineSessionId, state: &mut MeerkatMachineState) {
    let hook = hooks()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&session_id.0)
        .and_then(Weak::upgrade);
    let Some(hook) = hook else { return };
    let transform = hook
        .transform
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    let Some(transform) = transform else { return };
    let before = state.clone();
    // Neither the registry lock nor the one-shot slot is held while a fixture
    // constructs its candidate. This is a synchronous boundary: no await.
    transform(state);
    *hook
        .observation
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(RecoveryCandidateObservation {
        session_id: hook.session_id.clone(),
        before,
        after: state.clone(),
    });
}
