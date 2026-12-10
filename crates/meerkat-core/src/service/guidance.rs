//! Product-guidance extension of the session service: a read of where a
//! session stands with each guidance the product gives it.
//!
//! The state is the session document machine's, stored in the session
//! document; the agent factory's observation and the agent's run start move
//! it (see [`crate::Session::guidance_state`]). This extension only reads
//! it, from the session's committed document, and materializes nothing: a
//! dormant session is not woken and nothing is written. Services without a
//! durable session document refuse with
//! [`SessionGuidanceReadError::DurabilityUnavailable`].

use super::{SessionError, SessionService};
use crate::types::SessionId;
use crate::{GuidanceStateError, Session, SessionGuidance};
use async_trait::async_trait;

/// Why a session's guidance state could not be read.
///
/// The set may grow: a match outside this crate carries a wildcard arm.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SessionGuidanceReadError {
    /// This service keeps no durable session document.
    #[error("guidance status needs a durable session; this service keeps none")]
    DurabilityUnavailable,
    /// The stored guidance state does not parse. It is never read as empty.
    #[error(transparent)]
    Malformed(#[from] GuidanceStateError),
    /// The session could not be found or read.
    #[error(transparent)]
    Session(#[from] SessionError),
}

/// A session's committed guidance state: one record per guidance a build of
/// the session observed, sorted by guidance name. Empty for a session no
/// build matched a guidance to.
///
/// Outside this crate a read is built by [`SessionGuidanceRead::of_session`]
/// or [`SessionGuidanceRead::new`], never by a struct literal: the type may
/// gain members.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SessionGuidanceRead {
    pub guidance: Vec<SessionGuidance>,
}

impl SessionGuidanceRead {
    /// A read that answers `guidance`: the records as a session document
    /// holds them, sorted by guidance name.
    #[must_use]
    pub const fn new(guidance: Vec<SessionGuidance>) -> Self {
        Self { guidance }
    }

    /// The guidance state `session` holds, as a read answers it.
    pub fn of_session(session: &Session) -> Result<Self, GuidanceStateError> {
        Ok(Self {
            guidance: session
                .guidance_state()?
                .map(|state| state.guidance().to_vec())
                .unwrap_or_default(),
        })
    }
}

/// Guidance extension for [`SessionService`]: reads a session's committed
/// guidance state.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait SessionServiceGuidanceExt: SessionService {
    /// Read the session's committed guidance state without materializing
    /// it.
    async fn read_session_guidance(
        &self,
        id: &SessionId,
    ) -> Result<SessionGuidanceRead, SessionGuidanceReadError> {
        let _ = id;
        Err(SessionGuidanceReadError::DurabilityUnavailable)
    }
}
