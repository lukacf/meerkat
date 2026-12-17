//! Optional agent-led service connection and frontend setup for MobKit hosts.
//!
//! Host authority and owner-issued runtime evidence are separate from model
//! choices. This crate does not supply another agent runtime.

#[cfg(feature = "setup")]
pub mod authority;
#[cfg(feature = "setup")]
pub mod binding;
#[cfg(feature = "setup")]
pub mod continuation;
pub mod embedded;
#[cfg(feature = "setup")]
pub mod request;
#[cfg(feature = "setup")]
pub mod setup;
#[cfg(feature = "setup")]
pub mod work_admission;

#[cfg(all(feature = "setup", not(target_arch = "wasm32")))]
pub mod host_lifetime;
