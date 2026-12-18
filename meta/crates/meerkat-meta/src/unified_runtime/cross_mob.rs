//! Cross-mob communication — peering and messaging between members in different mobs.

use std::sync::Arc;

use meerkat_comms::{InprocRegistry, PeerMeta, PubKey};
use meerkat_core::comms::TrustedPeerDescriptor;
use meerkat_mob::ids::AgentIdentity;
use meerkat_mob::{MobHandle, PeerTarget};

use crate::auth::peer_keys::GatewayPeerKeys;
use crate::contact_directory::{ContactDirectory, ContactEntry, MobTransport};
use crate::runtime::cross_mob_remote::{RemoteMemberInfo, RemoteMobError, RemoteMobProxy};

use super::UnifiedRuntime;

/// Dispatch a cross-mob operation to either an in-process `MobHandle`
/// (registered via `register_peer_mob`) or a [`RemoteMobProxy`] for
/// peers reachable over TCP/UDS.
///
/// The remote arm speaks the cross-process control protocol; see
/// `runtime/cross_mob_remote.rs` for the client and
/// `runtime/cross_mob_control.rs` for the wire shape and the listener.
enum LocalOrRemote {
    /// Same-process peer with its member plane and optional identity authority.
    Local(Box<PeerMobAuthority>),
    /// Cross-process peer reachable via TCP/UDS.
    Remote(RemoteMobProxy),
}

/// Authority registered for a same-process peer. A bare handle remains
/// supported for legacy member ids, but the reserved generated-alias
/// namespace fails closed unless the owning identity runtime is present.
#[derive(Clone)]
pub(crate) struct PeerMobAuthority {
    handle: MobHandle,
    identity_runtime: Option<std::sync::Arc<crate::identity_first::IdentityRuntime>>,
    /// The peer mob's session service, when registered as a full runtime:
    /// it resolves a peer member's dialable address for a placed target.
    session_service: Option<std::sync::Arc<dyn meerkat_mob::MobSessionService>>,
    /// The host config the peer mob's members are built with, when
    /// registered as a full runtime: what a self-hosted model's capabilities
    /// are judged with before content is sent to a member of the peer.
    member_model_config: Option<std::sync::Arc<meerkat::Config>>,
    /// Where the peer's host tells the readers of a member's events that a
    /// report from another mob reached the member, when registered as a
    /// full runtime.
    host_events: Option<super::HostMemberEvents>,
}

struct MemberPeerInfo {
    peer_id: String,
    comms_name: String,
    pubkey: [u8; 32],
    /// The member's transport-pubkey string (base64, optional `ed25519:`
    /// prefix): its roster row's, or, while no comms runtime of it is live,
    /// the one MobMachine records for it. Forwarded verbatim on remote wire
    /// requests so the far side can build a signed descriptor for this
    /// member.
    pubkey_b64: String,
}

/// A local member as a peer describes it: the answer of
/// `meta/cross_mob/peer_info`.
pub(crate) struct LocalMemberPeerFacts {
    pub(crate) peer_id: String,
    pub(crate) comms_name: String,
    /// `inproc://{comms_name}` for a member whose runtime is in this
    /// process; a placed member's durable host-acknowledged address.
    pub(crate) address: String,
    /// The member's transport public key, as its roster row publishes it.
    pub(crate) pubkey_b64: String,
    /// The member's socket endpoint, when a peer in another process can
    /// dial one; `None` for a member that only has in-process comms.
    pub(crate) dialable_address: Option<String>,
    /// The mob's wake contact, for a member with a socket endpoint: where a
    /// peer in another process asks once when nothing listens at that
    /// endpoint because the member is not built. `None` for a member
    /// without a socket endpoint and for a mob whose own identity has no
    /// TCP address.
    pub(crate) wake_contact: Option<TrustedPeerDescriptor>,
}

struct BilateralAliasRollback<'a> {
    local_namespace: &'a str,
    peer_namespace: &'a str,
    local_pubkey: [u8; 32],
    peer_pubkey: [u8; 32],
    local_alias_preexisting: bool,
    peer_alias_preexisting: bool,
}

struct BilateralWireRollback<'a> {
    local_handle: MobHandle,
    peer_handle: MobHandle,
    local_member_id: &'a str,
    peer_member_id: &'a str,
    peer_spec: &'a TrustedPeerDescriptor,
    local_spec: &'a TrustedPeerDescriptor,
    local_mutated: bool,
    peer_mutated: bool,
    aliases: Option<BilateralAliasRollback<'a>>,
}

/// Remove only physical state introduced by one bilateral wire attempt.
/// A repaired-but-degraded structural half is canonicalized to disconnected
/// on failure; already healthy trust and route aliases are preserved.
async fn rollback_bilateral_wire_attempt(attempt: BilateralWireRollback<'_>) -> Vec<String> {
    let BilateralWireRollback {
        local_handle,
        peer_handle,
        local_member_id,
        peer_member_id,
        peer_spec,
        local_spec,
        local_mutated,
        peer_mutated,
        aliases,
    } = attempt;
    let mut failures = Vec::new();
    if let Some(aliases) = aliases {
        let registry = InprocRegistry::global();
        if !aliases.local_alias_preexisting {
            registry.unregister_in_namespace(
                aliases.local_namespace,
                &PubKey::new(aliases.peer_pubkey),
            );
        }
        if !aliases.peer_alias_preexisting {
            registry.unregister_in_namespace(
                aliases.peer_namespace,
                &PubKey::new(aliases.local_pubkey),
            );
        }
    }
    if peer_mutated
        && let Err(error) = mutate_member_unchecked(
            peer_handle,
            peer_member_id,
            PeerTarget::External(local_spec.clone()),
            false,
        )
        .await
    {
        failures.push(format!("target trust rollback failed: {error}"));
    }
    if local_mutated
        && let Err(error) = mutate_member_unchecked(
            local_handle,
            local_member_id,
            PeerTarget::External(peer_spec.clone()),
            false,
        )
        .await
    {
        failures.push(format!("source trust rollback failed: {error}"));
    }
    failures
}

/// Errors from cross-mob operations.
#[derive(Debug)]
pub enum CrossMobError {
    /// No contact directory configured on this runtime.
    NoContactDirectory,
    /// Mob ID not found in the contact directory.
    UnknownMob(String),
    /// No peer mob handle registered for this mob (required for inproc).
    NoPeerHandle(String),
    /// Caller asked to wire a non-inproc peer but did not supply (or
    /// could not derive) a 32-byte Ed25519 pubkey. Meta refuses to
    /// build an unsigned descriptor on real transports — meerkat-comms
    /// would then admit any sender at ingress.
    MissingPeerPubkey { mob_id: Option<String> },
    /// Member not found in the target mob's roster.
    MemberNotFound { member_id: String, mob_id: String },
    /// Member has no comms runtime (not comms-enabled).
    NoCommsInfo { member_id: String, mob_id: String },
    /// The underlying mob operation failed.
    Mob(meerkat_mob::MobError),
    /// A generated member alias could not be admitted by its durable
    /// identity-generation authority.
    IdentityAuthority {
        member_id: String,
        mob_id: String,
        message: String,
    },
    /// Failed to build a trusted peer spec.
    PeerSpec(String),
    /// Same-process namespace alias installation failed. Namespace aliases
    /// are part of the physical edge: without them a structurally wired peer
    /// cannot receive messages across isolated mob realms.
    InprocAlias(String),
    /// A cross-process control-channel call failed: the peer gateway is
    /// unreachable, has no control listener bound, or rejected the
    /// request. The inner error carries the endpoint and the peer's
    /// rejection code when one was returned.
    Remote(RemoteMobError),
    /// The local cross-mob control listener could not be started (bind
    /// failure, double start, unsupported transport on this platform).
    ControlListener(String),
    /// Remote cross-mob wiring requires the LOCAL member to be reachable
    /// over a real transport: the descriptor shipped to the peer gateway
    /// must carry an address its comms router can dial. Members default to
    /// inproc comms; give them a socket listener (rpc_gateway
    /// `runtime_options.member_comms_address`, or `comms.mode = "tcp"`
    /// plus `comms.address` in the meerkat config) and bind the control
    /// listener (`control_listen` / `--control-listen`) on both gateways.
    LocalMemberNotRemotelyAddressable {
        member_id: String,
        mob_id: String,
        /// What the member's comms runtime advertised (`None` when the
        /// member has no comms runtime at all).
        advertised: Option<String>,
    },
    /// A placed (host-owned) member has no usable endpoint (Broken, or none
    /// registered). It is never downgraded to a local `inproc` descriptor.
    PlacedMemberUnavailable {
        member_id: String,
        mob_id: String,
        reason: String,
    },
    /// The placed member's edge is committed but its host has not yet
    /// acknowledged the trust row: meerkat reports the external route install
    /// outstanding. The edge is converging, not failed, and is not rolled
    /// back; the route drains when the host is reachable again.
    PlacedRouteInstallPending {
        member_id: String,
        mob_id: String,
        peer_id: String,
        host: String,
    },
    /// The remote gateway answered `LookupMember` without a dialable comms
    /// address or transport pubkey for the target member, so no routable
    /// signed descriptor can be built for it.
    RemoteMemberNotRemotelyAddressable {
        member_id: String,
        mob_id: String,
        detail: String,
    },
}

impl std::fmt::Display for CrossMobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoContactDirectory => write!(f, "no contact directory configured"),
            Self::UnknownMob(id) => write!(f, "unknown mob: {id}"),
            Self::NoPeerHandle(id) => write!(f, "no peer mob handle registered for: {id}"),
            Self::Remote(e) => write!(f, "cross-process cross-mob: {e}"),
            Self::MemberNotFound { member_id, mob_id } => {
                write!(f, "member '{member_id}' not found in mob '{mob_id}'")
            }
            Self::NoCommsInfo { member_id, mob_id } => {
                write!(
                    f,
                    "member '{member_id}' in mob '{mob_id}' has no comms runtime"
                )
            }
            Self::Mob(err) => write!(f, "mob error: {err}"),
            Self::IdentityAuthority {
                member_id,
                mob_id,
                message,
            } => write!(
                f,
                "identity authority rejected member '{member_id}' in mob '{mob_id}': {message}"
            ),
            Self::PeerSpec(reason) => write!(f, "peer spec error: {reason}"),
            Self::InprocAlias(reason) => write!(f, "inproc alias error: {reason}"),
            Self::ControlListener(reason) => {
                write!(f, "cross-mob control listener error: {reason}")
            }
            Self::PlacedMemberUnavailable {
                member_id,
                mob_id,
                reason,
            } => write!(
                f,
                "placed member '{member_id}' in mob '{mob_id}' has no usable endpoint: {reason}"
            ),
            Self::PlacedRouteInstallPending {
                member_id,
                mob_id,
                peer_id,
                host,
            } => write!(
                f,
                "placed member '{member_id}' in mob '{mob_id}' is wired to peer '{peer_id}', \
                 but host '{host}' has not yet acknowledged the trust row (converging)"
            ),
            Self::LocalMemberNotRemotelyAddressable {
                member_id,
                mob_id,
                advertised,
            } => write!(
                f,
                "local member '{member_id}' in mob '{mob_id}' is not remotely addressable \
                 (its comms runtime advertises {}); remote cross-mob wiring needs a member \
                 socket transport - set runtime_options.member_comms_address (rpc_gateway) or \
                 comms.mode=\"tcp\" with comms.address in the meerkat config, and bind \
                 control_listen / --control-listen on the peer gateways",
                match advertised {
                    Some(address) => format!("'{address}'"),
                    None => "no address (no comms runtime)".to_string(),
                }
            ),
            Self::RemoteMemberNotRemotelyAddressable {
                member_id,
                mob_id,
                detail,
            } => write!(
                f,
                "remote member '{member_id}' in mob '{mob_id}' is not remotely addressable: \
                 {detail}; the peer gateway must run its members with a socket comms transport \
                 and serve LookupMember with session-service access"
            ),
            Self::MissingPeerPubkey { mob_id } => match mob_id {
                Some(id) => write!(
                    f,
                    "non-inproc peer for mob '{id}' has no signing pubkey; \
                     bootstrap via meta/peer_pubkey or populate the contact \
                     directory's pubkey field before wiring"
                ),
                None => write!(
                    f,
                    "non-inproc peer has no signing pubkey; supply a 32-byte \
                     Ed25519 pubkey or use inproc transport"
                ),
            },
        }
    }
}

async fn member_lifecycle_target_with_authority(
    identity_runtime: Option<&std::sync::Arc<crate::identity_first::IdentityRuntime>>,
    member_id: &str,
    mob_id: &str,
) -> Result<Option<crate::identity_first::runtime::MemberAliasLifecycleTarget>, CrossMobError> {
    if let Some(runtime) = identity_runtime {
        return runtime
            .member_alias_lifecycle_target(member_id)
            .await
            .map_err(|error| CrossMobError::IdentityAuthority {
                member_id: member_id.to_string(),
                mob_id: mob_id.to_string(),
                message: error.to_string(),
            });
    }
    if crate::member_comms_id::is_reserved_generated_alias(member_id) {
        return Err(CrossMobError::IdentityAuthority {
            member_id: member_id.to_string(),
            mob_id: mob_id.to_string(),
            message: "generated aliases require the owning IdentityRuntime".to_string(),
        });
    }
    Ok(None)
}

/// Resolve a public member alias to the concrete member generation used by a
/// cross-mob operation. Callers pass `identity_authoritative = true` only
/// while holding the target returned by `member_alias_lifecycle_target`.
/// Under that lock the continuity row is the sole generation authority; live
/// roster labels are an observation surface and may still contain both the
/// pre-reset and post-reset members.
async fn resolve_member_alias_under_authority(
    handle: &MobHandle,
    identity_runtime: Option<&std::sync::Arc<crate::identity_first::IdentityRuntime>>,
    identity_authoritative: bool,
    member_alias: &str,
    mob_id: &str,
) -> Result<String, CrossMobError> {
    Ok(resolve_endpoint_under_authority(
        handle,
        identity_runtime,
        identity_authoritative,
        member_alias,
        mob_id,
    )
    .await?
    .member)
}

async fn resolve_endpoint_under_authority(
    handle: &MobHandle,
    identity_runtime: Option<&std::sync::Arc<crate::identity_first::IdentityRuntime>>,
    identity_authoritative: bool,
    member_alias: &str,
    mob_id: &str,
) -> Result<crate::topology_control::EndpointBinding, CrossMobError> {
    use crate::topology_control::EndpointBinding;
    let classic = |member| EndpointBinding {
        member,
        incarnation: None,
    };
    let member_alias = crate::member_comms_id::runtime_alias_str(member_alias).into_owned();
    if identity_authoritative {
        let runtime = identity_runtime.ok_or_else(|| CrossMobError::IdentityAuthority {
            member_id: member_alias.clone(),
            mob_id: mob_id.to_string(),
            message: "durable member target lost its IdentityRuntime authority".to_string(),
        })?;
        let identity = crate::identity_first::IdentityRuntime::identity_for_generated_member_alias(
            &member_alias,
        )
        .or_else(|| crate::identity_first::AgentIdentity::parse(&member_alias).ok())
        .ok_or_else(|| CrossMobError::IdentityAuthority {
            member_id: member_alias.clone(),
            mob_id: mob_id.to_string(),
            message: "durable member target is not a valid identity alias".to_string(),
        })?;
        let status =
            runtime
                .status(&identity)
                .await
                .map_err(|error| CrossMobError::IdentityAuthority {
                    member_id: member_alias.clone(),
                    mob_id: mob_id.to_string(),
                    message: error.to_string(),
                })?;
        // A runtime binding must EXIST for this target to be live, but it is
        // not the roster spelling. Callers encode this return value as the Mob
        // roster key for peer-info/wire/unwire, and since the stable-identity
        // lowering that key is the encoded durable identity; returning the
        // AgentRuntimeId named a row no roster has.
        if status.agent_runtime_id.is_none() {
            return Err(CrossMobError::IdentityAuthority {
                member_id: member_alias,
                mob_id: mob_id.to_string(),
                message: format!("identity {identity} has no current runtime member"),
            });
        }
        return Ok(EndpointBinding {
            member: identity.as_str().to_string(),
            incarnation: status.agent_runtime_id.map(|id| id.to_string()),
        });
    }

    let direct = crate::member_comms_id::mob_member_id(&member_alias);
    if handle
        .get_member(&direct)
        .await
        .map_err(CrossMobError::Mob)?
        .is_some()
    {
        return Ok(classic(member_alias));
    }

    // Compatibility fallback for classic runtimes. Never select the first
    // matching durable label: reset cleanup is asynchronous, so two rows are
    // a normal transient and must fail closed without an IdentityRuntime.
    let candidates = handle
        .list_members_including_retiring()
        .await
        .into_iter()
        .filter(|entry| {
            crate::member_comms_id::resolve_member_identity(
                handle,
                &entry.agent_identity,
                &entry.labels,
            )
            .is_some_and(|identity| identity == member_alias)
        })
        .map(|entry| {
            crate::member_comms_id::runtime_alias_str(entry.agent_identity.as_str()).into_owned()
        })
        .collect::<std::collections::BTreeSet<_>>();
    match candidates.len() {
        0 => Ok(classic(member_alias)),
        1 => candidates.into_iter().next().map(classic).ok_or_else(|| {
            CrossMobError::PeerSpec("member alias candidate disappeared".to_string())
        }),
        _ => Err(CrossMobError::IdentityAuthority {
            member_id: member_alias.clone(),
            mob_id: mob_id.to_string(),
            message: format!(
                "ambiguous durable member alias {member_alias}: candidates [{}]",
                candidates.into_iter().collect::<Vec<_>>().join(", ")
            ),
        }),
    }
}

async fn run_member_authority_transaction<T, F, Fut>(
    targets: impl IntoIterator<
        Item = Option<crate::identity_first::runtime::MemberAliasLifecycleTarget>,
    >,
    member_context: impl Into<String>,
    mob_context: impl Into<String>,
    operation: F,
) -> Result<T, CrossMobError>
where
    T: Send + 'static,
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<T, CrossMobError>> + Send + 'static,
{
    let targets = targets.into_iter().flatten().collect::<Vec<_>>();
    if targets.is_empty() {
        return operation().await;
    }
    let member_context = member_context.into();
    let mob_context = mob_context.into();
    let operation_error = std::sync::Arc::new(std::sync::Mutex::new(None));
    let task_operation_error = std::sync::Arc::clone(&operation_error);
    let result =
        crate::identity_first::IdentityRuntime::run_member_alias_targets_operation_tracked(
            targets,
            move || async move {
                match operation().await {
                    Ok(value) => Ok(value),
                    Err(error) => {
                        *task_operation_error
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(error);
                        Err("cross-mob transaction failed".to_string())
                    }
                }
            },
        )
        .await;
    match result {
        Ok(value) => Ok(value),
        Err(authority_error) => {
            if let Some(operation_error) = operation_error
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
            {
                return Err(operation_error);
            }
            Err(CrossMobError::IdentityAuthority {
                member_id: member_context,
                mob_id: mob_context,
                message: authority_error.to_string(),
            })
        }
    }
}

async fn mutate_member_unchecked(
    handle: MobHandle,
    member_id: &str,
    peer: PeerTarget,
    wire: bool,
) -> Result<(), CrossMobError> {
    let member = local_roster_member(member_id);
    // Every wire and unwire of this body changes a member's row, so it keeps
    // the mob's part of the link table equal to the row
    // (`cross_mob_routes`), exactly as `wire_local_edge` and
    // `unwire_local_edge` do: a link is held once the wire is committed,
    // and goes before the unwire commits.
    if wire {
        let wired = handle
            .wire(member.clone(), peer)
            .await
            .map_err(CrossMobError::Mob);
        if wired.is_ok() {
            super::cross_mob_routes::sync_member_links(&handle, &member).await;
        }
        return wired;
    }
    let peer_name = match &peer {
        PeerTarget::External(spec) => Some(spec.name.as_str().to_string()),
        PeerTarget::ExternalName(name) => Some(name.as_str().to_string()),
        _ => None,
    };
    if let Some(peer_name) = &peer_name {
        super::cross_mob_routes::drop_member_link(handle.mob_id().as_ref(), &member, peer_name);
    }
    let unwired = handle
        .unwire(member.clone(), peer)
        .await
        .map_err(CrossMobError::Mob);
    if unwired.is_err() {
        // The edge is still in the row, so the link is still held.
        super::cross_mob_routes::sync_member_links(&handle, &member).await;
    }
    unwired
}

/// The roster id of the local member a (resolved) alias names.
fn local_roster_member(member_id: &str) -> AgentIdentity {
    let member_id = crate::member_comms_id::runtime_alias_str(member_id).into_owned();
    crate::member_comms_id::mob_member_id(&member_id)
}

/// Deliver `content` to a member of the same-process peer mob `peer`
/// through the mob's raw member door. The host's own door resolved the send
/// in a mob of this process, so the member's model reads the host row for a
/// report from another mob right before the content, and the readers of the
/// member's events are told of it.
async fn send_member_unchecked(
    peer: &PeerMobAuthority,
    member_id: &str,
    mob_id: &str,
    content: crate::cross_mob_source::CrossMobContent,
) -> Result<String, CrossMobError> {
    let handle = &peer.handle;
    let source = crate::cross_mob_source::CrossMobSource::Mob;
    let member_id = crate::member_comms_id::runtime_alias_str(member_id).into_owned();
    let member = crate::member_comms_id::mob_member_id(&member_id);
    let _member = handle.member(&member).await.map_err(CrossMobError::Mob)?;
    let (content, report) = content
        .into_delivery()
        .map_err(|err| CrossMobError::PeerSpec(err.to_string()))?;
    let admitted = crate::mob_handle_runtime::send_with_host_context_on_mob(
        handle,
        &member,
        content,
        vec![source.context_row()],
    )
    .await
    .map_err(CrossMobError::Mob)?;
    crate::cross_mob_source::ReceivingReport::new(
        peer.host_events.as_ref(),
        handle,
        source,
        report,
    )
    .publish(admitted);
    handle
        .resolve_bridge_session_id(&member)
        .await
        .map(|session_id| session_id.to_string())
        .ok_or_else(|| CrossMobError::NoCommsInfo {
            member_id,
            mob_id: mob_id.to_string(),
        })
}

async fn member_peer_info(
    handle: &MobHandle,
    meerkat_id: &AgentIdentity,
    mob_id: &str,
) -> Result<MemberPeerInfo, CrossMobError> {
    let entry = handle
        .get_member(meerkat_id)
        .await
        .map_err(|err| {
            CrossMobError::PeerSpec(format!(
                "member lookup for '{meerkat_id}' in mob '{mob_id}' failed: {err}"
            ))
        })?
        .ok_or_else(|| CrossMobError::MemberNotFound {
            member_id: meerkat_id.to_string(),
            mob_id: mob_id.to_string(),
        })?;
    let (peer_id, pubkey_b64) = match entry.peer_id() {
        Some(peer_id) => {
            let pubkey_b64 = entry.transport_public_key().ok_or_else(|| {
                CrossMobError::PeerSpec(format!(
                    "member '{meerkat_id}' in mob '{mob_id}' has no transport public key"
                ))
            })?;
            (peer_id.to_string(), pubkey_b64.to_string())
        }
        // No comms runtime of the member is live (a seat no delivery has
        // woken yet, or a released member): the endpoint MobMachine records
        // for it, which a live peer trusts at once. Nothing is woken.
        None => {
            crate::runtime::cross_mob_control::recorded_member_comms_identity(handle, meerkat_id)
                .await
                .map_err(CrossMobError::Mob)?
                .ok_or_else(|| CrossMobError::NoCommsInfo {
                    member_id: meerkat_id.to_string(),
                    mob_id: mob_id.to_string(),
                })?
        }
    };
    let pubkey = crate::auth::peer_keys::decode_pubkey_b64(&pubkey_b64).map_err(|err| {
        CrossMobError::PeerSpec(format!(
            "member '{meerkat_id}' in mob '{mob_id}' has invalid transport public key: {err}"
        ))
    })?;
    let comms_name = meerkat_core::MemberCommsName::new(
        mob_id,
        entry.role.as_str(),
        meerkat_id.as_str(),
    )
    .map_err(|err| {
        CrossMobError::PeerSpec(format!(
            "member '{meerkat_id}' in mob '{mob_id}' has an invalid comms name component: {err}"
        ))
    })?
    .to_string();
    Ok(MemberPeerInfo {
        peer_id,
        comms_name,
        pubkey,
        pubkey_b64,
    })
}

/// The member's dialable comms address: its live comms runtime's advertised
/// address (`tcp://host:port` with the real bound port when configured with
/// port 0), or a placed member's host-acknowledged durable endpoint address.
/// `None` when neither exists. `inproc://...` comes back as-is; remote-wire
/// callers reject it fail-closed. A faulted endpoint query is an error.
async fn member_comms_advertised_address(
    mob_runtime: &crate::MobRuntime,
    handle: &MobHandle,
    member: &AgentIdentity,
) -> Result<Option<String>, CrossMobError> {
    crate::runtime::cross_mob_control::member_dialable_address(
        handle,
        mob_runtime.session_service(),
        member,
    )
    .await
    .map_err(|fault| plane_fault_error(fault, handle, member))
}

/// Map a plane-classification fault onto the typed cross-mob error, naming
/// the member's own mob.
fn plane_fault_error(
    fault: crate::runtime::cross_mob_control::MemberPlaneFault,
    handle: &MobHandle,
    member: &AgentIdentity,
) -> CrossMobError {
    match fault {
        crate::runtime::cross_mob_control::MemberPlaneFault::PlacedUnavailable { reason } => {
            CrossMobError::PlacedMemberUnavailable {
                member_id: member.to_string(),
                mob_id: handle.mob_id().to_string(),
                reason,
            }
        }
        crate::runtime::cross_mob_control::MemberPlaneFault::Mob(error) => {
            CrossMobError::Mob(error)
        }
    }
}

/// One plane snapshot for `member` (placement first; a placed member
/// without a usable endpoint is a typed error).
async fn member_plane(
    handle: &MobHandle,
    member: &AgentIdentity,
) -> Result<crate::runtime::cross_mob_control::MemberPlane, CrossMobError> {
    crate::runtime::cross_mob_control::member_plane(handle, member)
        .await
        .map_err(|fault| plane_fault_error(fault, handle, member))
}

/// Build the descriptor for a remote member from the facts its gateway
/// returned via `LookupMember`. Fails closed when the remote member is not
/// remotely addressable: a descriptor must carry an address the local
/// comms router can dial and the MEMBER's own transport pubkey (the
/// peer-id/pubkey consistency check rejects any other key, the contact
/// directory's gateway key included).
fn build_remote_member_spec(
    info: &RemoteMemberInfo,
    remote_member_id: &str,
    remote_mob_id: &str,
) -> Result<TrustedPeerDescriptor, CrossMobError> {
    let not_addressable = |detail: String| CrossMobError::RemoteMemberNotRemotelyAddressable {
        member_id: remote_member_id.to_string(),
        mob_id: remote_mob_id.to_string(),
        detail,
    };
    let address = info
        .advertised_address
        .as_deref()
        .filter(|address| !address.starts_with("inproc://"))
        .ok_or_else(|| {
            not_addressable(match &info.advertised_address {
                Some(address) => {
                    format!("advertised address '{address}' is not dialable across processes")
                }
                None => "the peer gateway reported no advertised comms address for this member"
                    .to_string(),
            })
        })?;
    let pubkey_b64 = info.pubkey_b64.as_deref().ok_or_else(|| {
        not_addressable("the peer gateway reported no transport pubkey for this member".to_string())
    })?;
    let pubkey = crate::auth::peer_keys::decode_pubkey_b64(pubkey_b64).map_err(|err| {
        CrossMobError::PeerSpec(format!(
            "remote member '{remote_member_id}' in mob '{remote_mob_id}' has an invalid \
             transport pubkey: {err}"
        ))
    })?;
    build_external_peer_spec(&info.comms_name, &info.peer_id, address, Some(pubkey))
}

/// Readiness of a PLACED member's edge to `expected_peer`, or `None` for a
/// member whose comms runtime is local (probe its live directory instead).
///
/// A placed member's peer directory lives on its host, not in this process.
/// meerkat commits the edge and then realizes the host trust row through a
/// route-install obligation that stays outstanding until the host ACKs.
/// Ready therefore means: the edge is committed AND meerkat reports no
/// outstanding external route install for it. Nothing here falls back to an
/// `inproc` probe.
async fn placed_member_edge_committed(
    handle: &MobHandle,
    member: &AgentIdentity,
    expected_peer: &MemberPeerInfo,
) -> Result<Option<PlacedEdgeReadiness>, CrossMobError> {
    if !member_is_placed(handle, member).await? {
        return Ok(None);
    }
    // The committed edge must carry an external descriptor naming this exact
    // peer (name AND peer id), not merely a peer of the same name.
    let committed = handle.get_member(member).await?.is_some_and(|entry| {
        entry
            .wired_to
            .iter()
            .any(|identity| identity.as_str() == expected_peer.comms_name)
            && entry
                .external_peer_descriptor(&expected_peer.comms_name)
                .is_some_and(|descriptor| descriptor.peer_id.to_string() == expected_peer.peer_id)
    });
    if !committed {
        return Ok(Some(PlacedEdgeReadiness::NotCommitted));
    }
    let installs = handle.route_installs().await?;
    Ok(Some(
        match external_route_install_pending_host(&installs, member, &expected_peer.peer_id) {
            Some(host) => PlacedEdgeReadiness::InstallPending { host },
            None => PlacedEdgeReadiness::Ready,
        },
    ))
}

/// Readiness of a placed member's edge to one peer.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PlacedEdgeReadiness {
    /// Committed and acknowledged by the host.
    Ready,
    /// No committed edge naming this exact peer.
    NotCommitted,
    /// Committed; the host has not yet acknowledged the trust row.
    InstallPending { host: String },
}

/// The host of an outstanding external route install for `member` ->
/// `peer_id`, if meerkat still reports one (a typed `route_installs()` fact).
fn external_route_install_pending_host(
    installs: &meerkat_contracts::wire::MobRouteInstallsResult,
    member: &AgentIdentity,
    peer_id: &str,
) -> Option<String> {
    installs
        .outstanding_external
        .iter()
        .find(|obligation| obligation.local == member.as_str() && obligation.peer_id == peer_id)
        .map(|obligation| obligation.host.0.clone())
}

async fn member_can_address_peer(
    mob_runtime: &crate::MobRuntime,
    handle: &MobHandle,
    local_member: &AgentIdentity,
    expected_peer: &MemberPeerInfo,
) -> Result<bool, CrossMobError> {
    if let Some(readiness) =
        placed_member_edge_committed(handle, local_member, expected_peer).await?
    {
        return Ok(readiness == PlacedEdgeReadiness::Ready);
    }
    let session_id = handle
        .resolve_bridge_session_id(local_member)
        .await
        .ok_or_else(|| CrossMobError::NoCommsInfo {
            member_id: local_member.to_string(),
            mob_id: handle.mob_id().to_string(),
        })?;
    let service = mob_runtime
        .session_service()
        .ok_or_else(|| CrossMobError::NoCommsInfo {
            member_id: local_member.to_string(),
            mob_id: handle.mob_id().to_string(),
        })?;
    let comms =
        service
            .comms_runtime(&session_id)
            .await
            .ok_or_else(|| CrossMobError::NoCommsInfo {
                member_id: local_member.to_string(),
                mob_id: handle.mob_id().to_string(),
            })?;
    let peers = comms.peers().await;
    Ok(peers.iter().any(|peer| {
        peer.peer_id.to_string() == expected_peer.peer_id
            && peer.name.as_str() == expected_peer.comms_name
            && peer
                .sendable_kinds
                .contains(&meerkat_core::comms::PeerSendability::PeerMessage)
    }))
}

/// Run `operation` on the member `member_id` names now, under the identity
/// authority that owns its alias when there is one: the operation gets the
/// handle and the member's current alias.
async fn with_member_under_authority<F, Fut>(
    handle: MobHandle,
    identity_runtime: Option<&std::sync::Arc<crate::identity_first::IdentityRuntime>>,
    member_id: &str,
    mob_id: &str,
    operation: F,
) -> Result<(), CrossMobError>
where
    F: FnOnce(MobHandle, String) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<(), CrossMobError>> + Send + 'static,
{
    let operation_member_id = crate::member_comms_id::runtime_alias_str(member_id).into_owned();
    let operation_mob_id = mob_id.to_string();
    let identity_runtime = identity_runtime.cloned();
    let target = member_lifecycle_target_with_authority(
        identity_runtime.as_ref(),
        &operation_member_id,
        &operation_mob_id,
    )
    .await?;
    let identity_authoritative = target.is_some();
    run_member_authority_transaction(
        [target],
        operation_member_id.clone(),
        operation_mob_id.clone(),
        move || async move {
            let current_member_id = resolve_member_alias_under_authority(
                &handle,
                identity_runtime.as_ref(),
                identity_authoritative,
                &operation_member_id,
                &operation_mob_id,
            )
            .await?;
            operation(handle, current_member_id).await
        },
    )
    .await
}

/// Whether `member` is placed, tolerating a placed member without a usable
/// endpoint (Broken or restore-failed is still placed): used where only the
/// placement matters, never an endpoint (alias bookkeeping, readiness gates).
async fn member_is_placed(
    handle: &MobHandle,
    member: &AgentIdentity,
) -> Result<bool, CrossMobError> {
    plane_result_is_placed(crate::runtime::cross_mob_control::member_plane(handle, member).await)
        .map_err(CrossMobError::Mob)
}

/// Pure placement verdict over a plane classification: `PlacedUnavailable`
/// is placed; only a genuine query fault is an error.
fn plane_result_is_placed(
    result: Result<
        crate::runtime::cross_mob_control::MemberPlane,
        crate::runtime::cross_mob_control::MemberPlaneFault,
    >,
) -> Result<bool, meerkat_mob::MobError> {
    match result {
        Ok(plane) => Ok(plane.is_placed()),
        Err(crate::runtime::cross_mob_control::MemberPlaneFault::PlacedUnavailable { .. }) => {
            Ok(true)
        }
        Err(crate::runtime::cross_mob_control::MemberPlaneFault::Mob(error)) => Err(error),
    }
}

/// How a target describes a member it installs, decided purely from the two
/// plane snapshots (placement first, the same order as
/// `member_dialable_address`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum InstallDescriptorChoice {
    /// The member is placed: its durable host-acknowledged endpoint.
    PlacedEndpoint(TrustedPeerDescriptor),
    /// The member is local but the target is placed on a remote host: the
    /// member's dialable non-`inproc` address, or a typed failure.
    DialableAddress,
    /// Both runtimes share this process: the same-process transport.
    SameProcess,
}

fn choose_install_descriptor(
    member: &crate::runtime::cross_mob_control::MemberPlane,
    target: &crate::runtime::cross_mob_control::MemberPlane,
) -> InstallDescriptorChoice {
    use crate::runtime::cross_mob_control::MemberPlane;
    match (member, target) {
        (MemberPlane::Placed(descriptor), _) => {
            InstallDescriptorChoice::PlacedEndpoint(descriptor.clone())
        }
        (MemberPlane::Local, MemberPlane::Placed(_)) => InstallDescriptorChoice::DialableAddress,
        (MemberPlane::Local, MemberPlane::Local) => InstallDescriptorChoice::SameProcess,
    }
}

/// The descriptor a target installs for `member`, from the operation's one
/// plane snapshot of each side (see [`choose_install_descriptor`]).
#[allow(clippy::too_many_arguments)]
async fn install_descriptor_for(
    member_handle: &MobHandle,
    member_sessions: Option<&std::sync::Arc<dyn meerkat_mob::MobSessionService>>,
    member: &AgentIdentity,
    info: &MemberPeerInfo,
    same_process_transport: &MobTransport,
    member_plane_snapshot: &crate::runtime::cross_mob_control::MemberPlane,
    target_plane_snapshot: &crate::runtime::cross_mob_control::MemberPlane,
) -> Result<TrustedPeerDescriptor, CrossMobError> {
    match choose_install_descriptor(member_plane_snapshot, target_plane_snapshot) {
        InstallDescriptorChoice::PlacedEndpoint(descriptor) => {
            // The edge is keyed by the member's comms name on both sides; a
            // host endpoint registered under another name would never match.
            if descriptor.name.as_str() != info.comms_name {
                return Err(CrossMobError::PeerSpec(format!(
                    "placed member '{member}' has a durable endpoint named '{}' but its comms name is '{}'",
                    descriptor.name.as_str(),
                    info.comms_name
                )));
            }
            Ok(descriptor)
        }
        InstallDescriptorChoice::DialableAddress => {
            let address = match member_sessions {
                Some(service) => match member_handle.resolve_bridge_session_id(member).await {
                    Some(session_id) => service
                        .comms_runtime(&session_id)
                        .await
                        .and_then(|comms| comms.advertised_address()),
                    None => None,
                },
                None => None,
            };
            match address {
                Some(address) if !address.starts_with("inproc://") => build_external_peer_spec(
                    &info.comms_name,
                    &info.peer_id,
                    &address,
                    Some(info.pubkey),
                ),
                other => Err(CrossMobError::LocalMemberNotRemotelyAddressable {
                    member_id: member.to_string(),
                    mob_id: member_handle.mob_id().to_string(),
                    advertised: other,
                }),
            }
        }
        InstallDescriptorChoice::SameProcess => build_peer_spec(
            &info.comms_name,
            &info.peer_id,
            same_process_transport,
            Some(info.pubkey),
        ),
    }
}

/// Whether either side of a bilateral edge is placed. Same-process inproc
/// aliases only exist between two runtimes in this process; a placed side is
/// reached over its real transport, so alias installation is skipped and its
/// route is satisfied by the committed placed edge.
async fn any_side_placed(
    local_handle: &MobHandle,
    local: &AgentIdentity,
    peer_handle: &MobHandle,
    peer: &AgentIdentity,
) -> Result<bool, CrossMobError> {
    Ok(member_is_placed(local_handle, local).await? || member_is_placed(peer_handle, peer).await?)
}

async fn wire_bilateral_transaction(
    local_runtime: crate::MobRuntime,
    peer_runtime: crate::MobRuntime,
    local_member_id: String,
    peer_member_id: String,
) -> Result<(), CrossMobError> {
    let local_handle = local_runtime.handle();
    let peer_handle = peer_runtime.handle();
    let local_mob_id = local_handle.mob_id().to_string();
    let peer_mob_id = peer_handle.mob_id().to_string();
    let local_mid = crate::member_comms_id::mob_member_id(&local_member_id);
    let peer_mid = crate::member_comms_id::mob_member_id(&peer_member_id);
    let local_info = member_peer_info(&local_handle, &local_mid, &local_mob_id).await?;
    let peer_info = member_peer_info(&peer_handle, &peer_mid, &peer_mob_id).await?;
    // One plane snapshot per side for the whole operation.
    let local_plane = member_plane(&local_handle, &local_mid).await?;
    let peer_plane = member_plane(&peer_handle, &peer_mid).await?;
    let peer_spec = install_descriptor_for(
        &peer_handle,
        peer_runtime.session_service(),
        &peer_mid,
        &peer_info,
        &MobTransport::Inproc,
        &peer_plane,
        &local_plane,
    )
    .await?;
    let local_spec = install_descriptor_for(
        &local_handle,
        local_runtime.session_service(),
        &local_mid,
        &local_info,
        &MobTransport::Inproc,
        &local_plane,
        &peer_plane,
    )
    .await?;
    let local_member = local_handle.get_member(&local_mid).await?.ok_or_else(|| {
        CrossMobError::MemberNotFound {
            member_id: local_member_id.clone(),
            mob_id: local_mob_id.clone(),
        }
    })?;
    let peer_member =
        peer_handle
            .get_member(&peer_mid)
            .await?
            .ok_or_else(|| CrossMobError::MemberNotFound {
                member_id: peer_member_id.clone(),
                mob_id: peer_mob_id.clone(),
            })?;
    let local_wired = local_member
        .wired_to
        .iter()
        .any(|identity| identity.as_str() == peer_info.comms_name);
    let peer_wired = peer_member
        .wired_to
        .iter()
        .any(|identity| identity.as_str() == local_info.comms_name);
    let local_agent_ready =
        member_can_address_peer(&local_runtime, &local_handle, &local_mid, &peer_info).await?;
    let peer_agent_ready =
        member_can_address_peer(&peer_runtime, &peer_handle, &peer_mid, &local_info).await?;
    // Inproc aliases only exist between two runtimes in this process; a
    // placed side is reached over its real transport.
    let placed_edge = local_plane.is_placed() || peer_plane.is_placed();
    let local_namespace = mob_inproc_namespace_for_id(&local_mob_id)?;
    let peer_namespace = mob_inproc_namespace_for_id(&peer_mob_id)?;
    let local_alias_preexisting = alias_already_installed(
        &local_namespace,
        &peer_info.comms_name,
        PubKey::new(peer_info.pubkey),
    );
    let peer_alias_preexisting = alias_already_installed(
        &peer_namespace,
        &local_info.comms_name,
        PubKey::new(local_info.pubkey),
    );
    // A key a member of either mob is seated under is never routed to the
    // other mob's member: refused before either row changes, as
    // `wire_local_edge` refuses it.
    if !local_wired || !local_agent_ready {
        super::cross_mob_routes::refuse_locally_seated_key(&local_mob_id, &peer_spec)?;
    }
    if !peer_wired || !peer_agent_ready {
        super::cross_mob_routes::refuse_key_seated_in_peer_mob(&peer_mob_id, &local_spec)?;
    }
    let mut local_mutated = false;
    let mut peer_mutated = false;
    if !local_wired || !local_agent_ready {
        mutate_member_unchecked(
            local_handle.clone(),
            &local_member_id,
            PeerTarget::External(peer_spec.clone()),
            true,
        )
        .await?;
        local_mutated = true;
    }
    if (!peer_wired || !peer_agent_ready)
        && let Err(error) = mutate_member_unchecked(
            peer_handle.clone(),
            &peer_member_id,
            PeerTarget::External(local_spec.clone()),
            true,
        )
        .await
    {
        let rollback_failures = rollback_bilateral_wire_attempt(BilateralWireRollback {
            local_handle: local_handle.clone(),
            peer_handle: peer_handle.clone(),
            local_member_id: &local_member_id,
            peer_member_id: &peer_member_id,
            peer_spec: &peer_spec,
            local_spec: &local_spec,
            local_mutated,
            peer_mutated: false,
            aliases: None,
        })
        .await;
        if rollback_failures.is_empty() {
            return Err(error);
        }
        return Err(CrossMobError::InprocAlias(format!(
            "target wire failed: {error}; rollback failures: {}",
            rollback_failures.join("; ")
        )));
    } else if !peer_wired || !peer_agent_ready {
        peer_mutated = true;
    }
    if !placed_edge
        && let Err(error) = register_cross_namespace_aliases(
            &local_namespace,
            &local_info.comms_name,
            local_info.pubkey,
            &peer_namespace,
            &peer_info.comms_name,
            peer_info.pubkey,
        )
    {
        let rollback_failures = rollback_bilateral_wire_attempt(BilateralWireRollback {
            local_handle: local_handle.clone(),
            peer_handle: peer_handle.clone(),
            local_member_id: &local_member_id,
            peer_member_id: &peer_member_id,
            peer_spec: &peer_spec,
            local_spec: &local_spec,
            local_mutated,
            peer_mutated,
            aliases: Some(BilateralAliasRollback {
                local_namespace: &local_namespace,
                peer_namespace: &peer_namespace,
                local_pubkey: local_info.pubkey,
                peer_pubkey: peer_info.pubkey,
                local_alias_preexisting,
                peer_alias_preexisting,
            }),
        })
        .await;
        if rollback_failures.is_empty() {
            return Err(CrossMobError::InprocAlias(error));
        }
        return Err(CrossMobError::InprocAlias(format!(
            "{error}; rollback failures: {}",
            rollback_failures.join("; ")
        )));
    }
    // A placed side whose edge is committed but whose host has not yet
    // acknowledged the trust row is converging, not failed: report it typed
    // and keep the edge (no rollback on every coordinator retry).
    for (handle, mid, member_id, mob_id, expected) in [
        (
            &local_handle,
            &local_mid,
            &local_member_id,
            &local_mob_id,
            &peer_info,
        ),
        (
            &peer_handle,
            &peer_mid,
            &peer_member_id,
            &peer_mob_id,
            &local_info,
        ),
    ] {
        if let Some(PlacedEdgeReadiness::InstallPending { host }) =
            placed_member_edge_committed(handle, mid, expected).await?
        {
            return Err(CrossMobError::PlacedRouteInstallPending {
                member_id: member_id.clone(),
                mob_id: mob_id.clone(),
                peer_id: expected.peer_id.clone(),
                host,
            });
        }
    }
    let readiness = async {
        let local_ready =
            member_can_address_peer(&local_runtime, &local_handle, &local_mid, &peer_info).await?;
        let peer_ready =
            member_can_address_peer(&peer_runtime, &peer_handle, &peer_mid, &local_info).await?;
        Ok::<_, CrossMobError>((local_ready, peer_ready))
    }
    .await;
    let readiness_error = match readiness {
        Ok((true, true)) => return Ok(()),
        Ok((local_ready, peer_ready)) => format!(
            "wire completed without agent-facing trust directory convergence: \
             local_ready={local_ready}, peer_ready={peer_ready}"
        ),
        Err(error) => format!("wire readiness inspection failed: {error}"),
    };
    let rollback_failures = rollback_bilateral_wire_attempt(BilateralWireRollback {
        local_handle,
        peer_handle,
        local_member_id: &local_member_id,
        peer_member_id: &peer_member_id,
        peer_spec: &peer_spec,
        local_spec: &local_spec,
        local_mutated,
        peer_mutated,
        aliases: (!placed_edge).then_some(BilateralAliasRollback {
            local_namespace: &local_namespace,
            peer_namespace: &peer_namespace,
            local_pubkey: local_info.pubkey,
            peer_pubkey: peer_info.pubkey,
            local_alias_preexisting,
            peer_alias_preexisting,
        }),
    })
    .await;
    if rollback_failures.is_empty() {
        return Err(CrossMobError::InprocAlias(readiness_error));
    }
    Err(CrossMobError::InprocAlias(format!(
        "{readiness_error}; rollback failures: {}",
        rollback_failures.join("; ")
    )))
}

async fn unwire_bilateral_transaction(
    local_runtime: crate::MobRuntime,
    peer_runtime: crate::MobRuntime,
    local_member_id: String,
    peer_member_id: String,
) -> Result<(), CrossMobError> {
    let local_handle = local_runtime.handle();
    let peer_handle = peer_runtime.handle();
    let local_mob_id = local_handle.mob_id().to_string();
    let peer_mob_id = peer_handle.mob_id().to_string();
    let local_mid = crate::member_comms_id::mob_member_id(&local_member_id);
    let peer_mid = crate::member_comms_id::mob_member_id(&peer_member_id);
    let local_member = local_handle.get_member(&local_mid).await?.ok_or_else(|| {
        CrossMobError::MemberNotFound {
            member_id: local_member_id.clone(),
            mob_id: local_mob_id.clone(),
        }
    })?;
    let peer_member =
        peer_handle
            .get_member(&peer_mid)
            .await?
            .ok_or_else(|| CrossMobError::MemberNotFound {
                member_id: peer_member_id.clone(),
                mob_id: peer_mob_id.clone(),
            })?;
    // Removal needs only the edge names: meerkat removes by name against the
    // stored edge, so a down or Broken runtime (no endpoint, no key) never
    // blocks an unwire. Descriptors are built only for a rollback re-wire.
    let local_comms_name = member_comms_name(
        &local_mob_id,
        local_member.role.as_str(),
        local_member.agent_identity.as_str(),
    )?;
    let peer_comms_name = member_comms_name(
        &peer_mob_id,
        peer_member.role.as_str(),
        peer_member.agent_identity.as_str(),
    )?;
    let local_wired = local_member
        .wired_to
        .iter()
        .any(|identity| identity.as_str() == peer_comms_name);
    let peer_wired = peer_member
        .wired_to
        .iter()
        .any(|identity| identity.as_str() == local_comms_name);
    if local_wired {
        mutate_member_unchecked(
            local_handle.clone(),
            &local_member_id,
            PeerTarget::ExternalName(peer_name(&peer_comms_name)?),
            false,
        )
        .await?;
    }
    if peer_wired
        && let Err(error) = mutate_member_unchecked(
            peer_handle.clone(),
            &peer_member_id,
            PeerTarget::ExternalName(peer_name(&local_comms_name)?),
            false,
        )
        .await
    {
        let rollback = if local_wired {
            match async {
                let peer_info = member_peer_info(&peer_handle, &peer_mid, &peer_mob_id).await?;
                let local_plane = member_plane(&local_handle, &local_mid).await?;
                let peer_plane = member_plane(&peer_handle, &peer_mid).await?;
                install_descriptor_for(
                    &peer_handle,
                    peer_runtime.session_service(),
                    &peer_mid,
                    &peer_info,
                    &MobTransport::Inproc,
                    &peer_plane,
                    &local_plane,
                )
                .await
            }
            .await
            {
                Ok(peer_spec) => {
                    mutate_member_unchecked(
                        local_handle.clone(),
                        &local_member_id,
                        PeerTarget::External(peer_spec),
                        true,
                    )
                    .await
                }
                Err(rollback_error) => Err(rollback_error),
            }
        } else {
            Ok(())
        };
        return match rollback {
            Ok(()) => Err(error),
            Err(rollback_error) => Err(CrossMobError::InprocAlias(format!(
                "target unwire failed: {error}; source rollback failed: {rollback_error}"
            ))),
        };
    }
    if any_side_placed(&local_handle, &local_mid, &peer_handle, &peer_mid).await? {
        // No inproc aliases were installed for an edge with a placed side.
        return Ok(());
    }
    let (Some(local_key), Some(peer_key)) = (
        member_transport_key(local_member.transport_public_key()),
        member_transport_key(peer_member.transport_public_key()),
    ) else {
        // A member without a published key has no alias to unregister.
        return Ok(());
    };
    let local_namespace = mob_inproc_namespace_for_id(&local_mob_id)?;
    let peer_namespace = mob_inproc_namespace_for_id(&peer_mob_id)?;
    let local_still_references_peer = handle_references_peer(&local_handle, &peer_comms_name).await;
    let peer_still_references_local = handle_references_peer(&peer_handle, &local_comms_name).await;
    unregister_cross_namespace_aliases(
        &local_namespace,
        local_key,
        peer_key,
        local_still_references_peer,
        &peer_namespace,
        peer_still_references_local,
    );
    Ok(())
}

/// The member's comms name, rendered through the typed owner
/// (`meerkat_core::MemberCommsName`), from its roster entry alone.
fn member_comms_name(mob_id: &str, role: &str, member: &str) -> Result<String, CrossMobError> {
    meerkat_core::MemberCommsName::new(mob_id, role, member)
        .map(|name| name.to_string())
        .map_err(|error| {
            CrossMobError::PeerSpec(format!(
                "member '{member}' in mob '{mob_id}' has an invalid comms name component: {error}"
            ))
        })
}

/// The peer name another mob's member uses for `member`: its comms name from
/// the roster entry alone (no endpoint or key needed).
async fn roster_comms_peer_name(
    handle: &MobHandle,
    member: &AgentIdentity,
    mob_id: &str,
) -> Result<meerkat_core::comms::PeerName, CrossMobError> {
    let entry = handle
        .get_member(member)
        .await?
        .ok_or_else(|| CrossMobError::MemberNotFound {
            member_id: member.to_string(),
            mob_id: mob_id.to_string(),
        })?;
    peer_name(&member_comms_name(
        mob_id,
        entry.role.as_str(),
        entry.agent_identity.as_str(),
    )?)
}

/// The name of `local`'s committed edge to member `remote_member_id` of mob
/// `remote_mob_id`, found by the typed `MemberCommsName` components of the
/// edges it is wired to (no string matching), when the peer is unreachable.
async fn local_edge_name_for_remote(
    local_handle: &MobHandle,
    local: &AgentIdentity,
    remote_mob_id: &str,
    remote_member_id: &str,
) -> Result<Option<meerkat_core::comms::PeerName>, CrossMobError> {
    let Some(entry) = local_handle.get_member(local).await? else {
        return Ok(None);
    };
    // Deliberately the exact spelling (member-id alias rule 4): this fallback
    // runs when the peer cannot be asked, so nothing can confirm which
    // generation a generated alias names. Collapsing it onto the durable
    // member could let a stale alias remove the current edge; the lookup
    // error is reported instead.
    let remote_member = crate::member_comms_id::mob_member_id_str(remote_member_id);
    let matched = entry.wired_to.iter().find(|identity| {
        identity
            .as_str()
            .parse::<meerkat_core::MemberCommsName>()
            .is_ok_and(|name| name.mob_id() == remote_mob_id && name.member() == remote_member)
    });
    matched
        .map(|identity| peer_name(identity.as_str()))
        .transpose()
}

fn peer_name(comms_name: &str) -> Result<meerkat_core::comms::PeerName, CrossMobError> {
    meerkat_core::comms::PeerName::new(comms_name.to_string()).map_err(|error| {
        CrossMobError::PeerSpec(format!("invalid peer name {comms_name:?}: {error}"))
    })
}

fn member_transport_key(transport_public_key: Option<&str>) -> Option<[u8; 32]> {
    transport_public_key.and_then(|key| crate::auth::peer_keys::decode_pubkey_b64(key).ok())
}

#[allow(clippy::too_many_arguments)]
async fn wire_cross_mob_transaction(
    entry: ContactEntry,
    remote: LocalOrRemote,
    local_runtime: crate::MobRuntime,
    local_mid: AgentIdentity,
    local_mob_id: String,
    local_member_id: String,
    remote_member_id: String,
    remote_mob_id: String,
) -> Result<(), CrossMobError> {
    let local_handle = local_runtime.handle();
    let local_info = member_peer_info(&local_handle, &local_mid, &local_mob_id).await?;
    match remote {
        LocalOrRemote::Local(remote_authority) => {
            let PeerMobAuthority {
                handle: remote_handle,
                session_service: remote_sessions,
                ..
            } = *remote_authority;
            let remote_mid = crate::member_comms_id::mob_member_id(&remote_member_id);
            let remote_info = member_peer_info(&remote_handle, &remote_mid, &remote_mob_id).await?;
            // One plane snapshot per side for the whole operation.
            let local_plane = member_plane(&local_handle, &local_mid).await?;
            let remote_plane = member_plane(&remote_handle, &remote_mid).await?;
            let remote_spec = install_descriptor_for(
                &remote_handle,
                remote_sessions.as_ref(),
                &remote_mid,
                &remote_info,
                &entry.transport,
                &remote_plane,
                &local_plane,
            )
            .await?;
            let local_spec = install_descriptor_for(
                &local_handle,
                local_runtime.session_service(),
                &local_mid,
                &local_info,
                &MobTransport::Inproc,
                &local_plane,
                &remote_plane,
            )
            .await?;
            // A key a member of either mob is seated under is never routed
            // to the other mob's member: refused before either row changes,
            // as `wire_local_edge` refuses it.
            super::cross_mob_routes::refuse_locally_seated_key(&local_mob_id, &remote_spec)?;
            super::cross_mob_routes::refuse_key_seated_in_peer_mob(&remote_mob_id, &local_spec)?;
            mutate_member_unchecked(
                local_handle.clone(),
                &local_member_id,
                PeerTarget::External(remote_spec.clone()),
                true,
            )
            .await?;
            if let Err(error) = mutate_member_unchecked(
                remote_handle,
                &remote_member_id,
                PeerTarget::External(local_spec),
                true,
            )
            .await
            {
                let _ = mutate_member_unchecked(
                    local_handle,
                    &local_member_id,
                    PeerTarget::External(remote_spec),
                    false,
                )
                .await;
                return Err(error);
            }
            Ok(())
        }
        LocalOrRemote::Remote(proxy) => {
            // Resolve the LOCAL member's dialable comms address before
            // mutating anything: the far side installs it as the reply
            // route, and an inproc:// (or absent) address can never
            // deliver an envelope across processes. Failing here leaves
            // both rosters untouched.
            let local_address =
                member_comms_advertised_address(&local_runtime, &local_handle, &local_mid).await?;
            let local_address = match local_address {
                Some(address) if !address.starts_with("inproc://") => address,
                other => {
                    return Err(CrossMobError::LocalMemberNotRemotelyAddressable {
                        member_id: local_member_id.clone(),
                        mob_id: local_mob_id.clone(),
                        advertised: other,
                    });
                }
            };
            let remote_info = proxy
                .lookup_member(&remote_member_id)
                .await
                .map_err(CrossMobError::Remote)?;
            let remote_spec =
                build_remote_member_spec(&remote_info, &remote_member_id, &remote_mob_id)?;
            mutate_member_unchecked(
                local_handle.clone(),
                &local_member_id,
                PeerTarget::External(remote_spec),
                true,
            )
            .await?;
            if let Err(remote_error) = proxy
                .wire_remote(
                    &remote_member_id,
                    &local_address,
                    &local_info.comms_name,
                    &local_info.peer_id,
                    Some(local_info.pubkey_b64.clone()),
                )
                .await
            {
                if let Ok(spec) =
                    build_remote_member_spec(&remote_info, &remote_member_id, &remote_mob_id)
                {
                    let _ = mutate_member_unchecked(
                        local_handle,
                        &local_member_id,
                        PeerTarget::External(spec),
                        false,
                    )
                    .await;
                }
                return Err(CrossMobError::Remote(remote_error));
            }
            Ok(())
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn unwire_cross_mob_transaction(
    // Unwire removes by edge name, so the contact's transport is not needed;
    // the entry stays in the signature to match the wire transaction.
    _entry: ContactEntry,
    remote: LocalOrRemote,
    local_runtime: crate::MobRuntime,
    local_mid: AgentIdentity,
    local_mob_id: String,
    local_member_id: String,
    remote_member_id: String,
    remote_mob_id: String,
) -> Result<(), CrossMobError> {
    let local_handle = local_runtime.handle();
    let mut first_error = None;
    match remote {
        LocalOrRemote::Local(remote_authority) => {
            let remote_handle = remote_authority.handle;
            let remote_mid = crate::member_comms_id::mob_member_id(&remote_member_id);
            // Removal needs only the edge names: meerkat removes by name
            // against the stored edge, so a down or Broken runtime never
            // blocks it, and every failure is reported.
            match roster_comms_peer_name(&remote_handle, &remote_mid, &remote_mob_id).await {
                Ok(remote_name) => {
                    if let Err(error) = mutate_member_unchecked(
                        local_handle.clone(),
                        &local_member_id,
                        PeerTarget::ExternalName(remote_name),
                        false,
                    )
                    .await
                    {
                        first_error.get_or_insert(error);
                    }
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
            match roster_comms_peer_name(&local_handle, &local_mid, &local_mob_id).await {
                Ok(local_name) => {
                    if let Err(error) = mutate_member_unchecked(
                        remote_handle,
                        &remote_member_id,
                        PeerTarget::ExternalName(local_name),
                        false,
                    )
                    .await
                    {
                        first_error.get_or_insert(error);
                    }
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        LocalOrRemote::Remote(proxy) => {
            // Local half: remove by edge name. The name comes from the peer
            // gateway's lookup, or, when the peer is unreachable, from the
            // local member's own committed edge whose typed comms name
            // names that mob and member. Every failure is reported.
            let remote_name = match proxy.lookup_member(&remote_member_id).await {
                Ok(remote_info) => peer_name(&remote_info.comms_name),
                Err(lookup_error) => match local_edge_name_for_remote(
                    &local_handle,
                    &local_mid,
                    &remote_mob_id,
                    &remote_member_id,
                )
                .await
                {
                    Ok(Some(name)) => Ok(name),
                    Ok(None) => Err(CrossMobError::Remote(lookup_error)),
                    Err(error) => Err(error),
                },
            };
            match remote_name {
                Ok(name) => {
                    if let Err(error) = mutate_member_unchecked(
                        local_handle.clone(),
                        &local_member_id,
                        PeerTarget::ExternalName(name),
                        false,
                    )
                    .await
                    {
                        first_error.get_or_insert(error);
                    }
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
            // Far half: the peer gateway removes its trust row by the
            // descriptor the wire installed (its strict handler rejects
            // inproc://), so it needs the local member's dialable address and
            // key. Missing material is reported, never skipped silently.
            match member_peer_info(&local_handle, &local_mid, &local_mob_id).await {
                Err(error) => {
                    first_error.get_or_insert(error);
                }
                Ok(local_info) => {
                    match member_comms_advertised_address(&local_runtime, &local_handle, &local_mid)
                        .await
                    {
                        Err(error) => {
                            first_error.get_or_insert(error);
                        }
                        Ok(Some(local_address)) if !local_address.starts_with("inproc://") => {
                            if let Err(error) = proxy
                                .unwire_remote(
                                    &remote_member_id,
                                    &local_address,
                                    &local_info.comms_name,
                                    &local_info.peer_id,
                                    Some(local_info.pubkey_b64.clone()),
                                )
                                .await
                            {
                                first_error.get_or_insert(CrossMobError::Remote(error));
                            }
                        }
                        Ok(other) => {
                            first_error.get_or_insert(
                                CrossMobError::LocalMemberNotRemotelyAddressable {
                                    member_id: local_member_id.clone(),
                                    mob_id: local_mob_id.clone(),
                                    advertised: other,
                                },
                            );
                        }
                    }
                }
            }
        }
    }
    first_error.map_or(Ok(()), Err)
}

impl std::error::Error for CrossMobError {}

impl From<meerkat_mob::MobError> for CrossMobError {
    fn from(err: meerkat_mob::MobError) -> Self {
        Self::Mob(err)
    }
}

impl From<RemoteMobError> for CrossMobError {
    fn from(err: RemoteMobError) -> Self {
        Self::Remote(err)
    }
}

/// What a peer needs to reach the member `member_id` of the resolved mob
/// `mob`: the member is looked up in that mob's own roster, under that
/// mob's own identity runtime, and its endpoint is read from that mob's
/// wrapper.
pub(super) async fn member_peer_facts_of(
    mob: &super::MobEntryRef<'_>,
    member_id: &str,
) -> Result<LocalMemberPeerFacts, CrossMobError> {
    let entry = mob.entry();
    let handle = entry.mob_runtime.handle();
    let mob_runtime = entry.mob_runtime.clone();
    let mob_id = handle.mob_id().to_string();
    let member_alias = crate::member_comms_id::runtime_alias_str(member_id).into_owned();
    let identity_runtime = entry.identity_runtime_ref().cloned();
    let target =
        member_lifecycle_target_with_authority(identity_runtime.as_ref(), &member_alias, &mob_id)
            .await?;
    let identity_authoritative = target.is_some();
    let operation_alias = member_alias.clone();
    let operation_mob_id = mob_id.clone();
    run_member_authority_transaction([target], member_alias, mob_id, move || async move {
        let current_alias = resolve_member_alias_under_authority(
            &handle,
            identity_runtime.as_ref(),
            identity_authoritative,
            &operation_alias,
            &operation_mob_id,
        )
        .await?;
        let mid = crate::member_comms_id::mob_member_id(&current_alias);
        let info = member_peer_info(&handle, &mid, &operation_mob_id).await?;
        // A placed member reports its durable host address; a local
        // member its in-process route.
        let address = crate::runtime::cross_mob_control::member_peer_info_address(
            &handle,
            &mid,
            &info.comms_name,
        )
        .await
        .map_err(|fault| plane_fault_error(fault, &handle, &mid))?;
        // An in-process address reaches only this process; a member
        // without a socket endpoint has no dialable address to report.
        let dialable_address = member_comms_advertised_address(&mob_runtime, &handle, &mid)
            .await?
            .filter(|advertised| !advertised.starts_with("inproc://"));
        // The contact goes with a socket endpoint only: a member another
        // process cannot dial is never asked for from another process.
        let wake_contact = match &dialable_address {
            Some(_) => handle
                .member_peer_endpoint(&mid)
                .await
                .map_err(CrossMobError::Mob)?
                .and_then(|endpoint| endpoint.wake_contact),
            None => None,
        };
        Ok(LocalMemberPeerFacts {
            peer_id: info.peer_id,
            comms_name: info.comms_name,
            address,
            pubkey_b64: info
                .pubkey_b64
                .trim()
                .trim_start_matches("ed25519:")
                .to_string(),
            dialable_address,
            wake_contact,
        })
    })
    .await
}

/// Wire the member `local_member_id` of the resolved mob `mob` to the
/// member `remote_member_id` of the peer mob `remote_mob_id`, on both
/// sides. The local member is looked up in that mob's own roster, under
/// `local_identity_runtime`, and its link is held in that mob's own part of
/// the link table; the peer mob is found in the host's contact directory
/// and among the host's registered peer handles, which are one per process.
pub(super) async fn wire_cross_mob_in(
    mob: &super::MobEntryRef<'_>,
    local_member_id: &str,
    remote_member_id: &str,
    remote_mob_id: &str,
    local_identity_runtime: Option<&std::sync::Arc<crate::identity_first::IdentityRuntime>>,
) -> Result<(), CrossMobError> {
    let local_member_id = crate::member_comms_id::runtime_alias_str(local_member_id).into_owned();
    let remote_member_id = crate::member_comms_id::runtime_alias_str(remote_member_id).into_owned();
    // The link this wire declares is held in the mob's part of the link
    // table, which the start-time read of its entry creates: a no-op for
    // every mob that was started through its bootstrap. The other mob is
    // reached through its handle here and ran its own read when it
    // started.
    mob.entry().restore_cross_mob_wake_routes().await;

    let host = mob.runtime();
    let local_runtime = mob.entry().mob_runtime.clone();
    let local_handle = local_runtime.handle();
    let local_mob_id = local_handle.mob_id().to_string();
    let local_identity_runtime = local_identity_runtime.cloned();
    let local_target = member_lifecycle_target_with_authority(
        local_identity_runtime.as_ref(),
        &local_member_id,
        &local_mob_id,
    )
    .await?;
    let local_identity_authoritative = local_target.is_some();
    let entry = host.resolve_contact(remote_mob_id)?;
    let remote = host.dispatch_for(&entry).await?;
    let remote_target = match &remote {
        LocalOrRemote::Local(authority) => {
            member_lifecycle_target_with_authority(
                authority.identity_runtime.as_ref(),
                &remote_member_id,
                remote_mob_id,
            )
            .await?
        }
        LocalOrRemote::Remote(_) => None,
    };
    let remote_identity_authoritative = remote_target.is_some();
    let remote_mob_id = remote_mob_id.to_string();
    run_member_authority_transaction(
        [local_target, remote_target],
        format!("{local_member_id} <-> {remote_member_id}"),
        format!("{local_mob_id} <-> {remote_mob_id}"),
        move || async move {
            let local_member_id = resolve_member_alias_under_authority(
                &local_handle,
                local_identity_runtime.as_ref(),
                local_identity_authoritative,
                &local_member_id,
                &local_mob_id,
            )
            .await?;
            let local_mid = crate::member_comms_id::mob_member_id(&local_member_id);
            let remote_member_id = match &remote {
                LocalOrRemote::Local(authority) => {
                    resolve_member_alias_under_authority(
                        &authority.handle,
                        authority.identity_runtime.as_ref(),
                        remote_identity_authoritative,
                        &remote_member_id,
                        &remote_mob_id,
                    )
                    .await?
                }
                LocalOrRemote::Remote(_) => remote_member_id,
            };
            wire_cross_mob_transaction(
                entry,
                remote,
                local_runtime,
                local_mid,
                local_mob_id,
                local_member_id,
                remote_member_id,
                remote_mob_id,
            )
            .await
        },
    )
    .await
}

/// Take back a wire between the member `local_member_id` of the resolved
/// mob `mob` and the member `remote_member_id` of the peer mob
/// `remote_mob_id`, on both sides: [`wire_cross_mob_in`] in reverse, with
/// the same lookups.
pub(super) async fn unwire_cross_mob_in(
    mob: &super::MobEntryRef<'_>,
    local_member_id: &str,
    remote_member_id: &str,
    remote_mob_id: &str,
    local_identity_runtime: Option<&std::sync::Arc<crate::identity_first::IdentityRuntime>>,
) -> Result<(), CrossMobError> {
    let local_member_id = crate::member_comms_id::runtime_alias_str(local_member_id).into_owned();
    let remote_member_id = crate::member_comms_id::runtime_alias_str(remote_member_id).into_owned();
    let host = mob.runtime();
    let local_runtime = mob.entry().mob_runtime.clone();
    let local_handle = local_runtime.handle();
    let local_mob_id = local_handle.mob_id().to_string();
    let local_identity_runtime = local_identity_runtime.cloned();
    let local_target = member_lifecycle_target_with_authority(
        local_identity_runtime.as_ref(),
        &local_member_id,
        &local_mob_id,
    )
    .await?;
    let local_identity_authoritative = local_target.is_some();
    let entry = host.resolve_contact(remote_mob_id)?;
    let remote = host.dispatch_for(&entry).await?;
    let remote_target = match &remote {
        LocalOrRemote::Local(authority) => {
            member_lifecycle_target_with_authority(
                authority.identity_runtime.as_ref(),
                &remote_member_id,
                remote_mob_id,
            )
            .await?
        }
        LocalOrRemote::Remote(_) => None,
    };
    let remote_identity_authoritative = remote_target.is_some();
    let remote_mob_id = remote_mob_id.to_string();
    run_member_authority_transaction(
        [local_target, remote_target],
        format!("{local_member_id} <-> {remote_member_id}"),
        format!("{local_mob_id} <-> {remote_mob_id}"),
        move || async move {
            let local_member_id = resolve_member_alias_under_authority(
                &local_handle,
                local_identity_runtime.as_ref(),
                local_identity_authoritative,
                &local_member_id,
                &local_mob_id,
            )
            .await?;
            let local_mid = crate::member_comms_id::mob_member_id(&local_member_id);
            let remote_member_id = match &remote {
                LocalOrRemote::Local(authority) => {
                    resolve_member_alias_under_authority(
                        &authority.handle,
                        authority.identity_runtime.as_ref(),
                        remote_identity_authoritative,
                        &remote_member_id,
                        &remote_mob_id,
                    )
                    .await?
                }
                LocalOrRemote::Remote(_) => remote_member_id,
            };
            unwire_cross_mob_transaction(
                entry,
                remote,
                local_runtime,
                local_mid,
                local_mob_id,
                local_member_id,
                remote_member_id,
                remote_mob_id,
            )
            .await
        },
    )
    .await
}

/// Send `content` from the member `from_local_member` of the resolved mob
/// `mob` to the member `remote_member_id` of the peer mob `remote_mob_id`.
/// The sender is a member of that mob: it is checked under
/// `local_identity_runtime`, and a refusal names that mob. The peer mob is
/// found in the host's contact directory and among the host's registered
/// peer handles, which are one per process.
pub(super) async fn send_cross_mob_in(
    mob: &super::MobEntryRef<'_>,
    from_local_member: &str,
    remote_member_id: &str,
    remote_mob_id: &str,
    content: crate::cross_mob_source::CrossMobContent,
    local_identity_runtime: Option<&std::sync::Arc<crate::identity_first::IdentityRuntime>>,
) -> Result<String, CrossMobError> {
    let from_local_member =
        crate::member_comms_id::runtime_alias_str(from_local_member).into_owned();
    let remote_member_id = crate::member_comms_id::runtime_alias_str(remote_member_id).into_owned();
    let host = mob.runtime();
    let local_mob_id = mob.mob_id().to_string();
    let local_identity_runtime = local_identity_runtime.cloned();
    let local_target = member_lifecycle_target_with_authority(
        local_identity_runtime.as_ref(),
        &from_local_member,
        &local_mob_id,
    )
    .await?;
    let entry = host.resolve_contact(remote_mob_id)?;
    let remote = host.dispatch_for(&entry).await?;
    let remote_target = match &remote {
        LocalOrRemote::Local(authority) => {
            member_lifecycle_target_with_authority(
                authority.identity_runtime.as_ref(),
                &remote_member_id,
                remote_mob_id,
            )
            .await?
        }
        LocalOrRemote::Remote(_) => None,
    };
    let remote_identity_authoritative = remote_target.is_some();
    let remote_mob_id = remote_mob_id.to_string();
    // A durable identity of a same-process peer mob is reached through
    // its identity door, whatever its residency: its admission guards
    // (addressability, a pending first-boot row, an owed held completion,
    // the registered row) and its delivery preparation apply, and Core
    // wakes it when it is dormant. The door takes the identity's own
    // lifecycle lock and checks a generated alias against its current
    // incarnation, so the send holds no lock of the target itself.
    if let (LocalOrRemote::Local(authority), Some(target)) = (&remote, remote_target.as_ref())
        && let Some(identity_runtime) = authority.identity_runtime.clone()
    {
        let identity = target.durable_identity().clone();
        // The sender is checked current under its own lock first; it
        // names the message's origin and does not take the delivery.
        // The door checks it again under the target's lock, just before
        // delivery, without the sender's own: taking it there would nest
        // one identity's lock inside another's.
        let sender = local_target.clone();
        run_member_authority_transaction(
            [local_target],
            from_local_member.clone(),
            local_mob_id.clone(),
            || async { Ok(()) },
        )
        .await?;
        // The host's own door resolved this send in a mob of this process:
        // that, and nothing the request says, is the delivery's source.
        let source = crate::cross_mob_source::CrossMobSource::Mob;
        let (content, report) = content
            .into_delivery()
            .map_err(|error| CrossMobError::PeerSpec(error.to_string()))?;
        let receipt = crate::cross_mob_source::ReceivingReport::new(
            authority.host_events.as_ref(),
            &authority.handle,
            source,
            report,
        );
        let sent = match sender {
            Some(sender) => {
                identity_runtime
                    .send_through_identity_door_as(
                        &identity,
                        &remote_member_id,
                        &content,
                        sender,
                        Some(receipt),
                    )
                    .await
            }
            None => {
                identity_runtime
                    .send_through_identity_door(
                        &identity,
                        &remote_member_id,
                        &content,
                        Some(receipt),
                    )
                    .await
            }
        };
        return sent.map_err(|error| CrossMobError::IdentityAuthority {
            member_id: remote_member_id.clone(),
            mob_id: remote_mob_id.clone(),
            message: error.to_string(),
        });
    }
    run_member_authority_transaction(
        [local_target, remote_target],
        format!("{from_local_member} -> {remote_member_id}"),
        format!("{local_mob_id} -> {remote_mob_id}"),
        move || async move {
            match remote {
                LocalOrRemote::Local(authority) => {
                    let remote_member_id = resolve_member_alias_under_authority(
                        &authority.handle,
                        authority.identity_runtime.as_ref(),
                        remote_identity_authoritative,
                        &remote_member_id,
                        &remote_mob_id,
                    )
                    .await?;
                    send_member_unchecked(&authority, &remote_member_id, &remote_mob_id, content)
                        .await
                }
                LocalOrRemote::Remote(proxy) => {
                    let content_json = serde_json::to_value(&content).map_err(|err| {
                        CrossMobError::PeerSpec(format!(
                            "failed to serialize content for remote inject: {err}"
                        ))
                    })?;
                    proxy
                        .inject_message(&remote_member_id, content_json)
                        .await
                        .map_err(CrossMobError::Remote)
                }
            }
        },
    )
    .await
}

/// What the send refuses `from_local_member` with as its sender, judged as
/// the send judges it before anything of the remote member is asked: its
/// alias under its identity runtime, and that it is current under its own
/// lifecycle lock. `None` for a sender the send takes.
async fn cross_mob_sender_refusal(
    mob: &super::MobEntryRef<'_>,
    from_local_member: &str,
    local_identity_runtime: Option<&std::sync::Arc<crate::identity_first::IdentityRuntime>>,
) -> Option<CrossMobError> {
    let from_local_member =
        crate::member_comms_id::runtime_alias_str(from_local_member).into_owned();
    let local_mob_id = mob.mob_id().to_string();
    let sender = match member_lifecycle_target_with_authority(
        local_identity_runtime,
        &from_local_member,
        &local_mob_id,
    )
    .await
    {
        Ok(sender) => sender,
        Err(refusal) => return Some(refusal),
    };
    let judged: Result<(), CrossMobError> =
        run_member_authority_transaction([sender], from_local_member, local_mob_id, || async {
            Ok(())
        })
        .await;
    judged.err()
}

/// What the raw member door of a same-process peer mob refuses `content`
/// with, asked before a send: a member that door reaches takes an image
/// only when its model does, judged as a direct send to the member judges
/// it ([`crate::mob_handle_runtime::assert_member_accepts_images_with_config`]).
/// `None` for content the door takes, for a durable identity (its identity
/// door judges the content itself), for a remote peer (its own listener
/// judges it), and for a send that ends before the door: the send then says
/// why.
///
/// The sender is judged first, as the send judges it: a request the send
/// refuses for its sending member is answered that refusal by the send, and
/// nothing about the remote member, so this answers `None` for it.
pub(super) async fn raw_door_content_refusal_in(
    mob: &super::MobEntryRef<'_>,
    from_local_member: &str,
    local_identity_runtime: Option<&std::sync::Arc<crate::identity_first::IdentityRuntime>>,
    remote_member_id: &str,
    remote_mob_id: &str,
    content: &meerkat_core::ContentInput,
) -> Option<crate::mob_handle_runtime::MobRuntimeError> {
    // Only content with an image can be refused here: a send without one
    // asks nothing, of the sender or of the remote member.
    if !crate::mob_handle_runtime::content_input_has_images(content) {
        return None;
    }
    if cross_mob_sender_refusal(mob, from_local_member, local_identity_runtime)
        .await
        .is_some()
    {
        return None;
    }
    let host = mob.runtime();
    let entry = host.resolve_contact(remote_mob_id).ok()?;
    let LocalOrRemote::Local(authority) = host.dispatch_for(&entry).await.ok()? else {
        return None;
    };
    let remote_member_id = crate::member_comms_id::runtime_alias_str(remote_member_id).into_owned();
    let through_identity_door = authority.identity_runtime.is_some()
        && member_lifecycle_target_with_authority(
            authority.identity_runtime.as_ref(),
            &remote_member_id,
            remote_mob_id,
        )
        .await
        .ok()?
        .is_some();
    if through_identity_door {
        return None;
    }
    // A name no member holds is the send's to answer.
    let member = crate::member_comms_id::roster_member_id_for_supplied_id(&remote_member_id);
    match authority.handle.get_member(&member).await {
        Ok(Some(_)) => {}
        Ok(None) => return None,
        Err(_) => {
            return Some(crate::mob_handle_runtime::MobRuntimeError::ImageCapabilityUnavailable);
        }
    }
    crate::mob_handle_runtime::assert_member_accepts_images_with_config(
        &authority.handle,
        authority.session_service.as_ref(),
        authority.member_model_config.as_deref(),
        &remote_member_id,
        content,
    )
    .await
    .err()
}

/// Wire the member `local_member_id` of the resolved mob `mob` to the peer
/// the remaining arguments describe, on the mob's side alone. The member is
/// looked up in that mob's own roster, under `identity_runtime` or else
/// that mob's own identity runtime, and its link is held in that mob's own
/// part of the link table.
pub(super) async fn wire_local_in(
    mob: &super::MobEntryRef<'_>,
    local_member_id: &str,
    remote_comms_name: &str,
    remote_peer_id: &str,
    remote_address: &str,
    remote_pubkey: Option<[u8; 32]>,
    identity_runtime: Option<&std::sync::Arc<crate::identity_first::IdentityRuntime>>,
) -> Result<(), CrossMobError> {
    let spec = build_external_peer_spec(
        remote_comms_name,
        remote_peer_id,
        remote_address,
        remote_pubkey,
    )?;
    let member_alias = local_member_id.to_string();
    // The link this wire declares is held in the mob's part of the link
    // table, which the start-time read of its entry creates: a no-op here
    // for every mob that was started through its bootstrap.
    mob.entry().restore_cross_mob_wake_routes().await;
    // So with the wake contacts the gateway recorded for the mob's links to
    // other gateways: handed to the mob at its first load, once.
    mob.entry()
        .supply_recorded_wake_contacts(mob.runtime().persistent_metadata())
        .await;
    with_member_under_authority(
        mob.entry().mob_runtime.handle(),
        identity_runtime.or_else(|| mob.identity_runtime_ref()),
        local_member_id,
        mob.mob_id().as_ref(),
        move |handle, current_member_id| async move {
            wire_local_edge(
                &handle,
                local_roster_member(&current_member_id),
                &member_alias,
                spec,
                SameProcessPeers::Resolve,
            )
            .await
        },
    )
    .await
}

/// Take back a one-sided wire of the member `local_member_id` of the
/// resolved mob `mob`: [`wire_local_in`] in reverse, with the same lookups.
pub(super) async fn unwire_local_in(
    mob: &super::MobEntryRef<'_>,
    local_member_id: &str,
    remote_comms_name: &str,
    remote_peer_id: &str,
    remote_address: &str,
    remote_pubkey: Option<[u8; 32]>,
    identity_runtime: Option<&std::sync::Arc<crate::identity_first::IdentityRuntime>>,
) -> Result<(), CrossMobError> {
    let spec = build_external_peer_spec(
        remote_comms_name,
        remote_peer_id,
        remote_address,
        remote_pubkey,
    )?;
    let links = mob.entry().mob_runtime.cross_gateway_links().clone();
    with_member_under_authority(
        mob.entry().mob_runtime.handle(),
        identity_runtime.or_else(|| mob.identity_runtime_ref()),
        local_member_id,
        mob.mob_id().as_ref(),
        move |handle, current_member_id| async move {
            unwire_local_edge(
                &handle,
                local_roster_member(&current_member_id),
                spec,
                &links,
            )
            .await
        },
    )
    .await
}

impl UnifiedRuntime {
    /// Same-process bilateral primitive used by the durable topology
    /// coordinator. Unlike the public contact-directory RPC this takes both
    /// runtime authorities explicitly, so it cannot silently fall through to
    /// an unauthenticated remote control channel.
    pub(crate) async fn wire_bilateral_same_process(
        &self,
        peer: &UnifiedRuntime,
        local_member_id: &str,
        peer_member_id: &str,
    ) -> Result<crate::topology_control::PairReceipt, CrossMobError> {
        // The links this wire declares are held in each runtime's part of
        // the link table, which its start-time read creates: a no-op for
        // every runtime whose mob was started through its bootstrap.
        self.restore_cross_mob_wake_routes().await;
        peer.restore_cross_mob_wake_routes().await;
        let first_target = crate::topology_control::TopologyEndpoint {
            authority: Some(self.mob_id()),
            identity: local_member_id.to_owned(),
        };
        let second_target = crate::topology_control::TopologyEndpoint {
            authority: Some(peer.mob_id()),
            identity: peer_member_id.to_owned(),
        };
        let local_member_id = self.topology_concrete_member_id(local_member_id).await?;
        let peer_member_id = peer.topology_concrete_member_id(peer_member_id).await?;
        let local_target = member_lifecycle_target_with_authority(
            self.identity_runtime_ref(),
            &local_member_id,
            &self.mob_id(),
        )
        .await?;
        let peer_target = member_lifecycle_target_with_authority(
            peer.identity_runtime_ref(),
            &peer_member_id,
            &peer.mob_id(),
        )
        .await?;
        let local_authoritative = local_target.is_some();
        let peer_authoritative = peer_target.is_some();
        let local_identity_runtime = self.identity_runtime_ref().cloned();
        let peer_identity_runtime = peer.identity_runtime_ref().cloned();
        let local_mob_id = self.mob_id();
        let peer_mob_id = peer.mob_id();
        let local_runtime = self.default_mob().mob_runtime.clone();
        let peer_runtime = peer.default_mob().mob_runtime.clone();
        run_member_authority_transaction(
            [local_target, peer_target],
            format!("{local_member_id} <-> {peer_member_id}"),
            format!("{local_mob_id} <-> {peer_mob_id}"),
            move || async move {
                // Member-id alias rule: under the lifecycle targets this
                // transaction holds, the topology's runtime id names the
                // durable roster row of its identity, as in the other
                // cross-mob operations.
                let local_member_id = resolve_endpoint_under_authority(
                    &local_runtime.handle(),
                    local_identity_runtime.as_ref(),
                    local_authoritative,
                    &local_member_id,
                    &local_mob_id,
                )
                .await?;
                let peer_member_id = resolve_endpoint_under_authority(
                    &peer_runtime.handle(),
                    peer_identity_runtime.as_ref(),
                    peer_authoritative,
                    &peer_member_id,
                    &peer_mob_id,
                )
                .await?;
                wire_bilateral_transaction(
                    local_runtime,
                    peer_runtime,
                    local_member_id.member.clone(),
                    peer_member_id.member.clone(),
                )
                .await?;
                Ok(crate::topology_control::PairReceipt {
                    action: crate::topology_control::TopologyAction::Connect,
                    first_target,
                    second_target,
                    first: local_member_id,
                    second: peer_member_id,
                })
            },
        )
        .await
    }

    pub(crate) async fn unwire_bilateral_same_process(
        &self,
        peer: &UnifiedRuntime,
        local_member_id: &str,
        peer_member_id: &str,
    ) -> Result<crate::topology_control::PairReceipt, CrossMobError> {
        let first_target = crate::topology_control::TopologyEndpoint {
            authority: Some(self.mob_id()),
            identity: local_member_id.to_owned(),
        };
        let second_target = crate::topology_control::TopologyEndpoint {
            authority: Some(peer.mob_id()),
            identity: peer_member_id.to_owned(),
        };
        let local_member_id = self.topology_concrete_member_id(local_member_id).await?;
        let peer_member_id = peer.topology_concrete_member_id(peer_member_id).await?;
        let local_target = member_lifecycle_target_with_authority(
            self.identity_runtime_ref(),
            &local_member_id,
            &self.mob_id(),
        )
        .await?;
        let peer_target = member_lifecycle_target_with_authority(
            peer.identity_runtime_ref(),
            &peer_member_id,
            &peer.mob_id(),
        )
        .await?;
        let local_authoritative = local_target.is_some();
        let peer_authoritative = peer_target.is_some();
        let local_identity_runtime = self.identity_runtime_ref().cloned();
        let peer_identity_runtime = peer.identity_runtime_ref().cloned();
        let local_mob_id = self.mob_id();
        let peer_mob_id = peer.mob_id();
        let local_runtime = self.default_mob().mob_runtime.clone();
        let peer_runtime = peer.default_mob().mob_runtime.clone();
        run_member_authority_transaction(
            [local_target, peer_target],
            format!("{local_member_id} <-> {peer_member_id}"),
            format!("{local_mob_id} <-> {peer_mob_id}"),
            move || async move {
                // Member-id alias rule: under the lifecycle targets this
                // transaction holds, the topology's runtime id names the
                // durable roster row of its identity, as in the other
                // cross-mob operations.
                let local_member_id = resolve_endpoint_under_authority(
                    &local_runtime.handle(),
                    local_identity_runtime.as_ref(),
                    local_authoritative,
                    &local_member_id,
                    &local_mob_id,
                )
                .await?;
                let peer_member_id = resolve_endpoint_under_authority(
                    &peer_runtime.handle(),
                    peer_identity_runtime.as_ref(),
                    peer_authoritative,
                    &peer_member_id,
                    &peer_mob_id,
                )
                .await?;
                unwire_bilateral_transaction(
                    local_runtime,
                    peer_runtime,
                    local_member_id.member.clone(),
                    peer_member_id.member.clone(),
                )
                .await?;
                Ok(crate::topology_control::PairReceipt {
                    action: crate::topology_control::TopologyAction::Disconnect,
                    first_target,
                    second_target,
                    first: local_member_id,
                    second: peer_member_id,
                })
            },
        )
        .await
    }

    pub(crate) async fn bilateral_same_process_state(
        &self,
        peer: &UnifiedRuntime,
        local_member_id: &str,
        peer_member_id: &str,
    ) -> Result<(bool, bool), CrossMobError> {
        let local_member_id = self.topology_concrete_member_id(local_member_id).await?;
        let peer_member_id = peer.topology_concrete_member_id(peer_member_id).await?;
        let local_handle = self.default_mob().mob_runtime.handle();
        let peer_handle = peer.default_mob().mob_runtime.handle();
        // A read under the member-id alias rule: the topology's runtime id
        // came from the identity runtime just now, and it names the durable
        // roster row of its identity.
        let local_mid = crate::member_comms_id::roster_member_id_for_supplied_id(&local_member_id);
        let peer_mid = crate::member_comms_id::roster_member_id_for_supplied_id(&peer_member_id);
        let local_info = self
            .get_member_peer_info(&local_handle, &local_mid, &self.mob_id())
            .await?;
        let peer_info = self
            .get_member_peer_info(&peer_handle, &peer_mid, &peer.mob_id())
            .await?;
        let local = local_handle.get_member(&local_mid).await?.ok_or_else(|| {
            CrossMobError::MemberNotFound {
                member_id: local_member_id.clone(),
                mob_id: self.mob_id(),
            }
        })?;
        let remote = peer_handle.get_member(&peer_mid).await?.ok_or_else(|| {
            CrossMobError::MemberNotFound {
                member_id: peer_member_id.clone(),
                mob_id: peer.mob_id(),
            }
        })?;
        let local_structural = local
            .wired_to
            .iter()
            .any(|identity| identity.as_str() == peer_info.comms_name);
        let remote_structural = remote
            .wired_to
            .iter()
            .any(|identity| identity.as_str() == local_info.comms_name);
        let local_namespace = mob_inproc_namespace(self)?;
        let peer_namespace = mob_inproc_namespace(peer)?;
        // A placed side is reached over its real transport: no inproc alias
        // exists or is needed, and its route is the committed placed edge
        // (which the agent readiness below checks through meerkat).
        let placed_edge =
            any_side_placed(&local_handle, &local_mid, &peer_handle, &peer_mid).await?;
        let local_route = placed_edge
            || alias_already_installed(
                &local_namespace,
                &peer_info.comms_name,
                PubKey::new(peer_info.pubkey),
            );
        let remote_route = placed_edge
            || alias_already_installed(
                &peer_namespace,
                &local_info.comms_name,
                PubKey::new(local_info.pubkey),
            );
        let local_agent = self
            .agent_can_address_peer(&local_handle, &local_mid, &peer_info)
            .await?;
        let remote_agent = peer
            .agent_can_address_peer(&peer_handle, &peer_mid, &local_info)
            .await?;
        Ok((
            local_structural && local_route && local_agent,
            remote_structural && remote_route && remote_agent,
        ))
    }

    async fn topology_concrete_member_id(
        &self,
        logical_identity: &str,
    ) -> Result<String, CrossMobError> {
        let Some(context) = self.default_mob().identity_first_context.get() else {
            return Ok(logical_identity.to_string());
        };
        let identity = crate::identity_first::AgentIdentity::parse(logical_identity)
            .map_err(|error| CrossMobError::PeerSpec(error.to_string()))?;
        context
            .runtime
            .runtime_id_for(&identity)
            .await
            .map(|runtime_id| runtime_id.to_string())
            .map_err(|error| CrossMobError::MemberNotFound {
                member_id: format!("{logical_identity}: {error}"),
                mob_id: self.mob_id(),
            })
    }

    /// Register an external mob's handle for same-process cross-mob communication.
    /// Generated `rt:*` aliases fail closed through this legacy registration;
    /// use [`Self::register_peer_runtime`] or
    /// [`Self::register_peer_mob_with_identity_runtime`] for identity-first peers.
    pub async fn register_peer_mob(&self, mob_id: &str, handle: MobHandle) {
        self.peer_mob_handles.write().await.insert(
            mob_id.to_string(),
            PeerMobAuthority {
                handle,
                identity_runtime: None,
                session_service: None,
                member_model_config: None,
                host_events: None,
            },
        );
    }

    /// Register a same-process peer together with the durable authority that
    /// owns its generated member aliases.
    pub async fn register_peer_mob_with_identity_runtime(
        &self,
        mob_id: &str,
        handle: MobHandle,
        identity_runtime: std::sync::Arc<crate::identity_first::IdentityRuntime>,
    ) {
        self.peer_mob_handles.write().await.insert(
            mob_id.to_string(),
            PeerMobAuthority {
                handle,
                identity_runtime: Some(identity_runtime),
                session_service: None,
                member_model_config: None,
                host_events: None,
            },
        );
    }

    /// Test probe: whether the registered same-process peer mob carries its
    /// session service (so its members' dialable addresses resolve).
    #[cfg(test)]
    pub(crate) async fn peer_mob_carries_session_service(&self, mob_id: &str) -> bool {
        self.peer_mob_handles
            .read()
            .await
            .get(mob_id)
            .is_some_and(|authority| authority.session_service.is_some())
    }

    /// Register all authority needed for direct same-process cross-mob calls.
    pub async fn register_peer_runtime(&self, peer: &UnifiedRuntime) {
        self.peer_mob_handles.write().await.insert(
            peer.mob_id(),
            PeerMobAuthority {
                handle: peer.mob_handle(),
                identity_runtime: peer.identity_runtime_ref().cloned(),
                session_service: peer.default_mob().mob_runtime.session_service().cloned(),
                member_model_config: peer.default_mob().mob_runtime.member_model_config(),
                host_events: Some(peer.host_member_events()),
            },
        );
    }

    /// Set the contact directory for cross-mob address resolution.
    pub fn set_contact_directory(&mut self, directory: ContactDirectory) {
        self.contact_directory = Some(directory);
        self.publish_contact_directory_to_the_control_listener();
    }

    /// Hand the runtime's contact directory to the control listener, which
    /// reads it from a slot of its own when a delivery arrives. Called
    /// wherever the directory is set: by [`Self::set_contact_directory`] and
    /// by the builder, for a directory it was given.
    pub(super) fn publish_contact_directory_to_the_control_listener(&self) {
        *self
            .control_contacts
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = self.contact_directory.clone();
    }

    /// Bind the cross-mob control listener and start serving control RPC
    /// (wire/unwire/inject/lookup) from remote gateways.
    ///
    /// Returns the dialable bound address (`tcp://ip:port` with the real
    /// kernel-assigned port for `tcp://host:0`, or `uds:///path`) - this is
    /// what peers put in their contact directories. The serve task is owned
    /// by the runtime and aborted on [`UnifiedRuntime::shutdown`].
    ///
    /// The handler re-reads the identity authority per request, so calling
    /// this before `attach_identity_first_context` is safe: generated
    /// `rt:*` aliases fail closed until the authority is attached and are
    /// admitted afterwards.
    ///
    /// This convenience form is fail-closed: it binds with an empty grant
    /// table, so every request is refused. Use
    /// [`Self::start_control_listener_with_authorizer`] with a populated
    /// table to admit scoped callers. An intentionally open listener must
    /// name [`ControlAuthorizer::open`](crate::runtime::cross_mob_control::ControlAuthorizer::open)
    /// explicitly at that lower-level seam.
    pub async fn start_control_listener(
        &self,
        addr: &crate::runtime::cross_mob_control::ControlListenAddr,
    ) -> Result<String, CrossMobError> {
        tracing::warn!(%addr, "cross-mob control listener has no caller grants; refusing every request");
        self.start_control_listener_with_authorizer(
            addr,
            std::sync::Arc::new(
                crate::runtime::cross_mob_control::ControlAuthorizer::with_grants_for_audience(
                    crate::runtime::cross_mob_control::ControlGrantTable::new(),
                    self.mob_id(),
                ),
            ),
        )
        .await
    }

    /// Bind the cross-mob control listener with caller authorization.
    ///
    /// `authorizer` is supplied by the host rather than held on the
    /// runtime because grants come from configuration the caller already
    /// holds before it starts the listener - unlike the gateway keypair,
    /// which hosts install late and which therefore needs a live slot.
    ///
    /// A request is served on the mob its signed audience names: the
    /// default mob, or another mob this host serves that the caller's grant
    /// reaches (see `ControlAuthorizer`). The listener asks the runtime's
    /// resolver per request and keeps no list of mobs.
    pub async fn start_control_listener_with_authorizer(
        &self,
        addr: &crate::runtime::cross_mob_control::ControlListenAddr,
        authorizer: std::sync::Arc<crate::runtime::cross_mob_control::ControlAuthorizer>,
    ) -> Result<String, CrossMobError> {
        // The listener's task is the runtime's own: its resolver holds no
        // public owner of the default mob.
        self.start_control_listener_over(addr, authorizer, self.mob_resolver_of_its_own_task())
            .await
    }

    /// [`Self::start_control_listener_with_authorizer`] over `mobs`, the
    /// resolver of the mobs this host serves: the runtime's own, which the
    /// public form passes. The listener's task keeps `mobs` for its life.
    pub(crate) async fn start_control_listener_over(
        &self,
        addr: &crate::runtime::cross_mob_control::ControlListenAddr,
        authorizer: std::sync::Arc<crate::runtime::cross_mob_control::ControlAuthorizer>,
        mobs: super::MobResolver,
    ) -> Result<String, CrossMobError> {
        let mut task_slot = self.cross_mob_control_task.lock().await;
        if task_slot.is_some() {
            return Err(CrossMobError::ControlListener(
                "control listener already running".to_string(),
            ));
        }
        let bound = crate::runtime::cross_mob_control::BoundControlListener::bind(addr)
            .await
            .map_err(|error| CrossMobError::ControlListener(format!("bind {addr}: {error}")))?;
        let advertised = bound.advertised_address().to_string();
        let mut handler =
            crate::runtime::cross_mob_control::MobHandleControlHandler::with_shared_identity_authority(
                // The runtime-owned listener is not a public owner.
                self.default_mob().mob_runtime.handle(),
                std::sync::Arc::clone(self.default_mob().identity_plane.slot()),
            );
        if let Some(service) = self.default_mob().mob_runtime.session_service() {
            handler = handler.with_session_service(std::sync::Arc::clone(service));
        }
        self.install_remote_host_facts(&advertised);
        handler = handler.with_host_facts_slot(std::sync::Arc::clone(&self.remote_host_facts));
        handler = handler.with_keyed_inject_slot(std::sync::Arc::clone(&self.keyed_inject_slot));
        handler = handler.with_inject_context(crate::runtime::cross_mob_control::InjectContext {
            member_model_config: self.default_mob().mob_runtime.member_model_config(),
            contacts: std::sync::Arc::clone(&self.control_contacts),
            host_events: Some(self.host_member_events()),
        });
        // A candidate launch's listener rewires no member and admits no
        // member input: a peer's Wire, Unwire and Inject are refused.
        let candidate_launch = !self.speaks_for_composition();
        handler = handler.with_candidate_launch(candidate_launch);
        // A member kept apart from other callers is no member for a peer
        // gateway: the handler asks the runtime's own record of its members.
        handler = handler.with_members_apart(
            crate::runtime::cross_mob_control::MembersApart::of_the_runtime(
                self.default_mob().mob_runtime.private_owners().clone(),
            ),
        );
        let handler: std::sync::Arc<dyn crate::runtime::cross_mob_control::ControlHandler> =
            std::sync::Arc::new(handler);
        // That handler serves the default mob, and the host verbs whatever
        // mob a request is signed for. A request for a member of another
        // mob of the host is served on that mob's own entry.
        let other_mobs: std::sync::Arc<
            dyn crate::runtime::cross_mob_control::ControlHostedMobRouter,
        > = std::sync::Arc::new(HostedControlMobs {
            mobs,
            keyed_inject: std::sync::Arc::clone(&self.keyed_inject_slot),
            candidate_launch,
            contacts: std::sync::Arc::clone(&self.control_contacts),
            host_events: self.host_member_events(),
        });
        *task_slot = Some(tokio::spawn(bound.serve_on_host(
            handler,
            std::sync::Arc::clone(&self.gateway_peer_keys),
            authorizer,
            other_mobs,
        )));
        *self
            .cross_mob_control_advertised
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(advertised.clone());
        Ok(advertised)
    }

    /// The dialable address of the running cross-mob control listener, or
    /// `None` when no listener was started. For `tcp://host:0` binds this
    /// carries the real kernel-assigned port.
    pub fn control_listener_advertised_address(&self) -> Option<String> {
        self.cross_mob_control_advertised
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn install_remote_host_facts(&self, advertised: &str) {
        let Some(keys) = self.gateway_peer_keys() else {
            return;
        };
        let mut options = meerkat::surface::RuntimeHostSurfaceOptions::process(
            "meerkat-meta",
            env!("CARGO_PKG_VERSION"),
        );
        options.runtime_backed_sessions =
            self.default_mob().mob_runtime.session_service().is_some();
        options.mobs = true;
        options.multi_host_mobs = true;
        options.comms = true;
        options.session_events = true;
        options.session_streams = true;
        options.rpc_transport = Some("meta_control".to_string());
        options.rpc_methods = vec!["host/describe".to_string(), "host/health".to_string()];
        let capabilities = meerkat::surface::build_runtime_host_capabilities(&options);
        let facts = crate::runtime::remote_host::HostFacts::new(
            self.mob_id(),
            keys.pubkey_b64(),
            advertised,
            capabilities,
        )
        .with_endpoints(meerkat_contracts::RuntimeHostEndpointProjection {
            rpc_transport: Some("meta_control".to_string()),
            rest_base_url: None,
            rpc_methods: vec!["host/describe".to_string(), "host/health".to_string()],
            rest_paths: Vec::new(),
        });
        let health = meerkat_contracts::RuntimeHostHealth {
            contract_version: meerkat_contracts::ContractVersion::CURRENT,
            status: meerkat_contracts::RuntimeHostHealthStatus::Ok,
            checks: std::collections::BTreeMap::new(),
        };
        *self
            .remote_host_facts
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(std::sync::Arc::new(
            crate::runtime::remote_host::StaticHostFacts::new(facts, health),
        ));
    }

    /// Install the long-lived Ed25519 keypair this gateway advertises via
    /// `meta/peer_pubkey` and signs cross-mob control responses with.
    ///
    /// Inproc-only deployments and most tests skip this — the in-process
    /// router authorises by identity map and signature verification is
    /// moot. Production gateways and any cross-process integration test
    /// must call this. Takes effect immediately for a control listener
    /// that is already serving (the serve task re-reads the slot per
    /// request).
    pub fn set_gateway_peer_keys(&mut self, keys: GatewayPeerKeys) {
        // Key replacement would have to migrate the signer, pairing store,
        // and caller identity used by an in-flight reconnect controller as one
        // joined transition. This synchronous composition API cannot provide
        // that boundary, so it remains explicitly one-shot and never detaches
        // the already-owned controller task.
        if self.gateway_peer_keys().is_some() {
            tracing::warn!("gateway peer keys are already installed; refusing live replacement");
            return;
        }
        let state_root = keys.state_root().map(std::path::Path::to_path_buf);
        *self
            .gateway_peer_keys
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(std::sync::Arc::new(keys));
        if let Some(advertised) = self.control_listener_advertised_address() {
            self.install_remote_host_facts(&advertised);
        }
        let Some(state_root) = state_root else {
            return;
        };
        let path = state_root.join(crate::runtime::remote_host::HOST_PAIRING_FILE_NAME);
        // A launch that does not speak for its composition (a candidate)
        // sends nothing and writes nothing: it reads the pairings, probes
        // no paired host and never saves the pairing file, which is the
        // authoritative launch's.
        let speaks = self.speaks_for_composition();
        let policy = crate::runtime::remote_host::HostReconnectPolicy::default();
        let loaded = if speaks {
            crate::runtime::remote_host::RemoteHostLifecycle::load(path, policy)
        } else {
            crate::runtime::remote_host::RemoteHostLifecycle::load_read_only(path, policy)
        };
        match loaded {
            Ok(lifecycle) => {
                let paired_hosts = lifecycle.paired_at_load();
                let lifecycle = std::sync::Arc::new(lifecycle);
                *self
                    .remote_host_lifecycle
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some(std::sync::Arc::clone(&lifecycle));
                *self
                    .remote_host_lifecycle_error
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                if speaks {
                    self.start_remote_host_reconnect_task(lifecycle);
                } else if paired_hosts > 0 {
                    tracing::warn!(
                        paired_hosts,
                        "candidate launch census: the runtime-host pairings are read and not \
                         written, and no paired host is probed; the authoritative launch probes \
                         them at its next start"
                    );
                }
            }
            Err(error) => {
                *self
                    .remote_host_lifecycle
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                *self
                    .remote_host_lifecycle_error
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(error);
            }
        }
    }

    fn start_remote_host_reconnect_task(
        &mut self,
        lifecycle: std::sync::Arc<crate::runtime::remote_host::RemoteHostLifecycle>,
    ) {
        // `set_gateway_peer_keys` is normally a one-shot composition step.
        // Refuse to detach a prior controller if an embedder calls it twice:
        // the original remains owned by `shutdown` and no duplicate probes run.
        if self.remote_host_reconnect_task.get_mut().is_some() {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let caller_keys = self.gateway_peer_keys();
        let task = handle.spawn(async move {
            // Only already-durable pairings are eligible for reconnect. A
            // pinned contact alone is not enrollment authority: the explicit
            // `pair_runtime_host` boundary must first authenticate and commit
            // its endpoint identity.
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                for outcome in lifecycle
                    .probe_due(
                        caller_keys.clone(),
                        crate::runtime::remote_host::unix_now_secs(),
                    )
                    .await
                {
                    if let Err(error) = outcome.result {
                        tracing::debug!(
                            host_key_b64 = %outcome.host_key_b64,
                            %error,
                            "runtime-host reconnect probe failed"
                        );
                    }
                }
            }
        });
        *self.remote_host_reconnect_task.get_mut() = Some(task);
    }

    fn remote_host_lifecycle(
        &self,
    ) -> Result<
        std::sync::Arc<crate::runtime::remote_host::RemoteHostLifecycle>,
        crate::runtime::remote_host::RemoteHostLifecycleError,
    > {
        if let Some(error) = self
            .remote_host_lifecycle_error
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        {
            return Err(error.into());
        }
        self.remote_host_lifecycle
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .ok_or_else(|| {
                crate::runtime::remote_host::RemoteHostLifecycleError::Pairing(
                    crate::runtime::remote_host::HostPairingError::Io {
                        path: crate::runtime::remote_host::HOST_PAIRING_FILE_NAME.to_string(),
                        reason: "gateway has no durable state root".to_string(),
                    },
                )
            })
    }

    /// Explicitly pair a pinned remote contact and return its exact Meerkat
    /// placement carrier. This never binds the host or mutates a member;
    /// Meerkat's host authority must admit the returned `WireHostRef` later.
    pub async fn pair_runtime_host(
        &self,
        contact_id: &str,
    ) -> Result<
        crate::runtime::remote_host::RuntimeHostPlacement,
        crate::runtime::remote_host::RemoteHostLifecycleError,
    > {
        let contact = self
            .contact_directory
            .as_ref()
            .and_then(|directory| directory.get(contact_id))
            .cloned()
            .ok_or_else(|| {
                crate::runtime::remote_host::RemoteHostLifecycleError::UnknownContact {
                    contact: contact_id.to_string(),
                }
            })?;
        self.remote_host_lifecycle()?
            .pair_contact(
                &contact,
                self.gateway_peer_keys(),
                crate::runtime::remote_host::unix_now_secs(),
            )
            .await
    }

    /// Resolve an already-paired host to an exact placement carrier. Unknown,
    /// never-authenticated, unreachable, unhealthy, and incapable hosts all
    /// refuse typed; there is no `Option` that a caller could treat as local.
    pub async fn runtime_host_placement(
        &self,
        host_key_b64: &str,
    ) -> Result<
        crate::runtime::remote_host::RuntimeHostPlacement,
        crate::runtime::remote_host::RemoteHostLifecycleError,
    > {
        self.remote_host_lifecycle()?.placement(host_key_b64).await
    }

    /// The local gateway keypair if one was installed.
    pub fn gateway_peer_keys(&self) -> Option<std::sync::Arc<GatewayPeerKeys>> {
        self.gateway_peer_keys
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// What the load of the paired runtime hosts' file left missing when the
    /// gateway's keys were installed, or found that this build does not
    /// know.
    ///
    /// When the load was refused: the file, with the load's own error, and
    /// after it each record of the file that does not decode. When the file
    /// loaded: the file, when it holds members of its own that this build
    /// does not know, and after it each record that holds such members, by
    /// host key, with the members' names. The store keeps those members and
    /// writes them back unchanged, and this build does not honour them.
    ///
    /// Empty when the file loaded with nothing this build does not know, or
    /// was absent, and for a gateway that keeps no state root. It only
    /// reads: the load's refusal stands as it is.
    pub(crate) fn runtime_host_pairings_missing_trust(&self) -> Vec<MissingTrust> {
        let Some(path) = self.gateway_peer_keys().and_then(|keys| {
            keys.state_root()
                .map(|root| root.join(crate::runtime::remote_host::HOST_PAIRING_FILE_NAME))
        }) else {
            return Vec::new();
        };
        let refused = self
            .remote_host_lifecycle_error
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let Some(error) = refused else {
            let Some(lifecycle) = self
                .remote_host_lifecycle
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
            else {
                return Vec::new();
            };
            let not_known = lifecycle.members_not_known_at_load();
            let mut kept = Vec::new();
            if !not_known.file.is_empty() {
                kept.push(MissingTrust::RuntimeHostPairingsMembersUnknown {
                    path: path.display().to_string(),
                    members: not_known.file.clone(),
                });
            }
            kept.extend(not_known.records.iter().map(|(host_key, members)| {
                MissingTrust::RuntimeHostPairingMembersUnknown {
                    host_key: host_key.clone(),
                    members: members.clone(),
                }
            }));
            return kept;
        };
        let mut missing = vec![MissingTrust::RuntimeHostPairingsUnreadable {
            path: path.display().to_string(),
            detail: error.to_string(),
        }];
        missing.extend(
            crate::runtime::remote_host::undecodable_pairing_records(&path)
                .into_iter()
                .map(|record| MissingTrust::RuntimeHostPairingUnreadable {
                    host_key: record.host_key,
                    detail: record.reason,
                }),
        );
        missing
    }

    /// Keep what this start found of the trust it is missing, for
    /// `meta/status` to answer with what the init result carried. The
    /// first report stays: a start reports once.
    fn record_start_missing_trust(&self, report: StartMissingTrust) {
        let _ = self.start_missing_trust.set(report);
    }

    /// What this start found of the trust it is missing, when a gateway
    /// recorded it: `None` for a runtime no gateway start reported for.
    pub(crate) fn start_missing_trust(&self) -> Option<&StartMissingTrust> {
        self.start_missing_trust.get()
    }

    /// Report the trust this gateway's start is missing: the call a gateway
    /// binary makes once, when it is ready to answer its launcher, after
    /// [`Self::set_gateway_peer_keys`].
    ///
    /// `minted_key_over_used_state` is the path of the gateway's signing key
    /// when this start minted the key although its state directory was
    /// already in use, and `None` otherwise. The caller reads both facts
    /// itself, before it loads the key and before any store opens: the
    /// runtime cannot tell a key this start minted from one it found.
    ///
    /// The call adds what the load of the paired runtime hosts' file left
    /// missing when the keys were installed, and the recorded cross-gateway
    /// links this build cannot read. It keeps the report for `meta/status`,
    /// writes the ready-time warnings (one with each kind and its count,
    /// and one more when the store refused a read of the links), and
    /// answers the members a gateway adds to its init answer:
    /// `missing_trust` when there is an entry, `missing_trust_error` when
    /// the read of the links is not whole, and no member for a start that
    /// is missing nothing.
    ///
    /// It is a report: nothing is refused, repaired, paired or sent again
    /// because of it. A start reports once: a second call answers the first
    /// call's report and writes its warnings again.
    pub async fn report_start_missing_trust(
        &self,
        minted_key_over_used_state: Option<&std::path::Path>,
    ) -> serde_json::Map<String, serde_json::Value> {
        let report = self
            .observe_start_missing_trust(minted_key_over_used_state)
            .await;
        report.log_at_ready();
        report.members()
    }

    /// The observations of [`Self::report_start_missing_trust`], kept for
    /// `meta/status` and answered as the report, with no warning written:
    /// the stdio gateway writes the warnings itself, once its init goes on
    /// to report ready.
    pub(crate) async fn observe_start_missing_trust(
        &self,
        minted_key_over_used_state: Option<&std::path::Path>,
    ) -> StartMissingTrust {
        if let Some(recorded) = self.start_missing_trust() {
            return recorded.clone();
        }
        let mut report = StartMissingTrust::default();
        if let Some(path) = minted_key_over_used_state {
            report
                .entries
                .push(MissingTrust::GatewayKeyMintedOverExistingState {
                    path: path.display().to_string(),
                });
        }
        report
            .entries
            .extend(self.runtime_host_pairings_missing_trust());
        let links = unreadable_cross_gateway_links(self.persistent_metadata()).await;
        report.entries.extend(links.links);
        report.links_not_read = links.not_read;
        self.record_start_missing_trust(report.clone());
        report
    }

    /// Wire a local member to a member in an external mob.
    ///
    /// Resolves both members' peer IDs from roster entries, builds peer specs
    /// using the transport scheme advertised by the contact directory entry
    /// (`inproc`, `tcp`, or `uds`), and registers the peer on both sides to
    /// establish bidirectional trust.
    ///
    /// # Local vs remote dispatch
    ///
    /// The destination mob is dispatched as either `LocalOrRemote::Local`
    /// (when an `Arc<MobHandle>` was registered via [`Self::register_peer_mob`])
    /// or `LocalOrRemote::Remote` (when only a contact-directory TCP/UDS
    /// entry exists). The remote arm performs real cross-process control
    /// RPC against the peer gateway's control listener - see
    /// `runtime::cross_mob_remote::RemoteMobProxy`.
    ///
    /// The default mob's form: the local member is one of the mob the
    /// launch names.
    pub async fn wire_cross_mob(
        &self,
        local_member_id: &str,
        remote_member_id: &str,
        remote_mob_id: &str,
    ) -> Result<(), CrossMobError> {
        wire_cross_mob_in(
            &self.default_mob_resolved(),
            local_member_id,
            remote_member_id,
            remote_mob_id,
            self.identity_runtime_ref(),
        )
        .await
    }

    /// Unwire a cross-mob peering.
    ///
    /// Best-effort on both sides — attempts to unwire both the local and
    /// remote members. Partial cleanup is better than aborting after one
    /// side fails, which would leave asymmetric peering.
    ///
    /// The default mob's form: the local member is one of the mob the
    /// launch names.
    pub async fn unwire_cross_mob(
        &self,
        local_member_id: &str,
        remote_member_id: &str,
        remote_mob_id: &str,
    ) -> Result<(), CrossMobError> {
        unwire_cross_mob_in(
            &self.default_mob_resolved(),
            local_member_id,
            remote_member_id,
            remote_mob_id,
            self.identity_runtime_ref(),
        )
        .await
    }

    /// Inject a message into a remote mob member's session.
    ///
    /// This is an **app-level injection** — the remote agent receives the
    /// message as an external turn but does not know who sent it. For
    /// agent-to-agent communication with sender identity and reply path,
    /// use `wire_cross_mob` to set up peering, then agents communicate
    /// directly via their comms `send` tool.
    ///
    /// The receiving host tells the member where the message came from in
    /// kind only: the member's model reads a host row right before the
    /// message (a report from another mob, or from an unverified source),
    /// and the readers of the member's events get
    /// `cross_mob_report_received` with the source's kind. Neither names
    /// the sending mob or member.
    ///
    /// `from_local_member` is recorded for audit/logging but does not
    /// affect delivery — the message is injected via the remote mob handle.
    ///
    /// Whether the member's model takes the content (an image, for one) is
    /// judged by the doors a request comes through, not here, exactly as
    /// for a direct send to a member: `meta/cross_mob/send`, a peer
    /// gateway's control listener and a durable identity's own door refuse
    /// content the member cannot take, and a Rust caller of this function
    /// that reaches a member which is no durable identity checks it itself.
    ///
    /// The default mob's form: the sender is a member of the mob the launch
    /// names.
    pub async fn send_cross_mob(
        &self,
        from_local_member: &str,
        remote_member_id: &str,
        remote_mob_id: &str,
        content: impl Into<meerkat_core::ContentInput>,
    ) -> Result<String, CrossMobError> {
        send_cross_mob_in(
            &self.default_mob_resolved(),
            from_local_member,
            remote_member_id,
            remote_mob_id,
            crate::cross_mob_source::CrossMobContent::Plain(content.into()),
            self.identity_runtime_ref(),
        )
        .await
    }

    /// List external mobs from the contact directory.
    pub fn list_external_mobs(&self) -> Vec<ContactEntry> {
        self.contact_directory
            .as_ref()
            .map(|d| d.list().into_iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Whether a contact directory is configured (cross-mob operations available).
    pub fn has_contact_directory(&self) -> bool {
        self.contact_directory.is_some()
    }

    /// Whether any peer mob handles are registered (required for
    /// high-level cross-mob wire/unwire/send).
    pub async fn has_peer_mob_handles(&self) -> bool {
        !self.peer_mob_handles.read().await.is_empty()
    }

    /// Whether the contact directory has any inproc entries.
    pub fn has_inproc_contacts(&self) -> bool {
        self.contact_directory.as_ref().is_some_and(|d| {
            d.list()
                .iter()
                .any(|e| matches!(e.transport, MobTransport::Inproc))
        })
    }

    /// Whether the contact directory has any cross-process (TCP/UDS) entries.
    /// Useful for opting into the remote-mob proxy code path.
    pub fn has_remote_contacts(&self) -> bool {
        self.contact_directory.as_ref().is_some_and(|d| {
            d.list()
                .iter()
                .any(|e| matches!(e.transport, MobTransport::Tcp(_) | MobTransport::Uds(_)))
        })
    }

    /// Return the local mob's ID.
    pub fn mob_id(&self) -> String {
        self.default_mob().mob_runtime.handle().mob_id().to_string()
    }

    /// Get comms peer info for a member of this mob.
    /// Returns `(peer_id, comms_name, address)`. The address is
    /// `inproc://{comms_name}` for a member whose runtime is in this process
    /// (a peer in another process wires the member by its own socket
    /// endpoint and key, which the host RPC's peer info reports), and the
    /// durable host-acknowledged address for a
    /// placed member. A placed member without a usable endpoint is
    /// `CrossMobError::PlacedMemberUnavailable`.
    pub async fn local_member_peer_info(
        &self,
        member_id: &str,
    ) -> Result<(String, String, String), CrossMobError> {
        let facts = self.local_member_peer_facts(member_id).await?;
        Ok((facts.peer_id, facts.comms_name, facts.address))
    }

    /// [`Self::local_member_peer_info`] with what a peer in ANOTHER process
    /// needs to describe the member: its transport public key, and its
    /// socket endpoint when it has one (`member_comms_address`, or a placed
    /// member's host-acknowledged address). The default mob's form: the
    /// member is one of the mob the launch names.
    pub(crate) async fn local_member_peer_facts(
        &self,
        member_id: &str,
    ) -> Result<LocalMemberPeerFacts, CrossMobError> {
        member_peer_facts_of(&self.default_mob_resolved(), member_id).await
    }

    /// Wire a local member to an external peer using provided comms info.
    /// Only wires the local side — for the bidirectional wire, call this
    /// on both gateways.
    ///
    /// `remote_address` is the comms transport address (e.g. `"inproc://name"`
    /// for same-process, `"tcp://host:port"` for cross-process).
    /// `remote_pubkey` is the remote MEMBER's 32-byte Ed25519 transport
    /// key, the key its peer info reports and its peer id is derived from
    /// (never a gateway's key). An inproc descriptor of a live member of
    /// another mob in this process may pass `None`. Non-inproc transports
    /// MUST supply a non-zero pubkey: this call fails closed with
    /// [`CrossMobError::MissingPeerPubkey`] otherwise so unsigned
    /// descriptors never reach a real transport.
    ///
    /// When the in-process peer is a live member of another mob in this
    /// process, the call also installs the route by which this mob's
    /// namespace reaches that member, and describes the member by its own
    /// registered key (so `remote_pubkey` may be `None`): two such calls,
    /// one on each mob, are a working edge. The registered key must derive
    /// `remote_peer_id`; another peer id under that name is refused with
    /// [`CrossMobError::InprocAlias`] and nothing changes.
    ///
    /// Wiring the identical edge again succeeds and changes nothing. A wire
    /// is never replaced: when the member is already wired to that peer
    /// name with another endpoint, the call is refused with
    /// [`CrossMobError::PeerSpec`] (unwire both sides first) and nothing
    /// changes.
    ///
    /// The default mob's form: the local member is one of the mob the
    /// launch names.
    pub async fn wire_local(
        &self,
        local_member_id: &str,
        remote_comms_name: &str,
        remote_peer_id: &str,
        remote_address: &str,
        remote_pubkey: Option<[u8; 32]>,
    ) -> Result<(), CrossMobError> {
        wire_local_in(
            &self.default_mob_resolved(),
            local_member_id,
            remote_comms_name,
            remote_peer_id,
            remote_address,
            remote_pubkey,
            None,
        )
        .await
    }

    /// Undo a `wire_local` — unwire a local member from a previously wired peer.
    /// Only affects the local side; the remote side is left unchanged. The
    /// route this mob holds for a same-process peer goes with the trust,
    /// unless another member of this mob is still wired to that peer.
    ///
    /// The default mob's form: the local member is one of the mob the
    /// launch names.
    pub async fn unwire_local(
        &self,
        local_member_id: &str,
        remote_comms_name: &str,
        remote_peer_id: &str,
        remote_address: &str,
        remote_pubkey: Option<[u8; 32]>,
    ) -> Result<(), CrossMobError> {
        unwire_local_in(
            &self.default_mob_resolved(),
            local_member_id,
            remote_comms_name,
            remote_peer_id,
            remote_address,
            remote_pubkey,
            None,
        )
        .await
    }

    // -- internal helpers --

    fn resolve_contact(&self, mob_id: &str) -> Result<ContactEntry, CrossMobError> {
        let dir = self
            .contact_directory
            .as_ref()
            .ok_or(CrossMobError::NoContactDirectory)?;
        dir.get(mob_id)
            .cloned()
            .ok_or_else(|| CrossMobError::UnknownMob(mob_id.to_string()))
    }

    /// Pick the appropriate dispatch arm for a contact entry.
    ///
    /// Order of preference:
    /// 1. **Local** — if a `MobHandle` was registered via
    ///    [`Self::register_peer_mob`] for this mob_id, use it directly
    ///    (covers the inproc + same-process-test paths).
    /// 2. **Remote** — for TCP/UDS contact entries with no registered
    ///    handle, build a [`RemoteMobProxy`].
    /// 3. **Error** — inproc entry with no registered handle, or unknown
    ///    transport.
    async fn dispatch_for(&self, entry: &ContactEntry) -> Result<LocalOrRemote, CrossMobError> {
        if let Some(authority) = self
            .peer_mob_handles
            .read()
            .await
            .get(&entry.mob_id)
            .cloned()
        {
            return Ok(LocalOrRemote::Local(Box::new(authority)));
        }
        // Authenticate ourselves to the peer with this gateway's keypair
        // so a peer that enforces scoped control grants can attribute the
        // call. `None` (no keypair installed) still dispatches: peers that
        // do not enforce grants are unaffected, and peers that do refuse
        // us typed rather than silently.
        match RemoteMobProxy::from_entry_with_caller(entry, self.gateway_peer_keys())? {
            Some(proxy) => Ok(LocalOrRemote::Remote(proxy)),
            None => Err(CrossMobError::NoPeerHandle(entry.mob_id.clone())),
        }
    }

    /// Resolve a member's peer_id, comms name, and transport key from the roster entry.
    ///
    /// Returns peer id, comms name, and the member transport key. The comms
    /// name is built through `meerkat_core::MemberCommsName::new`, the single
    /// fail-closed owner meerkat-mob routes all such names through
    /// (`render_member_comms_name`). It validates each of the three components
    /// against the identifier-safe slug rule and renders `{mob_id}/{role}/{member}`.
    /// Routing through the typed owner (rather than a raw `format!`) means a
    /// slug-invalid `mob_id`/`role` is rejected here with a clear error instead
    /// of minting a descriptor that silently fails to match at comms ingress.
    async fn get_member_peer_info(
        &self,
        handle: &MobHandle,
        meerkat_id: &AgentIdentity,
        mob_id: &str,
    ) -> Result<MemberPeerInfo, CrossMobError> {
        let entry = handle
            .get_member(meerkat_id)
            .await
            .map_err(|err| {
                CrossMobError::PeerSpec(format!(
                    "member lookup for '{meerkat_id}' in mob '{mob_id}' failed: {err}"
                ))
            })?
            .ok_or_else(|| CrossMobError::MemberNotFound {
                member_id: meerkat_id.to_string(),
                mob_id: mob_id.to_string(),
            })?;
        let peer_id = entry
            .peer_id()
            .ok_or_else(|| CrossMobError::NoCommsInfo {
                member_id: meerkat_id.to_string(),
                mob_id: mob_id.to_string(),
            })?
            .to_string();
        let pubkey_b64 = entry.transport_public_key().ok_or_else(|| {
            CrossMobError::PeerSpec(format!(
                "member '{meerkat_id}' in mob '{mob_id}' has no transport public key"
            ))
        })?;
        let pubkey = crate::auth::peer_keys::decode_pubkey_b64(pubkey_b64).map_err(|err| {
            CrossMobError::PeerSpec(format!(
                "member '{meerkat_id}' in mob '{mob_id}' has invalid transport public key: {err}"
            ))
        })?;
        let comms_name = meerkat_core::MemberCommsName::new(
            mob_id,
            entry.role.as_str(),
            meerkat_id.as_str(),
        )
        .map_err(|err| {
            CrossMobError::PeerSpec(format!(
                "member '{meerkat_id}' in mob '{mob_id}' has an invalid comms name component: {err}"
            ))
        })?
        .to_string();
        Ok(MemberPeerInfo {
            peer_id,
            comms_name,
            pubkey,
            pubkey_b64: pubkey_b64.to_string(),
        })
    }

    /// Observe the exact directory consumed by the member's `peers` and
    /// `send_message` tools. Roster `wired_to` is durable graph projection,
    /// not proof that the live session trust store accepted the descriptor.
    async fn agent_can_address_peer(
        &self,
        handle: &MobHandle,
        local_member: &AgentIdentity,
        expected_peer: &MemberPeerInfo,
    ) -> Result<bool, CrossMobError> {
        if let Some(readiness) =
            placed_member_edge_committed(handle, local_member, expected_peer).await?
        {
            return Ok(readiness == PlacedEdgeReadiness::Ready);
        }
        let session_id = handle
            .resolve_bridge_session_id(local_member)
            .await
            .ok_or_else(|| CrossMobError::NoCommsInfo {
                member_id: local_member.to_string(),
                mob_id: handle.mob_id().to_string(),
            })?;
        let service = self
            .default_mob()
            .mob_runtime
            .session_service()
            .ok_or_else(|| CrossMobError::NoCommsInfo {
                member_id: local_member.to_string(),
                mob_id: handle.mob_id().to_string(),
            })?;
        let comms =
            service
                .comms_runtime(&session_id)
                .await
                .ok_or_else(|| CrossMobError::NoCommsInfo {
                    member_id: local_member.to_string(),
                    mob_id: handle.mob_id().to_string(),
                })?;
        let peers = comms.peers().await;
        Ok(peers.iter().any(|peer| {
            peer.peer_id.to_string() == expected_peer.peer_id
                && peer.name.as_str() == expected_peer.comms_name
                && peer
                    .sendable_kinds
                    .contains(&meerkat_core::comms::PeerSendability::PeerMessage)
        }))
    }
}

/// Build a `TrustedPeerDescriptor` whose address reflects the supplied
/// transport. **Routes through [`build_external_peer_spec`] so the
/// pubkey requirement is enforced**: inproc descriptors stay unsigned
/// (the in-process router authorizes via its identity map), but TCP and
/// UDS peers must have a non-zero 32-byte pubkey or the call fails
/// closed with `CrossMobError::MissingPeerPubkey`.
///
/// `pubkey` is `None` for the local-half descriptor (always inproc) and
/// `entry.pubkey` for the remote-half descriptor.
fn build_peer_spec(
    comms_name: &str,
    peer_id: &str,
    transport: &MobTransport,
    pubkey: Option<[u8; 32]>,
) -> Result<TrustedPeerDescriptor, CrossMobError> {
    let address = match transport {
        MobTransport::Inproc => format!("inproc://{comms_name}"),
        MobTransport::Tcp(addr) => format!("tcp://{addr}"),
        MobTransport::Uds(path) => format!("uds://{path}"),
    };
    build_external_peer_spec(comms_name, peer_id, &address, pubkey)
}

/// Record the wake contact a peer gateway gave with its member's endpoint,
/// for the member `local_member_id` of the resolved mob `mob` and its
/// external peer `remote_comms_name`, which the member must be wired to
/// (`wire_local_in`). The contact is not trusted: the member's router sends
/// it one ask when nothing listens at the peer's own address, and nothing
/// else.
///
/// The mob holds the contact as a cache for its process. The gateway's own
/// record of the link is what lasts: once the mob took the contact, one
/// link document is written for it ([`keep_cross_gateway_link`]), and the
/// mob's next first load hands the contact to the mob again
/// ([`supply_recorded_wake_contacts`]).
pub(super) async fn record_local_wire_wake_contact_in(
    mob: &super::MobEntryRef<'_>,
    local_member_id: &str,
    remote_comms_name: &str,
    contact: TrustedPeerDescriptor,
    identity_runtime: Option<&std::sync::Arc<crate::identity_first::IdentityRuntime>>,
) -> Result<(), WakeContactRefusal> {
    let peer_name = remote_comms_name.to_string();
    let mob_contact = contact.clone();
    // The link as the mob holds it now: the member as the roster names it,
    // and the peer's id and endpoint as the member's edge holds them. The
    // record is of those typed facts, never of a caller's spelling of them,
    // so the next load finds the same link by the same facts.
    let held_link = std::sync::Arc::new(std::sync::OnceLock::<(
        String,
        meerkat_core::comms::PeerId,
        meerkat_core::comms::PeerAddress,
    )>::new());
    let taken_by = std::sync::Arc::clone(&held_link);
    with_member_under_authority(
        mob.entry().mob_runtime.handle(),
        identity_runtime.or_else(|| mob.identity_runtime_ref()),
        local_member_id,
        mob.mob_id().as_ref(),
        move |handle, current_member_id| async move {
            let member = local_roster_member(&current_member_id);
            handle
                .record_external_peer_wake_contact(&member, &peer_name, Some(mob_contact))
                .await
                .map_err(CrossMobError::Mob)?;
            let held = handle
                .get_member(&member)
                .await
                .map_err(CrossMobError::Mob)?
                .and_then(|entry| {
                    entry
                        .external_peer_descriptor(&peer_name)
                        .map(|peer| (peer.peer_id, peer.address.clone()))
                });
            if let Some((peer_id, peer_address)) = held {
                let _ = taken_by.set((member.as_str().to_string(), peer_id, peer_address));
            }
            Ok(())
        },
    )
    .await
    .map_err(WakeContactRefusal::Mob)?;
    // A link the mob no longer shows (it ended between the two reads) is
    // not recorded.
    let Some((member, peer_id, peer_address)) = held_link.get().cloned() else {
        return Ok(());
    };
    keep_cross_gateway_link(
        mob.runtime().persistent_metadata(),
        &CrossGatewayLink {
            v: CROSS_GATEWAY_LINK_VERSION,
            mob_id: mob.mob_id().to_string(),
            member,
            peer_name: remote_comms_name.to_string(),
            peer_id,
            peer_address,
            contact,
        },
    )
    .await
    .map_err(WakeContactRefusal::Record)
}

/// Why a wake contact given with a wire was not taken whole.
#[derive(Debug)]
pub(crate) enum WakeContactRefusal {
    /// The mob refused the contact: nothing is held and nothing is recorded.
    /// Or the mob took the contact and then failed the read of the member's
    /// link that the record is written from: the contact is held for the
    /// mob's process and nothing is recorded.
    Mob(CrossMobError),
    /// The mob took the contact and holds it for its process, and the
    /// gateway's own record of the link could not be written: the contact
    /// is not given again after a restart until the wire is made again.
    Record(crate::runtime::MetadataStoreError),
}

impl std::fmt::Display for WakeContactRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Mob(error) => write!(f, "{error}"),
            Self::Record(error) => write!(
                f,
                "the wire stands and its wake contact is held until this gateway stops, but \
                 the gateway's record of the link was not written ({error}); wire again to \
                 record it"
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// Cross-gateway link documents
// ---------------------------------------------------------------------------

/// Key prefix of the realm documents that record cross-gateway links.
pub(crate) const CROSS_GATEWAY_LINK_PREFIX: &str = "cross_gateway_link/";

/// The format version of the link documents this build writes and reads.
pub(crate) const CROSS_GATEWAY_LINK_VERSION: u32 = 1;

/// One member's link to a member of another gateway, as its own gateway
/// records it when `wire_local` is given the peer mob's wake contact: the
/// link (which member, which peer, at which endpoint) and that contact.
///
/// It is the gateway's record, not the mob's: a realm document of the
/// gateway's metadata store, one per link, under
/// [`CROSS_GATEWAY_LINK_PREFIX`]. The mob holds the contact only as a cache
/// for its process and is handed it again from here at its next first load.
/// A store that keeps no realm documents keeps no link.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CrossGatewayLink {
    /// The format version: [`CROSS_GATEWAY_LINK_VERSION`].
    pub(crate) v: u32,
    pub(crate) mob_id: String,
    /// The local member, as its mob's roster names it.
    pub(crate) member: String,
    /// The remote member's comms name: the name of the member's external
    /// peer edge.
    pub(crate) peer_name: String,
    /// The remote member's peer id and endpoint when the link was recorded,
    /// as the member's edge held them (typed, never a caller's spelling). A
    /// document whose member is wired to that name with another peer or
    /// endpoint names a link that ended, and is removed.
    pub(crate) peer_id: meerkat_core::comms::PeerId,
    pub(crate) peer_address: meerkat_core::comms::PeerAddress,
    /// The peer mob's wake contact.
    pub(crate) contact: TrustedPeerDescriptor,
}

/// The key prefix of one mob's link documents. The mob id's length comes
/// first, so no mob's prefix is the start of another mob's.
pub(crate) fn cross_gateway_link_prefix(mob_id: &str) -> String {
    format!("{CROSS_GATEWAY_LINK_PREFIX}{}:{mob_id}/", mob_id.len())
}

/// The key of one link's document: the mob, then the member (its length
/// first, for the same reason), then the peer's name.
pub(crate) fn cross_gateway_link_key(mob_id: &str, member: &str, peer_name: &str) -> String {
    format!(
        "{}{}:{member}/{peer_name}",
        cross_gateway_link_prefix(mob_id),
        member.len()
    )
}

/// Write (or replace) one link's document. A store that keeps no realm
/// documents keeps no link, and that is not an error.
pub(crate) async fn keep_cross_gateway_link(
    store: &Arc<dyn crate::runtime::PersistentMetadataStore>,
    link: &CrossGatewayLink,
) -> Result<(), crate::runtime::MetadataStoreError> {
    if store.realm_document_retention().is_none() {
        return Ok(());
    }
    let document = serde_json::to_string(link).map_err(|error| {
        crate::runtime::MetadataStoreError::Io(format!("encode cross-gateway link: {error}"))
    })?;
    store
        .set_realm_document(
            &cross_gateway_link_key(&link.mob_id, &link.member, &link.peer_name),
            Some(&document),
        )
        .await
}

/// Remove one link's document; removing an absent one is not an error.
pub(crate) async fn forget_cross_gateway_link(
    store: &Arc<dyn crate::runtime::PersistentMetadataStore>,
    mob_id: &str,
    member: &str,
    peer_name: &str,
) -> Result<(), crate::runtime::MetadataStoreError> {
    if store.realm_document_retention().is_none() {
        return Ok(());
    }
    store
        .set_realm_document(&cross_gateway_link_key(mob_id, member, peer_name), None)
        .await
}

/// Remove every link document of the mob `mob_id`: what the release of a
/// mob's records does for the links, which are kept as realm documents and
/// so are not among the mob's own rows. Answers how many went.
pub(crate) async fn forget_cross_gateway_links_of(
    store: &Arc<dyn crate::runtime::PersistentMetadataStore>,
    mob_id: &str,
) -> Result<usize, crate::runtime::MetadataStoreError> {
    if store.realm_document_retention().is_none() {
        return Ok(0);
    }
    let keys = store
        .realm_document_keys(&cross_gateway_link_prefix(mob_id))
        .await?;
    for key in &keys {
        store.set_realm_document(key, None).await?;
    }
    Ok(keys.len())
}

/// The gateway's link records as a mob runtime carries them: one slot of
/// the process, the same for every mob the gateway hosts (each link's key
/// names its mob), filled once where the runtime is composed with the
/// gateway's metadata store. It is how the one body of an unwire
/// ([`unwire_local_edge`]), which the RPC door and the Console both call
/// with nothing but their mob runtime, removes the link's document.
///
/// A slot that was never filled keeps nothing and removes nothing.
#[derive(Clone, Default)]
pub(crate) struct CrossGatewayLinkRecords {
    store: Arc<std::sync::OnceLock<Arc<dyn crate::runtime::PersistentMetadataStore>>>,
}

impl CrossGatewayLinkRecords {
    /// Fill the slot. The first store stays: a second fill changes nothing.
    pub(crate) fn attach(&self, store: Arc<dyn crate::runtime::PersistentMetadataStore>) {
        let _ = self.store.set(store);
    }

    /// Remove one link's document; nothing to do on an unfilled slot.
    pub(crate) async fn forget(
        &self,
        mob_id: &str,
        member: &str,
        peer_name: &str,
    ) -> Result<(), crate::runtime::MetadataStoreError> {
        match self.store.get() {
            Some(store) => forget_cross_gateway_link(store, mob_id, member, peer_name).await,
            None => Ok(()),
        }
    }
}

/// Hand the mob of `handle` the wake contacts its gateway recorded for its
/// members' cross-gateway links. Nobody is built, nothing is dialed and
/// nothing is asked: each contact goes into the mob's cache, from which the
/// mob sets it on a member's comms runtime when it installs the peer's
/// trust row.
///
/// The mob judges each document against the edge it stores. A document
/// whose member is no longer wired to that peer at that endpoint, or that
/// the mob refuses as not wired, names a link that ended and is removed. A
/// document this build cannot read is left as it is. The removal is by the
/// document's key: a wire of the same link to another endpoint that landed
/// between this read and the removal would lose the document it just wrote
/// (the mob keeps that wire's contact for its process; the same wire again
/// records it).
///
/// Answers whether the store's list of this mob's links was read: a load
/// whose list read failed has handed nothing and may be tried again.
pub(super) async fn supply_recorded_wake_contacts(
    store: &Arc<dyn crate::runtime::PersistentMetadataStore>,
    handle: &MobHandle,
) -> bool {
    if store.realm_document_retention().is_none() {
        return true;
    }
    let mob_id = handle.mob_id().to_string();
    let keys = match store
        .realm_document_keys(&cross_gateway_link_prefix(&mob_id))
        .await
    {
        Ok(keys) => keys,
        Err(error) => {
            tracing::warn!(
                mob_id = %mob_id,
                %error,
                "the recorded cross-gateway links were not read; their wake contacts are not \
                 given to the mob"
            );
            return false;
        }
    };
    for key in keys {
        let document = match store.realm_document(&key).await {
            Ok(Some(document)) => document,
            Ok(None) => continue,
            Err(error) => {
                tracing::warn!(mob_id = %mob_id, %error, "a cross-gateway link was not read");
                continue;
            }
        };
        let link = match serde_json::from_str::<CrossGatewayLink>(&document) {
            Ok(link) if link.v == CROSS_GATEWAY_LINK_VERSION && link.mob_id == mob_id => link,
            _ => {
                tracing::warn!(
                    mob_id = %mob_id,
                    "a cross-gateway link document of another format is left as it is"
                );
                continue;
            }
        };
        let member = AgentIdentity::from(link.member.as_str());
        let peer_name = link.peer_name.clone();
        let stands = match handle.get_member(&member).await {
            Ok(Some(entry)) => {
                entry
                    .external_peer_descriptor(&link.peer_name)
                    .is_some_and(|peer| {
                        peer.peer_id == link.peer_id && peer.address == link.peer_address
                    })
            }
            Ok(None) => false,
            Err(error) => {
                tracing::warn!(
                    mob_id = %mob_id,
                    %error,
                    "a recorded cross-gateway link was not judged; its contact is not given"
                );
                continue;
            }
        };
        let ended = if stands {
            match handle
                .record_external_peer_wake_contact(&member, &link.peer_name, Some(link.contact))
                .await
            {
                Ok(()) => false,
                // The mob holds no such edge (or the member is placed on
                // another host): the link ended.
                Err(meerkat_mob::MobError::WiringError(_)) => true,
                Err(error) => {
                    tracing::warn!(
                        mob_id = %mob_id,
                        %error,
                        "a recorded wake contact was not given to the mob"
                    );
                    false
                }
            }
        } else {
            true
        };
        if !ended {
            continue;
        }
        match store.set_realm_document(&key, None).await {
            Ok(()) => tracing::info!(
                mob_id = %mob_id,
                member = %member,
                peer_name = %peer_name,
                "the record of a cross-gateway link the mob no longer holds was removed"
            ),
            Err(error) => tracing::warn!(
                mob_id = %mob_id,
                %error,
                "the document of a cross-gateway link that ended was not removed"
            ),
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Trust a start found missing
// ---------------------------------------------------------------------------

/// What the key of a cross-gateway link's document says: the mob, the local
/// member and the remote member's comms name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CrossGatewayLinkName {
    pub(crate) mob_id: String,
    pub(crate) member: String,
    pub(crate) peer_name: String,
}

/// The names a link document's key holds, when the key has the form
/// [`cross_gateway_link_key`] writes. `None` for any other key: nothing is
/// guessed from one.
pub(crate) fn cross_gateway_link_name_of(key: &str) -> Option<CrossGatewayLinkName> {
    let rest = key.strip_prefix(CROSS_GATEWAY_LINK_PREFIX)?;
    let (mob_id, rest) = length_prefixed(rest)?;
    let rest = rest.strip_prefix('/')?;
    let (member, rest) = length_prefixed(rest)?;
    let peer_name = rest.strip_prefix('/')?;
    Some(CrossGatewayLinkName {
        mob_id: mob_id.to_string(),
        member: member.to_string(),
        peer_name: peer_name.to_string(),
    })
}

/// Split `text` of the form `<length>:<that many bytes><rest>` into those
/// bytes and the rest.
fn length_prefixed(text: &str) -> Option<(&str, &str)> {
    let (length, rest) = text.split_once(':')?;
    let length: usize = length.parse().ok()?;
    Some((rest.get(..length)?, rest.get(length..)?))
}

/// One piece of trust a gateway's start found missing, or holds and cannot
/// honour: the two kinds of members a later build wrote into the pairing
/// file are of the second sort.
///
/// A report only: no start is refused for one, and nothing is repaired,
/// paired or sent again because of one. Each entry says what the start
/// itself observed and nothing it would have to guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MissingTrust {
    /// The start found no signing key in a state directory that was already
    /// in use, and minted a new one at `path`. A peer that pinned the key
    /// the gateway had refuses this gateway until it is paired again.
    GatewayKeyMintedOverExistingState { path: String },
    /// The file of paired runtime hosts at `path` did not load, with the
    /// load's own error as `detail`: no pairing is in force.
    RuntimeHostPairingsUnreadable { path: String, detail: String },
    /// One record of that file does not decode in this build: its host key
    /// as the file writes it, and the decode's own reason.
    RuntimeHostPairingUnreadable { host_key: String, detail: String },
    /// The file of paired runtime hosts at `path` loaded, and holds members
    /// of its own, beside its table of hosts, that this build does not
    /// know: their names. A later build wrote them. This build keeps them
    /// and writes them back unchanged, and does not honour them.
    RuntimeHostPairingsMembersUnknown { path: String, members: Vec<String> },
    /// One record of that file reads, so its pairing is in force, and holds
    /// members this build does not know: its host key and the members'
    /// names. Kept and written back unchanged, and not honoured, as above.
    RuntimeHostPairingMembersUnknown {
        host_key: String,
        members: Vec<String>,
    },
    /// A recorded cross-gateway link this build cannot read, by the key of
    /// its document: its wake contact is not given to its mob. `link` holds
    /// what the key says, when it has the form this build writes.
    CrossGatewayLinkUnreadable {
        key: String,
        link: Option<CrossGatewayLinkName>,
    },
}

impl MissingTrust {
    /// The entry's kind, as the report spells it.
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::GatewayKeyMintedOverExistingState { .. } => {
                "gateway_key_minted_over_existing_state"
            }
            Self::RuntimeHostPairingsUnreadable { .. } => "runtime_host_pairings_unreadable",
            Self::RuntimeHostPairingUnreadable { .. } => "runtime_host_pairing_unreadable",
            Self::RuntimeHostPairingsMembersUnknown { .. } => {
                "runtime_host_pairings_members_unknown"
            }
            Self::RuntimeHostPairingMembersUnknown { .. } => "runtime_host_pairing_members_unknown",
            Self::CrossGatewayLinkUnreadable { .. } => "cross_gateway_link_unreadable",
        }
    }

    /// The entry as the init result and `meta/status` carry it.
    pub(crate) fn to_json(&self) -> serde_json::Value {
        let kind = self.kind();
        match self {
            Self::GatewayKeyMintedOverExistingState { path } => {
                serde_json::json!({ "kind": kind, "path": path })
            }
            Self::RuntimeHostPairingsUnreadable { path, detail } => {
                serde_json::json!({ "kind": kind, "path": path, "detail": detail })
            }
            Self::RuntimeHostPairingUnreadable { host_key, detail } => {
                serde_json::json!({ "kind": kind, "host_key": host_key, "detail": detail })
            }
            Self::RuntimeHostPairingsMembersUnknown { path, members } => {
                serde_json::json!({ "kind": kind, "path": path, "members": members })
            }
            Self::RuntimeHostPairingMembersUnknown { host_key, members } => {
                serde_json::json!({ "kind": kind, "host_key": host_key, "members": members })
            }
            Self::CrossGatewayLinkUnreadable { key, link } => {
                let mut entry = serde_json::json!({ "kind": kind, "key": key });
                if let Some(link) = link {
                    entry["mob_id"] = serde_json::Value::String(link.mob_id.clone());
                    entry["member"] = serde_json::Value::String(link.member.clone());
                    entry["peer_name"] = serde_json::Value::String(link.peer_name.clone());
                }
                entry
            }
        }
    }
}

/// Why a read of the recorded cross-gateway links is not whole. Whether a
/// link it did not read is unreadable is then not known, which is not the
/// same as none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LinksNotRead {
    /// The store refused the list of the link documents, with `error`: no
    /// document was read.
    List { error: String },
    /// The store refused `documents` documents of the list; `first_error`
    /// is its error for the first of them in key order. Every other
    /// document was read and judged.
    Documents {
        documents: usize,
        first_error: String,
    },
}

impl std::fmt::Display for LinksNotRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // The store's own text and nothing more: what a refused list
            // has read as since the report was added.
            Self::List { error } => f.write_str(error),
            Self::Documents {
                documents,
                first_error,
            } => write!(
                f,
                "recorded cross-gateway link documents that could not be read: {documents}; \
                 the first read's error: {first_error}"
            ),
        }
    }
}

/// What a gateway's start found of the trust it is missing: the entries it
/// could establish, and why its read of the recorded cross-gateway links
/// is not whole when the list of them, or a document of it, could not be
/// read (whether one of them is unreadable is then not known, which is not
/// the same as none).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct StartMissingTrust {
    pub(crate) entries: Vec<MissingTrust>,
    pub(crate) links_not_read: Option<LinksNotRead>,
}

impl StartMissingTrust {
    /// The report's members, as a gateway adds them to its init answer and
    /// as `meta/status` answers them: `missing_trust` only when there is an
    /// entry, `missing_trust_error` only when the read of the links is not
    /// whole. A start that has nothing to report has no member.
    pub(crate) fn members(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut members = serde_json::Map::new();
        if !self.entries.is_empty() {
            members.insert(
                "missing_trust".to_string(),
                serde_json::Value::Array(self.entries.iter().map(MissingTrust::to_json).collect()),
            );
        }
        if let Some(not_read) = &self.links_not_read {
            members.insert(
                "missing_trust_error".to_string(),
                serde_json::Value::String(not_read.to_string()),
            );
        }
        members
    }

    /// Add the report's members ([`Self::members`]) to `result`, the init
    /// result or the `meta/status` answer.
    pub(crate) fn write_into(&self, result: &mut serde_json::Value) {
        for (name, value) in self.members() {
            result[name.as_str()] = value;
        }
    }

    /// Write the report's ready-time warnings: one for the entries, with
    /// each kind and its count and nothing of an entry's path, key or name,
    /// and one when the store refused a read of the recorded links. A start
    /// that has nothing to report writes none.
    pub(crate) fn log_at_ready(&self) {
        if !self.entries.is_empty() {
            tracing::warn!(
                missing_trust_count = self.entries.len(),
                kinds = %self.kinds_for_log(),
                "the start found trust it is missing: nothing is refused, repaired or sent again \
                 for it (`missing_trust` in the init result names each)"
            );
        }
        match &self.links_not_read {
            None => {}
            Some(LinksNotRead::List { error }) => tracing::warn!(
                %error,
                "the recorded cross-gateway links could not be listed at ready: whether one of them \
                 is unreadable is not known (`missing_trust_error` in the init result)"
            ),
            Some(LinksNotRead::Documents {
                documents,
                first_error,
            }) => tracing::warn!(
                documents,
                error = %first_error,
                "recorded cross-gateway link documents could not be read at ready: whether one of \
                 them is unreadable is not known (`missing_trust_error` in the init result)"
            ),
        }
    }

    /// The entries' kinds with their counts, for a log line that carries
    /// no path, key or name: `kind=count`, in the order the kinds first
    /// appear.
    pub(crate) fn kinds_for_log(&self) -> String {
        let mut counts: Vec<(&'static str, usize)> = Vec::new();
        for entry in &self.entries {
            match counts.iter_mut().find(|(kind, _)| *kind == entry.kind()) {
                Some((_, count)) => *count += 1,
                None => counts.push((entry.kind(), 1)),
            }
        }
        counts
            .iter()
            .map(|(kind, count)| format!("{kind}={count}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// What a read of the recorded cross-gateway links established
/// ([`unreadable_cross_gateway_links`]).
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct UnreadableCrossGatewayLinks {
    /// The links this build cannot read, sorted by key.
    pub(crate) links: Vec<MissingTrust>,
    /// Why the read is not whole, when it is not.
    pub(crate) not_read: Option<LinksNotRead>,
}

/// The recorded cross-gateway links of `store` that this build cannot read:
/// a document that does not decode as a [`CrossGatewayLink`], one of another
/// format version, or one that names another mob than its key, which is how
/// [`supply_recorded_wake_contacts`] judges a document before it hands the
/// mob its contact, for every key of the form this build writes. (A key
/// under a mob's prefix that lacks the member part, which no write of this
/// build makes, is read as naming no mob here, while the supply still
/// compares its document's mob with the prefix's.) Sorted by key.
///
/// It only reads. A read the store refuses is said, never passed over: a
/// refused list leaves every link not known, and a refused document leaves
/// that link not known beside whatever the other documents established (the
/// supply warns and goes on; a report that went on in silence would write
/// not known as none). A document that is gone by the time it is read
/// records no link, and a store that keeps no realm documents holds none.
pub(crate) async fn unreadable_cross_gateway_links(
    store: &Arc<dyn crate::runtime::PersistentMetadataStore>,
) -> UnreadableCrossGatewayLinks {
    let mut read = UnreadableCrossGatewayLinks::default();
    if store.realm_document_retention().is_none() {
        return read;
    }
    let mut keys = match store.realm_document_keys(CROSS_GATEWAY_LINK_PREFIX).await {
        Ok(keys) => keys,
        Err(error) => {
            read.not_read = Some(LinksNotRead::List {
                error: error.to_string(),
            });
            return read;
        }
    };
    keys.sort();
    for key in keys {
        let document = match store.realm_document(&key).await {
            Ok(Some(document)) => document,
            Ok(None) => continue,
            Err(error) => {
                read.not_read = Some(match read.not_read.take() {
                    Some(LinksNotRead::Documents {
                        documents,
                        first_error,
                    }) => LinksNotRead::Documents {
                        documents: documents + 1,
                        first_error,
                    },
                    _ => LinksNotRead::Documents {
                        documents: 1,
                        first_error: error.to_string(),
                    },
                });
                continue;
            }
        };
        let link = cross_gateway_link_name_of(&key);
        let readable = serde_json::from_str::<CrossGatewayLink>(&document).is_ok_and(|stored| {
            stored.v == CROSS_GATEWAY_LINK_VERSION
                && link
                    .as_ref()
                    .is_none_or(|name| name.mob_id == stored.mob_id)
        });
        if !readable {
            read.links
                .push(MissingTrust::CrossGatewayLinkUnreadable { key, link });
        }
    }
    read
}

/// Build a [`TrustedPeerDescriptor`] for an external (non-inproc) peer.
///
/// The address scheme decides the policy:
///
/// * `inproc://...` — keep behaviour aligned with
///   [`build_inproc_peer_spec`]: pubkey is optional and an unsigned
///   descriptor is acceptable.
/// * `tcp://...` / `uds://...` — fail closed unless a non-zero 32-byte
///   pubkey is supplied. meerkat-comms keys its trust store by pubkey;
///   admitting an all-zero pubkey would let any sender in.
fn build_external_peer_spec(
    comms_name: &str,
    peer_id: &str,
    address: &str,
    pubkey: Option<[u8; 32]>,
) -> Result<TrustedPeerDescriptor, CrossMobError> {
    let is_inproc = address.starts_with("inproc://");
    match (is_inproc, pubkey) {
        (true, None) => TrustedPeerDescriptor::test_only_unsigned(comms_name, peer_id, address)
            .map_err(CrossMobError::PeerSpec),
        (true, Some(bytes)) => {
            TrustedPeerDescriptor::unsigned_with_pubkey(comms_name, peer_id, bytes, address)
                .map_err(CrossMobError::PeerSpec)
        }
        (false, None) => Err(CrossMobError::MissingPeerPubkey { mob_id: None }),
        (false, Some(bytes)) => {
            if bytes == [0u8; 32] {
                return Err(CrossMobError::MissingPeerPubkey { mob_id: None });
            }
            TrustedPeerDescriptor::unsigned_with_pubkey(comms_name, peer_id, bytes, address)
                .map_err(CrossMobError::PeerSpec)
        }
    }
}

/// Build an UNSIGNED TCP peer descriptor (test/fixture helper).
///
/// Uses the comms-layer address scheme `tcp://host:port` and goes through
/// [`TrustedPeerDescriptor::test_only_unsigned`], so the result carries no
/// pubkey and is rejected by every fail-closed wire path in this module.
/// Production callers get signed descriptors from the wire/lookup flow
/// (which routes through `build_external_peer_spec` with a real pubkey);
/// this helper exists for tests that assert address canonicalization.
pub fn build_tcp_peer_spec(
    comms_name: &str,
    peer_id: &str,
    address: &str,
) -> Result<TrustedPeerDescriptor, CrossMobError> {
    TrustedPeerDescriptor::test_only_unsigned(comms_name, peer_id, format!("tcp://{address}"))
        .map_err(CrossMobError::PeerSpec)
}

/// Build an UNSIGNED UDS peer descriptor (test/fixture helper).
///
/// Uses the comms-layer address scheme `uds:///path` (triple slash -
/// `uds://` + absolute path). See [`build_tcp_peer_spec`] for why this
/// stays unsigned and what production callers use instead.
pub fn build_uds_peer_spec(
    comms_name: &str,
    peer_id: &str,
    path: &str,
) -> Result<TrustedPeerDescriptor, CrossMobError> {
    let normalized = if let Some(stripped) = path.strip_prefix('/') {
        stripped
    } else {
        path
    };
    TrustedPeerDescriptor::test_only_unsigned(comms_name, peer_id, format!("uds:///{normalized}"))
        .map_err(CrossMobError::PeerSpec)
}

fn mob_inproc_namespace(runtime: &UnifiedRuntime) -> Result<String, CrossMobError> {
    mob_inproc_namespace_for_id(&runtime.mob_id())
}

pub(super) fn mob_inproc_namespace_for_id(mob_id: &str) -> Result<String, CrossMobError> {
    meerkat_core::mob_realm_id(mob_id)
        .map(|realm| realm.as_str().to_string())
        .map_err(|error| CrossMobError::InprocAlias(error.to_string()))
}

fn alias_already_installed(namespace: &str, name: &str, pubkey: PubKey) -> bool {
    InprocRegistry::global()
        .peers_in_namespace(namespace)
        .into_iter()
        .any(|peer| peer.name == name && peer.pubkey == pubkey)
}

fn ensure_alias_slot(
    namespace: &str,
    canonical_namespace: &str,
    name: &str,
    pubkey: PubKey,
) -> Result<(), String> {
    let registry = InprocRegistry::global();
    for peer in InprocRegistry::global().peers_in_namespace(namespace) {
        if peer.name == name && peer.pubkey != pubkey {
            let old_route_is_live = registry
                .peers_in_namespace(canonical_namespace)
                .into_iter()
                .any(|canonical| canonical.name == name && canonical.pubkey == peer.pubkey);
            if old_route_is_live {
                return Err(format!(
                    "namespace {namespace:?} already binds name {name:?} to another live peer"
                ));
            }
            // A clean runtime restart rotates the member pubkey and removes
            // its canonical route, but an opposite-namespace alias can
            // survive. Remove only when the old pubkey is no longer canonical
            // in the target namespace; never displace a live peer.
            registry.unregister_in_namespace(namespace, &peer.pubkey);
            continue;
        }
        if peer.pubkey == pubkey && peer.name != name {
            let canonical_name_matches = registry
                .peers_in_namespace(canonical_namespace)
                .into_iter()
                .any(|canonical| canonical.name == name && canonical.pubkey == pubkey);
            if !canonical_name_matches {
                return Err(format!(
                    "namespace {namespace:?} already binds peer {pubkey:?} as {:?}",
                    peer.name
                ));
            }
            registry.unregister_in_namespace(namespace, &peer.pubkey);
        }
    }
    Ok(())
}

/// Install the route by which `namespace` reaches the member `name` of
/// `canonical_namespace`: an alias of that member's own inbox. `Ok(true)`
/// when this call installed it, `Ok(false)` when it was already there (it is
/// then re-pointed at the member's inbox of now).
/// Refuses displacement: a wire must never evict an unrelated inproc route.
///
/// The one owner of a cross-namespace route install: the bilateral
/// same-process wire installs both directions through it, and a one-sided
/// local wire installs its own direction.
pub(super) fn install_route_alias(
    namespace: &str,
    canonical_namespace: &str,
    name: &str,
    pubkey: PubKey,
    side: &str,
) -> Result<bool, RouteNotInstalled> {
    let registry = InprocRegistry::global();
    ensure_alias_slot(namespace, canonical_namespace, name, pubkey)
        .map_err(RouteNotInstalled::Refused)?;
    let sender = registry
        .get_by_pubkey_in_namespace(canonical_namespace, &pubkey)
        .ok_or_else(|| member_not_there(side, name, canonical_namespace))?;
    register_route_alias(namespace, canonical_namespace, name, pubkey, sender, side)
}

/// Why [`install_route_alias`] installed no route.
pub(super) enum RouteNotInstalled {
    /// The member is not registered in its own namespace now: it is not
    /// built, or its inbox left while the route was being installed (the
    /// registry refuses a route to an inbox that left). Nothing is wrong
    /// with the installer: the member's next wake installs its route.
    MemberNotThere(String),
    /// The route would displace another entry, or the registry refused it
    /// for another reason.
    Refused(String),
}

impl RouteNotInstalled {
    pub(super) fn into_message(self) -> String {
        match self {
            Self::MemberNotThere(message) | Self::Refused(message) => message,
        }
    }
}

fn member_not_there(side: &str, name: &str, canonical_namespace: &str) -> RouteNotInstalled {
    RouteNotInstalled::MemberNotThere(format!(
        "{side} peer {name:?} is not registered in {canonical_namespace:?}"
    ))
}

/// The second step of [`install_route_alias`]: register `sender`, the inbox
/// read for the member, as the route of `namespace`. The member can leave
/// between the read and this step (it is released to rest, or replaced);
/// the registry then refuses the route, and the answer is the one for a
/// member that is not there.
fn register_route_alias(
    namespace: &str,
    canonical_namespace: &str,
    name: &str,
    pubkey: PubKey,
    sender: meerkat_comms::InboxSender,
    side: &str,
) -> Result<bool, RouteNotInstalled> {
    let registry = InprocRegistry::global();
    // A route that is already there is re-pointed at the member's inbox of
    // now. The registry removes a route with the inbox it leads to when that
    // inbox leaves through its own runtime, so what is found here is the
    // member's current inbox or a route somebody registered to another one.
    // It stays the earlier wire's route (`Ok(false)`).
    let already_installed = alias_already_installed(namespace, name, pubkey);
    if already_installed {
        registry.unregister_in_namespace(namespace, &pubkey);
    }
    let outcome = registry.register_with_meta_in_namespace(
        namespace,
        name,
        pubkey,
        sender,
        PeerMeta::default(),
    );
    match outcome {
        meerkat_comms::RegistrationOutcome::Registered => Ok(!already_installed),
        // The member's inbox left after it was read: the member is not
        // there now, as when the read finds nothing.
        meerkat_comms::RegistrationOutcome::Rejected {
            reason: meerkat_comms::RegistrationRejection::InboxGone,
        } => Err(member_not_there(side, name, canonical_namespace)),
        // 0.8.23: name-occupied displacement fails closed as
        // Rejected(NameOccupied); ReplacedPubkey is the one surviving
        // displacement shape (same pubkey evicting its own old name) and
        // keeps meta's fail-closed posture here. Any other refusal of the
        // registry is not installed either.
        outcome => Err(RouteNotInstalled::Refused(format!(
            "{side} alias installation failed: {outcome:?}"
        ))),
    }
}

/// Install the routing aliases that make two isolated mob namespaces able to
/// deliver the structurally trusted cross-runtime edge. Refuses displacement:
/// topology mutation must never evict an unrelated inproc route. A failed
/// second direction removes the first when this call installed it.
fn register_cross_namespace_aliases(
    source_namespace: &str,
    source_comms_name: &str,
    source_pubkey: [u8; 32],
    target_namespace: &str,
    target_comms_name: &str,
    target_pubkey: [u8; 32],
) -> Result<(), String> {
    let source_pubkey = PubKey::new(source_pubkey);
    let target_pubkey = PubKey::new(target_pubkey);
    let target_installed = install_route_alias(
        source_namespace,
        target_namespace,
        target_comms_name,
        target_pubkey,
        "target",
    )
    .map_err(RouteNotInstalled::into_message)?;
    if let Err(error) = install_route_alias(
        target_namespace,
        source_namespace,
        source_comms_name,
        source_pubkey,
        "source",
    )
    .map_err(RouteNotInstalled::into_message)
    {
        if target_installed {
            InprocRegistry::global().unregister_in_namespace(source_namespace, &target_pubkey);
        }
        return Err(error);
    }
    Ok(())
}

/// The route a one-sided local wire (`wire_local`) installed in the local
/// mob's namespace, so a failed trust install can take back exactly that.
pub(crate) struct LocalWireRoute {
    namespace: String,
    pubkey: PubKey,
    installed: bool,
}

impl LocalWireRoute {
    /// Remove the route when [`install_local_wire_route`] installed it. A
    /// route that was already there belongs to an earlier wire and stays.
    pub(crate) fn roll_back(self) {
        if self.installed {
            InprocRegistry::global().unregister_in_namespace(&self.namespace, &self.pubkey);
        }
    }

    /// Remove the route after the local member was unwired from `peer_name`.
    /// The route stays while another member of the local mob is still wired
    /// to that peer, as on the bilateral unwire.
    pub(crate) async fn remove_unless_referenced(self, handle: &MobHandle, peer_name: &str) {
        if !handle_references_peer(handle, peer_name).await {
            InprocRegistry::global().unregister_in_namespace(&self.namespace, &self.pubkey);
        }
    }
}

/// The namespace of the mob an in-process descriptor's comms name belongs
/// to: `None` for a socket address or a name that is no member comms name.
pub(super) fn inproc_peer_namespace(spec: &TrustedPeerDescriptor) -> Option<String> {
    if !matches!(
        spec.address.transport,
        meerkat_core::comms::PeerTransport::Inproc
    ) {
        return None;
    }
    let name = spec
        .name
        .as_str()
        .parse::<meerkat_core::MemberCommsName>()
        .ok()?;
    mob_inproc_namespace_for_id(name.mob_id()).ok()
}

/// The local mob's namespace and the namespace of the mob `spec` names, when
/// `spec` is an in-process descriptor of a member of ANOTHER mob. A member of
/// the local mob is routed by its own registration and needs no alias.
fn other_mob_namespaces(
    local_mob_id: &str,
    spec: &TrustedPeerDescriptor,
) -> Result<Option<(String, String)>, CrossMobError> {
    let Some(peer_namespace) = inproc_peer_namespace(spec) else {
        return Ok(None);
    };
    let local_namespace = mob_inproc_namespace_for_id(local_mob_id)?;
    if peer_namespace == local_namespace {
        return Ok(None);
    }
    Ok(Some((local_namespace, peer_namespace)))
}

/// The route half of a one-sided local wire. Trust alone does not deliver
/// between two isolated mobs of one process: the sending mob's namespace
/// must route the peer's name to the peer's inbox, as the bilateral
/// same-process wire arranges for both directions.
///
/// When `spec` names a live member of another mob in this process, this
/// installs that route in the local mob's namespace and returns the
/// descriptor carrying the member's own key (a caller that only has the
/// member's peer info has no key to supply). The registered key must derive
/// the peer id the caller named, and equal a key the caller supplied: a name
/// alone never selects an inbox. A mismatch is refused before anything is
/// installed.
///
/// A member comms name that no mob of this process has live is left as it
/// is when the caller supplied a key (no route, the descriptor unchanged).
/// Without a key it is refused in plain words: an in-process address
/// reaches no other process, and there is no key to describe the member by.
pub(crate) fn install_local_wire_route(
    local_mob_id: &str,
    spec: TrustedPeerDescriptor,
) -> Result<(TrustedPeerDescriptor, Option<LocalWireRoute>), CrossMobError> {
    let Some(peer_namespace) = inproc_peer_namespace(&spec) else {
        return Ok((spec, None));
    };
    let local_namespace = mob_inproc_namespace_for_id(local_mob_id)?;
    if peer_namespace == local_namespace {
        // A member of this mob: its own registration routes it, and its
        // mob's own wiring wires it. Without a key there is nothing to
        // describe it by here either.
        if spec.pubkey == [0u8; 32] {
            return Err(CrossMobError::PeerSpec(format!(
                "{:?} is a member of this mob: wire_local wires a member to a peer of another \
                 mob, and two members of one mob are wired by the mob's own wiring",
                spec.name.as_str()
            )));
        }
        return Ok((spec, None));
    }
    let Some(member) = InprocRegistry::global()
        .peers_in_namespace(&peer_namespace)
        .into_iter()
        .find(|peer| peer.name == spec.name.as_str())
    else {
        if spec.pubkey == [0u8; 32] {
            return Err(not_live_in_this_process(&spec));
        }
        return Ok((spec, None));
    };
    let key = *member.pubkey.as_bytes();
    if member.pubkey.to_peer_id() != spec.peer_id
        || (spec.pubkey != [0u8; 32] && spec.pubkey != key)
    {
        return Err(CrossMobError::InprocAlias(format!(
            "{:?} is a live member of this process under another peer id or key; read its peer info again",
            spec.name.as_str()
        )));
    }
    // The route is an entry of the local namespace under the member's key.
    // A key the local namespace holds under another name is somebody else's
    // entry (a member of this mob, or another route): the wire is refused
    // and that entry stays.
    if InprocRegistry::global()
        .peers_in_namespace(&local_namespace)
        .into_iter()
        .any(|peer| peer.pubkey == member.pubkey && peer.name != spec.name.as_str())
    {
        return Err(CrossMobError::InprocAlias(format!(
            "this mob already holds that key under another name, so {:?} cannot be wired in-process",
            spec.name.as_str()
        )));
    }
    let installed = match install_route_alias(
        &local_namespace,
        &peer_namespace,
        spec.name.as_str(),
        member.pubkey,
        "remote",
    ) {
        Ok(installed) => installed,
        // The member left while its route was being installed (it was
        // released to rest): the answer is the one for a member that is not
        // built, above.
        Err(RouteNotInstalled::MemberNotThere(_)) => {
            if spec.pubkey == [0u8; 32] {
                return Err(not_live_in_this_process(&spec));
            }
            return Ok((spec, None));
        }
        Err(RouteNotInstalled::Refused(error)) => return Err(CrossMobError::InprocAlias(error)),
    };
    Ok((
        spec.with_pubkey(key),
        Some(LocalWireRoute {
            namespace: local_namespace,
            pubkey: member.pubkey,
            installed,
        }),
    ))
}

/// The refusal of a keyless in-process wire to a member comms name that no
/// mob of this process has live. It is the answer for a name no mob has at
/// all, too: the two are not told apart.
fn not_live_in_this_process(spec: &TrustedPeerDescriptor) -> CrossMobError {
    CrossMobError::PeerSpec(format!(
        "{:?} is not a live member of a mob in this process. If this process hosts it and it is \
         not running, pass its key (remote_pubkey_b64, from its peer info). If another process \
         hosts it, an in-process address does not reach it: wire it by the dialable address and \
         key its peer info reports (a member gets a dialable address from its gateway's \
         member_comms_address; member_comms_tcp() or memberCommsTcp() in the SDKs)",
        spec.name.as_str()
    ))
}

/// [`install_local_wire_route`] for a caller that must learn nothing about
/// the other mobs of this process: the descriptor is treated as naming a
/// member no mob of this process has. No route is installed and no key is
/// filled in; a keyless in-process descriptor of a member comms name gets
/// the refusal of [`not_live_in_this_process`], word for word.
pub(crate) fn local_wire_without_route(
    local_mob_id: &str,
    spec: TrustedPeerDescriptor,
) -> Result<(TrustedPeerDescriptor, Option<LocalWireRoute>), CrossMobError> {
    if other_mob_namespaces(local_mob_id, &spec)?.is_some() && spec.pubkey == [0u8; 32] {
        return Err(not_live_in_this_process(&spec));
    }
    Ok((spec, None))
}

/// Whether a one-sided local wire may look at the other mobs of this
/// process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SameProcessPeers {
    /// The operator's wire: a live member of another mob in this process is
    /// described by its own key and routed.
    Resolve,
    /// A caller that must learn nothing about another mob: every name is
    /// treated as one no mob of this process has
    /// ([`local_wire_without_route`]).
    Unresolved,
}

/// A wire is never replaced. When `member` is already wired to `spec`'s peer
/// name with ANOTHER endpoint (another peer id, so another key, or another
/// address), the wire is refused in plain words that name the remedy, before
/// anything is installed. The identical edge passes: wiring it again changes
/// nothing.
async fn refuse_replacing_wire(
    handle: &MobHandle,
    member: &AgentIdentity,
    member_alias: &str,
    spec: &TrustedPeerDescriptor,
) -> Result<(), CrossMobError> {
    let Some(entry) = handle
        .get_member(member)
        .await
        .map_err(CrossMobError::Mob)?
    else {
        // No such member: the wire itself answers that.
        return Ok(());
    };
    let Some(existing) = entry.external_peer_descriptor(spec.name.as_str()) else {
        return Ok(());
    };
    // A keyless in-process descriptor names its key by its peer id.
    let same_key = spec.pubkey == [0u8; 32] || existing.pubkey == spec.pubkey;
    if existing.peer_id == spec.peer_id && existing.address == spec.address && same_key {
        return Ok(());
    }
    Err(CrossMobError::PeerSpec(format!(
        "{member_alias:?} is already wired to {:?} with another endpoint (peer id {} at {}), and \
         a wire is never replaced: unwire both sides first (unwire_local on each side, with the \
         other member's current peer info), then wire again",
        spec.name.as_str(),
        existing.peer_id,
        existing.address,
    )))
}

/// The local half of a one-sided wire, for a roster member already resolved
/// under its authority: refuse a wire that would replace an edge, install
/// the route of a same-process peer, then the trust; a failed trust takes
/// back the route this call installed. Once the wire is committed, the
/// member's links to in-process members of other mobs are read from its row
/// (`cross_mob_routes`): a wire to a member that is not built holds its link
/// from here on, so a peer message can wake that member. The one body of
/// `UnifiedRuntime::wire_local` and the Console's `wire_local`.
pub(crate) async fn wire_local_edge(
    handle: &MobHandle,
    member: AgentIdentity,
    member_alias: &str,
    spec: TrustedPeerDescriptor,
    peers: SameProcessPeers,
) -> Result<(), CrossMobError> {
    refuse_replacing_wire(handle, &member, member_alias, &spec).await?;
    let mob_id = handle.mob_id().to_string();
    // Route first, then trust: a route without trust delivers nothing, and
    // taking it back needs no second member mutation.
    let (spec, route) = match peers {
        SameProcessPeers::Resolve => install_local_wire_route(&mob_id, spec)?,
        SameProcessPeers::Unresolved => local_wire_without_route(&mob_id, spec)?,
    };
    // A key a member of this mob is seated under is never routed to
    // another mob's member, built or not.
    let wired = match super::cross_mob_routes::refuse_locally_seated_key(&mob_id, &spec) {
        Ok(()) => handle
            .wire(member.clone(), PeerTarget::External(spec))
            .await
            .map_err(CrossMobError::Mob),
        Err(refusal) => Err(refusal),
    };
    match &wired {
        Ok(()) => super::cross_mob_routes::sync_member_links(handle, &member).await,
        Err(_) => {
            if let Some(route) = route {
                route.roll_back();
            }
        }
    }
    wired
}

/// The local half of an unwire, for a roster member already resolved under
/// its authority: the trust goes, and the route this mob's namespace holds
/// under the peer's name goes with it unless another member of the mob is
/// still wired to that peer. The member's link to an in-process member of
/// another mob goes first, before the row changes (`cross_mob_routes`); an
/// unwire that fails reads the link back from the row. The one body of
/// `UnifiedRuntime::unwire_local` and the Console's `unwire_local`.
///
/// The gateway's record of the link ends here too, for every caller: once
/// the edge is gone, the link's document is removed through `links`, the
/// slot the mob runtime carries ([`CrossGatewayLinkRecords`]). A runtime
/// whose slot was never filled (a rig that composes no gateway, a host
/// without a metadata store) keeps no link documents: it unwires as before
/// and removes nothing.
pub(crate) async fn unwire_local_edge(
    handle: &MobHandle,
    member: AgentIdentity,
    spec: TrustedPeerDescriptor,
    links: &CrossGatewayLinkRecords,
) -> Result<(), CrossMobError> {
    let mob_id = handle.mob_id().to_string();
    let (spec, route) = installed_local_wire_route(&mob_id, spec)?;
    let peer_name = spec.name.as_str().to_string();
    super::cross_mob_routes::drop_member_link(&mob_id, &member, &peer_name);
    if let Err(error) = handle
        .unwire(member.clone(), PeerTarget::External(spec))
        .await
    {
        // The edge is still in the row, so the link is still held.
        super::cross_mob_routes::sync_member_links(handle, &member).await;
        return Err(CrossMobError::Mob(error));
    }
    // The link ended: the gateway's record of it goes. A removal the store
    // refused is told, not hidden.
    if let Err(error) = links.forget(&mob_id, member.as_str(), &peer_name).await {
        tracing::warn!(
            mob_id = %mob_id,
            %error,
            "the record of an unwired cross-gateway link was not removed"
        );
    }
    if let Some(route) = route {
        route.remove_unless_referenced(handle, &peer_name).await;
    }
    Ok(())
}

/// The route this mob's namespace holds under `spec`'s peer name, found
/// before the local member is unwired from it, and the descriptor carrying
/// that route's key when the caller supplied none and named the route's own
/// peer id (the wire stored the member under its own key). The route is
/// found by name: the trust is removed by name too, so an unwire with a peer
/// id of another incarnation of the member (a read after a respawn) takes
/// the route with the trust. `None` when this mob's namespace routes no such
/// peer.
pub(crate) fn installed_local_wire_route(
    local_mob_id: &str,
    spec: TrustedPeerDescriptor,
) -> Result<(TrustedPeerDescriptor, Option<LocalWireRoute>), CrossMobError> {
    let Some((local_namespace, _)) = other_mob_namespaces(local_mob_id, &spec)? else {
        return Ok((spec, None));
    };
    let Some(route) = InprocRegistry::global()
        .peers_in_namespace(&local_namespace)
        .into_iter()
        .find(|peer| peer.name == spec.name.as_str())
    else {
        return Ok((spec, None));
    };
    let spec = if spec.pubkey == [0u8; 32] && route.pubkey.to_peer_id() == spec.peer_id {
        spec.with_pubkey(*route.pubkey.as_bytes())
    } else {
        spec
    };
    Ok((
        spec,
        Some(LocalWireRoute {
            namespace: local_namespace,
            pubkey: route.pubkey,
            installed: true,
        }),
    ))
}

async fn handle_references_peer(handle: &MobHandle, peer_id: &str) -> bool {
    handle
        .list_members_including_retiring()
        .await
        .iter()
        .any(|member| member.wired_to.iter().any(|peer| peer.as_str() == peer_id))
}

fn unregister_cross_namespace_aliases(
    source_namespace: &str,
    source_pubkey: [u8; 32],
    target_pubkey: [u8; 32],
    source_still_references_target: bool,
    target_namespace: &str,
    target_still_references_source: bool,
) {
    let registry = InprocRegistry::global();
    if !source_still_references_target {
        registry.unregister_in_namespace(source_namespace, &PubKey::new(target_pubkey));
    }
    if !target_still_references_source {
        registry.unregister_in_namespace(target_namespace, &PubKey::new(source_pubkey));
    }
}

/// The mobs this host serves beside its default mob, as its control
/// listener asks for them.
///
/// It holds a resolver and nothing else of a mob: which mobs the host
/// serves, and whether one is loaded, are the mob set's facts, asked per
/// request. The question whether a mob is served reads the set's records
/// and loads nothing; the handler for a mob is the resolve, which is the
/// one lookup that loads a mob the set has not loaded.
struct HostedControlMobs {
    mobs: super::MobResolver,
    /// The host's keyed inject plane: one per host, sealed once by the
    /// gateway's composition. The receiver for a mob is asked of it per
    /// request.
    keyed_inject: crate::runtime::keyed_inject::KeyedInjectSlot,
    /// Whether the launch is a candidate launch, which rewires no member
    /// and admits no member input in any mob.
    candidate_launch: bool,
    /// The host's contact directory, as the host holds it when a delivery
    /// arrives.
    contacts: crate::runtime::cross_mob_control::ContactDirectorySlot,
    /// Where the host tells the readers of a member's events of a report
    /// from another mob.
    host_events: super::HostMemberEvents,
}

impl HostedControlMobs {
    /// What the host's keyed inject plane serves for the mob `mob_id`: the
    /// plane's own answer while it is not composed or does not serve, and
    /// otherwise the plane's receiver for that mob, which reads the mob's
    /// identity runtime when the request arrives. A plane whose receiver
    /// serves the default mob alone has none for another mob and does not
    /// serve it: a keyed inject signed for one mob is never delivered into
    /// another.
    async fn keyed_inject_of(
        &self,
        mob_id: &meerkat_mob::MobId,
    ) -> crate::runtime::keyed_inject::KeyedInjectServing {
        use crate::runtime::keyed_inject::{KeyedInjectServing, NotServedCause};
        let plane = self
            .keyed_inject
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        match plane {
            KeyedInjectServing::Serving(receiver) => match receiver.for_mob(mob_id).await {
                Some(of_the_mob) => KeyedInjectServing::Serving(of_the_mob),
                None => KeyedInjectServing::NotServed(NotServedCause::NotIdentityFirst),
            },
            not_serving => not_serving,
        }
    }
}

impl crate::runtime::cross_mob_control::ControlHostedMobRouter for HostedControlMobs {
    fn serves<'a>(
        &'a self,
        mob_id: &'a meerkat_mob::MobId,
    ) -> crate::runtime::cross_mob_control::HostedMobAnswer<'a, bool> {
        Box::pin(async move { self.mobs.served_mob_id(Some(mob_id)).await.is_ok() })
    }

    fn handler_for<'a>(
        &'a self,
        mob_id: &'a meerkat_mob::MobId,
        verb: crate::runtime::cross_mob_control::ControlVerb,
    ) -> crate::runtime::cross_mob_control::HostedMobAnswer<
        'a,
        Option<std::sync::Arc<dyn crate::runtime::cross_mob_control::ControlHandler>>,
    > {
        use crate::runtime::cross_mob_control::{
            ControlHandler, MEMBERS_APART_READ_WAIT, MobHandleControlHandler,
        };
        Box::pin(async move {
            // The resolve is the one lookup that loads a mob the set has
            // not loaded.
            let asked = self.mobs.resolve(Some(mob_id)).await.ok()?;
            // A member the mob keeps apart from other callers is no member
            // for a peer gateway: the handler asks the record of the mob it
            // serves, as the launch handler asks the default mob's. That
            // record owes its first read from the moment the mob is loaded,
            // and this request can be the one that loaded it: while the
            // read is on its first attempt the request waits for it, at
            // most the control channel's own bound, and marks nothing for
            // anyone else who waits. A read still owed after that answers
            // every name as a name no member has. A keyed verb does not
            // wait here: the delivery seam built for a keyed request waits
            // for the same read, and a request waits once.
            let mob = if verb.is_keyed_inject_plane() {
                asked
            } else {
                // Nothing of the mob is held while the request waits. The
                // wait is for this mob's own read first (the host marked
                // it owed before the set built the mob, so a request that
                // made the host load the mob finds the mark), then for the
                // record's first reads: one bound in all.
                let record = asked.mob_runtime().private_owners().clone();
                drop(asked);
                record
                    .read_of_the_mob_awaited(mob_id.as_str(), MEMBERS_APART_READ_WAIT)
                    .await;
                // The mob as it is after the wait, not as it was before it:
                // read from what is loaded, which asks the mob set nothing
                // and is no resolve. Only a mob that is no longer loaded
                // (it was closed while the request waited) is resolved a
                // second time.
                match self.mobs.resolve_if_loaded(mob_id) {
                    Some(as_it_is_now) => as_it_is_now,
                    None => self.mobs.resolve(Some(mob_id)).await.ok()?,
                }
            };
            // The mob's identity runtime as it is attached now: a host may
            // attach one to a mob after the listener started.
            let mut handler = match mob.identity_runtime() {
                Some(identities) => {
                    MobHandleControlHandler::with_identity_runtime(mob.mob_handle(), identities)
                }
                None => MobHandleControlHandler::new(mob.mob_handle()),
            };
            if let Some(service) = mob.mob_runtime().session_service() {
                handler = handler.with_session_service(std::sync::Arc::clone(service));
            }
            if verb.is_keyed_inject_plane() {
                handler = handler.with_keyed_inject_slot(std::sync::Arc::new(
                    std::sync::RwLock::new(self.keyed_inject_of(mob_id).await),
                ));
            }
            let handler = handler.with_candidate_launch(self.candidate_launch);
            let handler =
                handler.with_inject_context(crate::runtime::cross_mob_control::InjectContext {
                    member_model_config: mob.mob_runtime().member_model_config(),
                    contacts: std::sync::Arc::clone(&self.contacts),
                    host_events: Some(self.host_events.clone()),
                });
            let handler = handler.with_members_apart(
                crate::runtime::cross_mob_control::MembersApart::of_the_runtime(
                    mob.mob_runtime().private_owners().clone(),
                ),
            );
            Some(std::sync::Arc::new(handler) as std::sync::Arc<dyn ControlHandler>)
        })
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn installs_with_external(
        local: &str,
        peer_id: &str,
    ) -> meerkat_contracts::wire::MobRouteInstallsResult {
        meerkat_contracts::wire::MobRouteInstallsResult {
            outstanding: Vec::new(),
            outstanding_external: vec![
                meerkat_contracts::wire::WireExternalRouteInstallObligation {
                    local: local.to_string(),
                    peer_id: peer_id.to_string(),
                    peer_name: "remote-mob/worker/remote".to_string(),
                    host: meerkat_contracts::wire::WireHostRef("host-a".to_string()),
                },
            ],
            complete: false,
        }
    }

    fn placed_plane(address: &str) -> crate::runtime::cross_mob_control::MemberPlane {
        let pubkey = [9u8; 32];
        crate::runtime::cross_mob_control::MemberPlane::Placed(
            TrustedPeerDescriptor::unsigned_with_pubkey(
                "remote-mob/worker/b2",
                meerkat_core::comms::PeerId::from_ed25519_pubkey(&pubkey).to_string(),
                pubkey,
                address,
            )
            .expect("placed descriptor"),
        )
    }

    /// A link record as a wire with a wake contact writes it.
    fn a_link(mob_id: &str, member: &str, peer_name: &str) -> CrossGatewayLink {
        let pubkey = [7u8; 32];
        let contact = TrustedPeerDescriptor::unsigned_with_pubkey(
            "remote-mob/worker/wake",
            meerkat_core::comms::PeerId::from_ed25519_pubkey(&pubkey).to_string(),
            pubkey,
            "tcp://remote-host.test:4200",
        )
        .expect("a wake contact");
        CrossGatewayLink {
            v: CROSS_GATEWAY_LINK_VERSION,
            mob_id: mob_id.to_string(),
            member: member.to_string(),
            peer_name: peer_name.to_string(),
            peer_id: contact.peer_id,
            peer_address: contact.address.clone(),
            contact,
        }
    }

    /// The key of a link's document is read back into the names it was made
    /// of, whatever those names hold, and no other key is read as one.
    #[test]
    fn a_link_documents_key_is_read_back_into_its_names_and_no_other_key_is() {
        for (mob_id, member, peer_name) in [
            ("ops", "lead", "remote-mob/worker/b2"),
            (
                "a/mob:with/marks",
                "a:member/7",
                "peer/with/slashes:and:colons",
            ),
            ("möb", "mëmber", "pëer"),
        ] {
            assert_eq!(
                cross_gateway_link_name_of(&cross_gateway_link_key(mob_id, member, peer_name)),
                Some(CrossGatewayLinkName {
                    mob_id: mob_id.to_string(),
                    member: member.to_string(),
                    peer_name: peer_name.to_string(),
                })
            );
        }
        for key in [
            "another_prefix/3:ops/4:lead/peer",
            "cross_gateway_link/ops/lead/peer",
            "cross_gateway_link/9:ops/4:lead/peer",
            "cross_gateway_link/3:ops/4:lead",
            "cross_gateway_link/3:ops-4:lead/peer",
        ] {
            assert_eq!(cross_gateway_link_name_of(key), None, "{key}");
        }
    }

    /// Each kind of missing trust is written with its kind and exactly the
    /// facts the start observed; a link whose key is not of this build's
    /// form carries the key alone.
    #[test]
    fn a_missing_trust_entry_carries_its_kind_and_what_the_start_observed() {
        assert_eq!(
            MissingTrust::GatewayKeyMintedOverExistingState {
                path: "/state/peer_key.ed25519".to_string(),
            }
            .to_json(),
            serde_json::json!({
                "kind": "gateway_key_minted_over_existing_state",
                "path": "/state/peer_key.ed25519",
            })
        );
        assert_eq!(
            MissingTrust::RuntimeHostPairingsUnreadable {
                path: "/state/runtime-host-pairings.json".to_string(),
                detail: "why".to_string(),
            }
            .to_json(),
            serde_json::json!({
                "kind": "runtime_host_pairings_unreadable",
                "path": "/state/runtime-host-pairings.json",
                "detail": "why",
            })
        );
        assert_eq!(
            MissingTrust::RuntimeHostPairingUnreadable {
                host_key: "a-key".to_string(),
                detail: "why".to_string(),
            }
            .to_json(),
            serde_json::json!({
                "kind": "runtime_host_pairing_unreadable",
                "host_key": "a-key",
                "detail": "why",
            })
        );
        assert_eq!(
            MissingTrust::RuntimeHostPairingsMembersUnknown {
                path: "/state/runtime-host-pairings.json".to_string(),
                members: vec!["a_member".to_string()],
            }
            .to_json(),
            serde_json::json!({
                "kind": "runtime_host_pairings_members_unknown",
                "path": "/state/runtime-host-pairings.json",
                "members": ["a_member"],
            })
        );
        assert_eq!(
            MissingTrust::RuntimeHostPairingMembersUnknown {
                host_key: "a-key".to_string(),
                members: vec!["a_member".to_string(), "another".to_string()],
            }
            .to_json(),
            serde_json::json!({
                "kind": "runtime_host_pairing_members_unknown",
                "host_key": "a-key",
                "members": ["a_member", "another"],
            })
        );
        let key = cross_gateway_link_key("ops", "lead", "peer");
        assert_eq!(
            MissingTrust::CrossGatewayLinkUnreadable {
                link: cross_gateway_link_name_of(&key),
                key: key.clone(),
            }
            .to_json(),
            serde_json::json!({
                "kind": "cross_gateway_link_unreadable",
                "key": key,
                "mob_id": "ops",
                "member": "lead",
                "peer_name": "peer",
            })
        );
        assert_eq!(
            MissingTrust::CrossGatewayLinkUnreadable {
                key: "cross_gateway_link/odd".to_string(),
                link: None,
            }
            .to_json(),
            serde_json::json!({
                "kind": "cross_gateway_link_unreadable",
                "key": "cross_gateway_link/odd",
            })
        );
    }

    /// A start with nothing to report writes no member; one with entries
    /// writes them in order; links that could not be read are said to be
    /// unknown beside whatever was established, with the store's own text
    /// for a refused list and the count of the refused documents with the
    /// first one's error. The log line carries kinds and counts and nothing
    /// of an entry's facts.
    #[test]
    fn a_starts_report_writes_its_members_only_when_it_has_something_to_say() {
        let mut result = serde_json::json!({ "kept": true });
        let nothing = StartMissingTrust::default();
        nothing.write_into(&mut result);
        assert_eq!(result, serde_json::json!({ "kept": true }));
        assert_eq!(nothing.kinds_for_log(), "");

        let list_refused = LinksNotRead::List {
            error: "the list was refused".to_string(),
        };
        let report = StartMissingTrust {
            entries: vec![
                MissingTrust::RuntimeHostPairingsUnreadable {
                    path: "/state/runtime-host-pairings.json".to_string(),
                    detail: "why".to_string(),
                },
                MissingTrust::RuntimeHostPairingUnreadable {
                    host_key: "key-one".to_string(),
                    detail: "why".to_string(),
                },
                MissingTrust::RuntimeHostPairingUnreadable {
                    host_key: "key-two".to_string(),
                    detail: "why".to_string(),
                },
            ],
            links_not_read: Some(list_refused.clone()),
        };
        report.write_into(&mut result);
        assert_eq!(result["kept"], true);
        assert_eq!(
            result["missing_trust"].as_array().map(|entries| entries
                .iter()
                .map(|entry| entry["kind"].clone())
                .collect::<Vec<_>>()),
            Some(vec![
                serde_json::json!("runtime_host_pairings_unreadable"),
                serde_json::json!("runtime_host_pairing_unreadable"),
                serde_json::json!("runtime_host_pairing_unreadable"),
            ])
        );
        assert_eq!(result["missing_trust_error"], "the list was refused");
        let line = report.kinds_for_log();
        assert_eq!(
            line,
            "runtime_host_pairings_unreadable=1, runtime_host_pairing_unreadable=2"
        );
        assert!(!line.contains("key-one") && !line.contains("/state"));

        let unknown_only = StartMissingTrust {
            entries: Vec::new(),
            links_not_read: Some(list_refused),
        };
        let mut result = serde_json::json!({});
        unknown_only.write_into(&mut result);
        assert_eq!(
            result,
            serde_json::json!({ "missing_trust_error": "the list was refused" }),
            "links that could not be listed are never written as none"
        );

        let documents_refused = StartMissingTrust {
            entries: Vec::new(),
            links_not_read: Some(LinksNotRead::Documents {
                documents: 2,
                first_error: "the read was refused".to_string(),
            }),
        };
        let mut result = serde_json::json!({});
        documents_refused.write_into(&mut result);
        assert_eq!(
            result,
            serde_json::json!({
                "missing_trust_error": "recorded cross-gateway link documents that could not be \
                                        read: 2; the first read's error: the read was refused"
            }),
            "link documents that could not be read are never written as none"
        );
    }

    /// The scan of the recorded cross-gateway links names the documents this
    /// build cannot read (one that does not decode, one of another format
    /// version, one that names another mob than its key) and no document it
    /// reads, changes none of them, and finds none in a store that holds no
    /// link.
    #[tokio::test]
    async fn the_scan_names_the_link_documents_this_build_cannot_read_and_changes_none() {
        let store: Arc<dyn crate::runtime::PersistentMetadataStore> =
            Arc::new(crate::runtime::InMemoryMetadataStore::new());
        assert_eq!(
            unreadable_cross_gateway_links(&store).await,
            UnreadableCrossGatewayLinks::default(),
            "a store that holds no link holds none unreadable, and its read is whole"
        );

        keep_cross_gateway_link(&store, &a_link("ops", "lead", "readable"))
            .await
            .expect("keep the readable link");
        let undecodable = cross_gateway_link_key("ops", "lead", "undecodable");
        store
            .set_realm_document(&undecodable, Some(r#"{"v":1,"a_later_form":true}"#))
            .await
            .expect("write");
        let mut later_version = a_link("ops", "lead", "later-version");
        later_version.v = CROSS_GATEWAY_LINK_VERSION + 1;
        let later_version_key = cross_gateway_link_key("ops", "lead", "later-version");
        store
            .set_realm_document(
                &later_version_key,
                Some(&serde_json::to_string(&later_version).expect("encode")),
            )
            .await
            .expect("write");
        let other_mob_key = cross_gateway_link_key("ops", "lead", "other-mob");
        store
            .set_realm_document(
                &other_mob_key,
                Some(
                    &serde_json::to_string(&a_link("sales", "lead", "other-mob")).expect("encode"),
                ),
            )
            .await
            .expect("write");
        let before = store
            .realm_document_keys(CROSS_GATEWAY_LINK_PREFIX)
            .await
            .expect("keys");

        let read = unreadable_cross_gateway_links(&store).await;
        assert_eq!(read.not_read, None, "every read was answered");
        let mut expected = vec![later_version_key, other_mob_key, undecodable];
        expected.sort();
        assert_eq!(
            read.links
                .iter()
                .map(|entry| match entry {
                    MissingTrust::CrossGatewayLinkUnreadable { key, link } => {
                        assert_eq!(link.as_ref(), cross_gateway_link_name_of(key).as_ref());
                        key.clone()
                    }
                    other => panic!("the scan answers links only: {other:?}"),
                })
                .collect::<Vec<_>>(),
            expected,
            "the three documents this build cannot read, sorted by key, and not the readable one"
        );
        assert_eq!(
            store
                .realm_document_keys(CROSS_GATEWAY_LINK_PREFIX)
                .await
                .expect("keys"),
            before,
            "the scan removed and wrote no document"
        );
    }

    /// Write the row of a realm document into the SQLite metadata store at
    /// `path` from outside the store, with the row's key and value given as
    /// SQLite stores them: what a damaged file holds, which the store's own
    /// writes cannot make.
    fn write_a_realm_document_row(
        path: &std::path::Path,
        key: rusqlite::types::Value,
        value: rusqlite::types::Value,
    ) {
        let connection = rusqlite::Connection::open(path).expect("open the store's file");
        connection
            .busy_timeout(std::time::Duration::from_secs(10))
            .expect("set a busy timeout");
        let written = connection
            .execute(
                "INSERT INTO meta_metadata (mob_id, key, value) VALUES ('', ?1, ?2)",
                rusqlite::params![key, value],
            )
            .expect("write the row");
        assert_eq!(written, 1, "one row written");
    }

    /// A read the store refuses is said, never passed over. A document
    /// whose own read is refused leaves that link not known, beside the
    /// links the other documents established: the scan counts it and gives
    /// the store's error for the first. A refused list leaves every link
    /// not known. Shown over the SQLite store a gateway keeps, with rows
    /// only a damaged file holds: a document that is not text, and a key
    /// that is not UTF-8.
    #[tokio::test]
    async fn the_scan_says_which_read_the_store_refused_and_passes_over_none() {
        let home = tempfile::tempdir().expect("a directory for the store");
        let path = home.path().join("meta_metadata.sqlite3");
        let store: Arc<dyn crate::runtime::PersistentMetadataStore> =
            Arc::new(crate::runtime::SqliteMetadataStore::open(&path).expect("open the store"));
        keep_cross_gateway_link(&store, &a_link("ops", "lead", "readable"))
            .await
            .expect("keep the readable link");
        let mut later_version = a_link("ops", "lead", "later-version");
        later_version.v = CROSS_GATEWAY_LINK_VERSION + 1;
        let later_version_key = cross_gateway_link_key("ops", "lead", "later-version");
        store
            .set_realm_document(
                &later_version_key,
                Some(&serde_json::to_string(&later_version).expect("encode")),
            )
            .await
            .expect("write");
        for peer_name in ["not-text-one", "not-text-two"] {
            write_a_realm_document_row(
                &path,
                rusqlite::types::Value::Text(format!(
                    "realm_document/{}",
                    cross_gateway_link_key("ops", "lead", peer_name)
                )),
                rusqlite::types::Value::Blob(vec![0xff, 0xfe]),
            );
        }

        let read = unreadable_cross_gateway_links(&store).await;
        assert_eq!(
            read.links,
            vec![MissingTrust::CrossGatewayLinkUnreadable {
                link: cross_gateway_link_name_of(&later_version_key),
                key: later_version_key,
            }],
            "the documents that were read are judged as before: the one of a later version is \
             named, the readable one is not"
        );
        match &read.not_read {
            Some(LinksNotRead::Documents {
                documents,
                first_error,
            }) => {
                assert_eq!(*documents, 2, "both refused documents are counted");
                assert!(
                    first_error.contains("metadata store io"),
                    "the store's own error for the first: {first_error}"
                );
            }
            other => panic!("two document reads were refused: {other:?}"),
        }

        // A key that is not UTF-8 under the links' prefix: the list of the
        // link documents is refused, and no document is read.
        let connection = rusqlite::Connection::open(&path).expect("open the store's file");
        let written = connection
            .execute(
                "INSERT INTO meta_metadata (mob_id, key, value) \
                 VALUES ('', CAST(?1 AS TEXT), 'a document')",
                rusqlite::params![
                    [
                        format!("realm_document/{CROSS_GATEWAY_LINK_PREFIX}").as_bytes(),
                        &[0xff, 0xfe][..]
                    ]
                    .concat()
                ],
            )
            .expect("write the row");
        assert_eq!(written, 1, "one row written");
        drop(connection);
        let read = unreadable_cross_gateway_links(&store).await;
        assert_eq!(read.links, Vec::new(), "no document was read");
        match &read.not_read {
            Some(LinksNotRead::List { error }) => assert!(
                error.contains("metadata store io"),
                "the store's own error for the list: {error}"
            ),
            other => panic!("the list was refused: {other:?}"),
        }
    }

    #[test]
    fn a_placed_member_is_always_described_by_its_durable_endpoint() {
        use crate::runtime::cross_mob_control::MemberPlane;
        let placed = placed_plane("tcp://placed-host.test:4200");
        for target in [
            MemberPlane::Local,
            placed_plane("tcp://other-host.test:4300"),
        ] {
            let choice = choose_install_descriptor(&placed, &target);
            assert!(
                matches!(
                    &choice,
                    InstallDescriptorChoice::PlacedEndpoint(descriptor)
                        if descriptor.address.to_string() == "tcp://placed-host.test:4200"
                ),
                "a placed member must be described by its durable endpoint, never inproc: {choice:?}"
            );
        }
    }

    #[test]
    fn a_local_member_installed_on_a_placed_target_needs_its_dialable_address() {
        use crate::runtime::cross_mob_control::MemberPlane;
        assert_eq!(
            choose_install_descriptor(&MemberPlane::Local, &placed_plane("tcp://h.test:1")),
            InstallDescriptorChoice::DialableAddress
        );
    }

    #[test]
    fn local_to_local_still_installs_the_inproc_descriptor() {
        use crate::runtime::cross_mob_control::MemberPlane;
        assert_eq!(
            choose_install_descriptor(&MemberPlane::Local, &MemberPlane::Local),
            InstallDescriptorChoice::SameProcess
        );
        let spec = build_peer_spec(
            "authors/coordinator/alice",
            TEST_PEER_ID,
            &MobTransport::Inproc,
            None,
        )
        .expect("same-process descriptor");
        assert_eq!(
            spec.address.to_string(),
            "inproc://authors/coordinator/alice"
        );
    }

    #[test]
    fn placed_readiness_waits_for_its_outstanding_external_route_install() {
        let installs = installs_with_external("b2", "peer-x");
        assert_eq!(
            external_route_install_pending_host(&installs, &AgentIdentity::from("b2"), "peer-x"),
            Some("host-a".to_string())
        );
        assert_eq!(
            external_route_install_pending_host(&installs, &AgentIdentity::from("b2"), "peer-y"),
            None,
            "another peer's install does not gate this edge"
        );
        assert_eq!(
            external_route_install_pending_host(&installs, &AgentIdentity::from("c3"), "peer-x"),
            None,
            "another member's install does not gate this edge"
        );
    }

    #[test]
    fn a_broken_placed_member_is_still_placed_for_alias_bookkeeping() {
        use crate::runtime::cross_mob_control::{MemberPlane, MemberPlaneFault};
        assert!(
            plane_result_is_placed(Err(MemberPlaneFault::PlacedUnavailable {
                reason: "member is Broken".to_string(),
            }))
            .expect("placed-but-unavailable is a verdict, not a fault"),
            "a Broken placed side skips inproc aliases, so its unwire can succeed"
        );
        assert!(!plane_result_is_placed(Ok(MemberPlane::Local)).expect("local"));
        assert!(
            plane_result_is_placed(Ok(placed_plane("tcp://placed-host.test:4200")))
                .expect("placed")
        );
        assert!(
            plane_result_is_placed(Err(MemberPlaneFault::Mob(meerkat_mob::MobError::Internal(
                "query fault".to_string()
            ))))
            .is_err(),
            "only a genuine query fault is an error"
        );
    }

    #[test]
    fn peer_info_reports_a_placed_members_durable_address() {
        use crate::runtime::cross_mob_control::{MemberPlane, peer_info_address_for};
        assert_eq!(
            peer_info_address_for(&placed_plane("tcp://placed-host.test:4200"), "m/w/b2"),
            "tcp://placed-host.test:4200"
        );
        assert_eq!(
            peer_info_address_for(&MemberPlane::Local, "m/w/alice"),
            "inproc://m/w/alice"
        );
    }

    #[test]
    fn lookup_reports_a_placed_member_without_endpoint_typed() {
        use crate::runtime::cross_mob_control::{MemberPlaneFault, lookup_address_fault};
        let (code, message) = lookup_address_fault(MemberPlaneFault::PlacedUnavailable {
            reason: "member is Broken".to_string(),
        });
        assert_eq!(code, "placed_member_unavailable");
        assert!(message.contains("member is Broken"));
        let (code, _) = lookup_address_fault(MemberPlaneFault::Mob(
            meerkat_mob::MobError::Internal("query fault".to_string()),
        ));
        assert_eq!(code, "mob_error");
    }

    #[test]
    fn route_installs_without_external_routes_decode_as_none_outstanding() {
        let installs: meerkat_contracts::wire::MobRouteInstallsResult =
            serde_json::from_str(r#"{"outstanding":[],"complete":true}"#)
                .expect("the pre-external projection shape still decodes");
        assert!(installs.outstanding_external.is_empty());
        assert_eq!(
            external_route_install_pending_host(&installs, &AgentIdentity::from("b2"), "peer-x"),
            None
        );
    }

    const TEST_PEER_ID: &str = "00000000-0000-4000-8000-000000000001";

    /// Non-zero placeholder pubkey for the trust-required tests.
    const TEST_PUBKEY: [u8; 32] = [42u8; 32];

    /// `TrustedPeerDescriptor::validate_pubkey_for_peer_id` (post-LUC-*)
    /// requires the descriptor's `peer_id` to be UUIDv5-derived from its
    /// pubkey. Tests that pass a non-zero pubkey must therefore use the
    /// derived id, not an arbitrary placeholder.
    fn derived_peer_id() -> String {
        meerkat_core::comms::PeerId::from_ed25519_pubkey(&TEST_PUBKEY).to_string()
    }

    #[test]
    fn peer_spec_inproc_uses_comms_name_address() {
        let spec = build_peer_spec(
            "authors/coordinator/alice",
            TEST_PEER_ID,
            &MobTransport::Inproc,
            None,
        )
        .expect("spec");
        assert_eq!(spec.address.endpoint(), "authors/coordinator/alice");
    }

    #[test]
    fn peer_spec_tcp_uses_tcp_scheme() {
        let id = derived_peer_id();
        let spec = build_peer_spec(
            "authors/coordinator/alice",
            &id,
            &MobTransport::Tcp("127.0.0.1:9001".to_string()),
            Some(TEST_PUBKEY),
        )
        .expect("spec");
        assert_eq!(spec.address.endpoint(), "127.0.0.1:9001");
    }

    #[test]
    fn peer_spec_uds_uses_uds_scheme() {
        let id = derived_peer_id();
        let spec = build_peer_spec(
            "authors/coordinator/alice",
            &id,
            &MobTransport::Uds("/tmp/x.sock".to_string()),
            Some(TEST_PUBKEY),
        )
        .expect("spec");
        assert_eq!(spec.address.endpoint(), "/tmp/x.sock");
    }

    /// Regression: cross-mob TCP wires must fail closed without a pubkey.
    /// Pre-fix `build_peer_spec` produced an unsigned descriptor for any
    /// transport; meerkat-comms would have admitted any sender.
    #[test]
    fn peer_spec_tcp_without_pubkey_rejected() {
        let result = build_peer_spec(
            "authors/coordinator/alice",
            TEST_PEER_ID,
            &MobTransport::Tcp("127.0.0.1:9001".to_string()),
            None,
        );
        assert!(
            matches!(result, Err(CrossMobError::MissingPeerPubkey { .. })),
            "TCP peer spec without pubkey must fail closed, got {result:?}"
        );
    }

    /// Regression: cross-mob UDS wires must also fail closed without a pubkey.
    #[test]
    fn peer_spec_uds_without_pubkey_rejected() {
        let result = build_peer_spec(
            "authors/coordinator/alice",
            TEST_PEER_ID,
            &MobTransport::Uds("/tmp/x.sock".to_string()),
            None,
        );
        assert!(
            matches!(result, Err(CrossMobError::MissingPeerPubkey { .. })),
            "UDS peer spec without pubkey must fail closed, got {result:?}"
        );
    }

    #[test]
    fn build_uds_peer_spec_handles_leading_slash() {
        // Caller may pass the path with or without a leading slash; both
        // produce the canonical `uds:///path` form.
        let with = build_uds_peer_spec("a", "00000000-0000-4000-8000-000000000001", "/tmp/x.sock")
            .expect("spec");
        let without =
            build_uds_peer_spec("a", "00000000-0000-4000-8000-000000000001", "tmp/x.sock")
                .expect("spec");
        assert_eq!(with.address.endpoint(), "/tmp/x.sock");
        assert_eq!(without.address.endpoint(), "/tmp/x.sock");
    }

    /// The installer reads the member's inbox and registers the route in two
    /// steps. A member that is released between them is a member that is
    /// not there: no route is installed, the name stays free, and the answer
    /// is `MemberNotThere`, the one a member that is not built gets.
    #[test]
    fn a_member_released_while_its_route_is_installed_is_a_member_that_is_not_there() {
        let (namespace, canonical) = ("xm-late-route-a", "xm-late-route-b");
        let name = "xm-late-route-b/worker/bob";
        let runtime =
            meerkat_comms::CommsRuntime::inproc_only_scoped(name, Some(canonical.to_string()))
                .expect("bob's runtime publishes");
        let key = runtime.public_key();
        let registry = InprocRegistry::global();
        // Step one of the installer.
        let read = registry
            .get_by_pubkey_in_namespace(canonical, &key)
            .expect("bob is routed in his own namespace");
        // Bob is released to rest.
        assert!(runtime.retire_inproc_route());
        // Step two.
        let answer = register_route_alias(namespace, canonical, name, key, read, "remote");
        assert!(
            matches!(&answer, Err(RouteNotInstalled::MemberNotThere(_))),
            "the answer must be the one for a member that is not there: {:?}",
            answer.map_err(RouteNotInstalled::into_message)
        );
        assert!(
            registry
                .get_by_pubkey_in_namespace(namespace, &key)
                .is_none(),
            "a route to an inbox that left was installed"
        );
        assert!(registry.peer_names_in_namespace(namespace).is_empty());
        // The whole installer afterwards finds nobody, with the same answer.
        assert!(matches!(
            install_route_alias(namespace, canonical, name, key, "remote"),
            Err(RouteNotInstalled::MemberNotThere(_))
        ));
    }
}

/// Rows of the control listener on a host of more than one mob.
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[path = "control_listener_mobs_tests.rs"]
mod control_listener_mobs_tests;

/// Rows of the control channel's member verbs for a member kept apart.
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
#[path = "control_member_verbs_tests.rs"]
mod control_member_verbs_tests;
