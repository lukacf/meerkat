//! Connect for Rust hosts.
//!
//! Use [`embedded`] with default features disabled to add tool acquisition to
//! an existing host. The default `cli` feature also enables the native `setup`
//! conversation. Enable `meta-host` for direct Meta integration or `console`
//! for the application gateway.
//!
//! The native machine owns setup admission, turns, cancellation and persistence.
//! Presenters supply complete messages and consume native events/outcomes.
//! A completed conversation turn is not an installation or grant receipt.

pub use meerkat_toolkit::embedded;

#[cfg(any(feature = "setup", feature = "mcp-host"))]
pub mod fixed_http_read;
#[cfg(any(feature = "setup", feature = "mcp-host"))]
pub mod hosted_read;
#[cfg(feature = "mcp-host")]
pub mod provisioning;

#[cfg(all(feature = "console", unix))]
pub mod application_acquisition;
#[cfg(all(feature = "console", unix))]
pub mod application_bootstrap;
#[cfg(all(feature = "console", unix))]
pub mod application_consent;
#[cfg(all(feature = "console", unix))]
pub mod application_driver;
#[cfg(all(unix, feature = "console"))]
pub mod application_gateway;
#[cfg(all(feature = "console", unix))]
pub mod application_installed;
#[cfg(all(feature = "setup", unix))]
pub mod application_operator;
#[cfg(all(feature = "console", unix))]
pub mod application_remote;
#[cfg(all(feature = "console", unix))]
pub mod application_setup;
#[cfg(feature = "setup")]
pub mod application_tool_policy;
#[cfg(all(feature = "console", unix))]
pub mod application_update;
#[cfg(feature = "setup")]
pub mod approval;
#[cfg(feature = "setup")]
mod connector_auth;
#[cfg(feature = "setup")]
mod connector_install;
#[cfg(feature = "console")]
pub mod console;
#[cfg(feature = "setup")]
pub mod forge;
#[cfg(feature = "setup")]
mod frontend_catalog;
#[cfg(feature = "setup")]
pub mod host_selection;
#[cfg(feature = "setup")]
pub mod installed_service_review;
#[cfg(feature = "meta-host")]
pub mod meta;
#[cfg(feature = "setup")]
mod owned_fd;
#[cfg(feature = "setup")]
pub mod paired_host;
#[cfg(feature = "setup")]
pub mod paired_host_device;
#[cfg(feature = "setup")]
mod paired_host_stdio;
#[cfg(feature = "setup")]
pub mod paired_host_tool;
#[cfg(feature = "setup")]
pub mod pairing;
#[cfg(feature = "meta-host")]
pub mod portable;
#[cfg(feature = "setup")]
pub mod progress;
#[cfg(all(feature = "setup", target_os = "linux"))]
pub mod protected_parent;
#[cfg(feature = "setup")]
pub mod provider_setup;
#[cfg(feature = "setup")]
mod public_document;
#[cfg(any(
    feature = "setup",
    all(
        feature = "remote-mcpb",
        any(target_os = "linux", target_os = "macos", windows)
    )
))]
mod public_https;
#[cfg(feature = "setup")]
pub mod realm;
mod recipe_discovery;
#[cfg(feature = "setup")]
pub mod research;
#[cfg(feature = "setup")]
pub mod resources;
#[cfg(all(feature = "setup", unix, any(test, feature = "console")))]
mod retained_artifact;
#[cfg(feature = "setup")]
pub mod secret_presenter;
#[cfg(feature = "setup")]
mod service_install;
#[cfg(feature = "setup")]
pub mod service_preparation;
#[cfg(feature = "setup")]
pub mod session;
#[cfg(feature = "setup")]
pub mod setup;
#[cfg(feature = "setup")]
pub mod stdio;
#[cfg(feature = "setup")]
pub mod terminal;
#[cfg(feature = "setup")]
pub mod terminal_connector;
#[cfg(any(feature = "setup", feature = "meta-host"))]
mod unique_json;
// The scripted model peer the lib's tests share with the integration tests.
#[cfg(all(feature = "setup", test))]
#[path = "../tests/support/native_model_peer.rs"]
mod test_model_peer;

#[cfg(feature = "setup")]
pub use paired_host_tool::{
    PAIRED_HOST_PREPARATION_INSTRUCTIONS, PAIRED_HOST_PREPARATION_TOOLS, PairedHostPreparationTools,
};
#[cfg(feature = "setup")]
pub use realm::{RealmChoice, RealmOptions, discover_realms};
pub use recipe_discovery::{RECIPE_TOOLS, RecipeTools};
#[cfg(feature = "setup")]
pub use session::{ConnectSession, SessionOptions, SessionStartup};

#[cfg(feature = "setup")]
#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    /// Request-local cancellation. A prior decision or entered native effect
    /// remains owned and joined; this variant makes no claim that it did not occur.
    #[error("The account review request was cancelled")]
    ReviewCancelled,
    /// Provider errors retain their typed source for embedding hosts. Their
    /// display intentionally excludes provider bodies and private OAuth data.
    #[error("{operation} failed; provider details are withheld from terminal output")]
    ProviderSetup {
        operation: &'static str,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    #[error("{operation}: {source}")]
    Native {
        operation: &'static str,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    #[error("{0}")]
    InvalidInput(String),
    #[error(
        "native input admission did not return a completion handle; do not retry automatically"
    )]
    MissingCompletion {
        admission: Box<meerkat_runtime::AcceptOutcome>,
    },
    #[error("native session materialization did not retain its registration")]
    MissingRegistration,
    #[error("native session materialization did not provide its executor attachment")]
    MissingAttachment,
    #[error("{primary}; cleanup also failed: {cleanup}")]
    Cleanup {
        primary: Box<ConnectError>,
        cleanup: Box<ConnectError>,
    },
}

#[cfg(feature = "setup")]
impl ConnectError {
    pub(crate) fn provider_setup(
        operation: &'static str,
        source: impl std::error::Error + Send + Sync + 'static,
    ) -> Self {
        Self::ProviderSetup {
            operation,
            source: Box::new(source),
        }
    }
    pub fn native(
        operation: &'static str,
        source: impl std::error::Error + Send + Sync + 'static,
    ) -> Self {
        Self::Native {
            operation,
            source: Box::new(source),
        }
    }
}

// Compile the exact private CLI cancellation route in native regression controls.
#[cfg(all(feature = "setup", test))]
mod main_connector;
#[cfg(all(feature = "setup", test))]
extern crate self as meerkat_connect;

#[cfg(all(feature = "setup", test))]
mod sqlite_lock_profile_tests;

/// Trusted post-finalization resource checks for the protected setup host.
#[cfg(feature = "setup")]
pub mod service_collection;
#[cfg(feature = "setup")]
pub mod service_probe;
