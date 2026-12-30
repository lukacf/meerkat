#![cfg_attr(test, allow(clippy::panic))]
// meerkat-comms
//! Inter-agent communication for Meerkat instances.

// Without `workspace-tests` (the published package, whose test command
// leaves it off) the unit tests that need the workspace compile out, and
// the test helpers only they use go unused. The workspace's test builds
// turn the feature on and keep both lints.
#![cfg_attr(
    all(test, not(feature = "workspace-tests")),
    allow(dead_code, unused_imports)
)]

// Test-feature canary. This crate's tests build with its test features,
// which no dev-dependency turns on: in this repository every test command
// passes them (`node scripts/core-workspace-args.mjs --tests -p meerkat-comms`
// prints them). A test build without them would compile the tests they
// gate out and pass over fewer tests, so it fails to compile here instead.
// Only code generation instantiates the generic function below (a test
// binary does), so `cargo check`, clippy and an editor's check run, which
// generate no code, are not stopped by it.
// `.cargo/config.toml` [env] sets MEERKAT_WORKSPACE_TEST_FEATURES for this
// repository's builds only; the published package builds without it.
#[cfg(all(test, not(feature = "workspace-tests")))]
mod test_features_canary {
    fn require<T>() {
        const {
            let _ = size_of::<T>();
            assert!(
                option_env!("MEERKAT_WORKSPACE_TEST_FEATURES").is_none(),
                "meerkat-comms: this repository's test builds need the crate's test features: \
                 `cargo test -p meerkat-comms --features workspace-tests` \
                 (core-workspace-args.mjs --tests prints the flags for any selection)"
            );
        }
    }

    #[used]
    static REQUIRE: fn() = require::<()>;
}

// On wasm32, use tokio_with_wasm as a drop-in replacement for tokio.
#[cfg(target_arch = "wasm32")]
pub mod tokio {
    pub use meerkat_core::time_compat::wasm as time;
    pub use meerkat_core::tokio::spawn;
    pub use meerkat_core::tokio::task;
    pub use tokio_with_wasm::alias::*;
}

pub mod identity;
pub mod inbox;
pub mod inproc;
pub mod peer_meta;
pub mod transport;
pub mod trust;
pub mod types;

// Network I/O modules — not available on wasm32
#[cfg(not(target_arch = "wasm32"))]
pub mod host_acceptor;
#[cfg(not(target_arch = "wasm32"))]
pub mod io_task;
#[cfg(not(target_arch = "wasm32"))]
pub mod plain_listener;

pub mod agent;
pub(crate) mod classify;
pub mod event_injector;
pub mod mcp;
pub(crate) mod peer_types;
pub mod router;
pub mod runtime;
pub(crate) mod signed_extras;

pub use event_injector::CommsEventInjector;
#[cfg(not(target_arch = "wasm32"))]
pub use host_acceptor::{
    BoundHostAcceptor, HostAcceptorBounds, HostAcceptorConfig, HostAcceptorError,
    HostAcceptorHandle, HostAcceptorIdentityRegistry, HostAcceptorIdentityReplacementReservation,
    HostAcceptorRegistrationMaterial, HostPairingConfig, PairingRateLimit, bind_host_acceptor,
    spawn_host_acceptor, validate_advertised_tcp_address,
};
pub use identity::{IdentityError, Keypair, PubKey, Signature};
pub use inbox::{AdmissionOutcome, DropReason, Inbox, InboxError, InboxSender};
pub use inproc::{
    InprocPeerInfo, InprocPeerWaker, InprocPublicationError, InprocRegistry, InprocSendError,
    PeerWakeAnswer, PeerWakeDenial, PeerWakeFuture, PeerWakeInputClass, PeerWakeRequest,
    RegistrationOutcome, RegistrationRejection,
};
#[cfg(not(target_arch = "wasm32"))]
pub use io_task::{IoTaskError, handle_connection};
pub use peer_meta::PeerMeta;
#[cfg(not(target_arch = "wasm32"))]
pub use plain_listener::{PlainIngressFault, PlainIngressFaults, handle_plain_connection};
pub use router::{
    CommsConfig, DEFAULT_MAX_MESSAGE_BYTES, DeclaredReplyEndpoint, Router, SendError,
};
#[cfg(not(target_arch = "wasm32"))]
pub use transport::codec::{EnvelopeFrame, TransportCodec};
pub use transport::{PeerAddr, TransportError};
pub use trust::{TrustEntry, TrustError, TrustResolveError, TrustStore, TrustedPeersView};
pub use types::{Envelope, InboxItem, MessageKind, SenderContentTaint, Status};

// Re-export high-level components
pub use runtime::comms_bootstrap::{
    CommsAdvertise, CommsBootstrap, CommsBootstrapError, CommsBootstrapMode, ParentCommsContext,
    PreparedComms,
};
pub use runtime::comms_config::CoreCommsConfig;
#[cfg(not(target_arch = "wasm32"))]
pub use runtime::comms_config::ResolvedCommsConfig;
pub use runtime::comms_runtime::{
    CommsRuntime, CommsRuntimeError, CommsToolMaterial, PeerRequestResponseAuthority,
    PreparedCommsRuntime,
};
#[cfg(not(target_arch = "wasm32"))]
pub use runtime::comms_runtime::{constant_time_str_eq, validate_pairing_secret};

pub use agent::dispatcher::{
    CommsExecutionAuthority, CommsToolDispatcher, DynCommsToolDispatcher, NoOpDispatcher,
    comms_tool_defs,
};
pub use mcp::tools::{
    CommsToolCallError, RuntimeCommsCommandHandle, ToolContext, comms_tool_operation_target,
    comms_tool_unavailable_reason, handle_tools_call, handle_tools_call_typed,
    handle_tools_call_with_context, tools_list,
};

// Capability registration
inventory::submit! {
    meerkat_capabilities::CapabilityRegistration {
        id: meerkat_capabilities::CapabilityId::Comms,
        description: "Inter-agent communication: send, request, response, list peers + keep-alive",
        scope: meerkat_capabilities::CapabilityScope::Universal,
        requires_feature: Some("comms"),
        prerequisites: &[],
        status_resolver: Some(|_| {
            if cfg!(feature = "capability") {
                meerkat_capabilities::CapabilityStatus::Available
            } else {
                meerkat_capabilities::CapabilityStatus::NotCompiled {
                    feature: "comms".into(),
                }
            }
        }),
    }
}

// Skill registration
inventory::submit! {
    meerkat_skills::SkillRegistration {
        id: "multi-agent-comms",
        name: "Multi-Agent Comms",
        description: "Setting up keep-alive, peer trust, send vs request/response patterns",
        scope: meerkat_core::skills::SkillScope::Builtin,
        requires_capabilities: &["comms"],
        body: include_str!("../skills/multi-agent-comms/SKILL.md"),
        extensions: &[],
    }
}

inventory::submit! {
    meerkat_skills::SkillRegistration {
        id: "mob-communication",
        name: "Mob Communication",
        description: "How to communicate with peers in a collaborative mob",
        scope: meerkat_core::skills::SkillScope::Builtin,
        requires_capabilities: &["comms"],
        body: include_str!("../skills/mob-communication/SKILL.md"),
        extensions: &[],
    }
}

// The mob communication text for a member that holds no WorkGraph tool: the
// text above without its WorkGraph passages (tests/embedded_skill_registration.rs
// holds the two files together). The member's build chooses between them.
inventory::submit! {
    meerkat_skills::SkillRegistration {
        id: "mob-communication-core",
        name: "Mob Communication",
        description: "How to communicate with peers in a collaborative mob (comms only)",
        scope: meerkat_core::skills::SkillScope::Builtin,
        requires_capabilities: &["comms"],
        body: include_str!("../skills/mob-communication-core/SKILL.md"),
        extensions: &[],
    }
}

/// Link anchor for binaries that need the comms-owned embedded skill
/// declarations without enabling the full facade `comms` tool surface.
///
/// Referencing this symbol is sufficient to retain this crate's inventory
/// submissions. It deliberately carries no policy: the declarations and
/// their bodies remain owned here.
#[doc(hidden)]
#[inline(never)]
pub fn link_embedded_skill_registrations() {}

/// Confirm keep-alive mode availability when this crate is linked.
///
/// New product surfaces should call
/// `meerkat::surface::resolve_keep_alive_for_surface()` with their own typed
/// compiled-availability witness so dependency feature unification cannot
/// change the result.
pub fn validate_keep_alive(requested: bool) -> Result<bool, String> {
    Ok(requested)
}
