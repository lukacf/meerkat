//! Multi-identity host acceptor for the mob member host daemon (D1).
//!
//! One TCP listener serves signed envelopes for EVERY identity registered on
//! this host (the host's own identity in phase 2; materialized member
//! identities from phase 3), demultiplexing per envelope by `envelope.to`.
//! Acks are signed by the ADDRESSED identity's keypair — the sender's router
//! accepts an ack only when `ack.from` equals the envelope's original `to`.
//!
//! Peer auth on this path is enforced by construction: neither
//! [`HostAcceptorConfig`] nor the demux entry point carries a flag that
//! could disable signature verification (D1 — mandatory, not configurable).
//!
//! The optional pairing branch is host-scoped ceremony transport (§7.2 step
//! 2): it proves possession of the host pairing secret and returns the
//! daemon-supplied host binding descriptor verbatim. Unlike member pairing
//! it installs NO trust and persists NOTHING (DEC-P2-3) — supervisor trust
//! arrives machine-gated at `HostBindAccepted`.

use std::any::Any;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::{Mutex, RwLock};
use tokio::io::BufReader;
use tokio::net::{TcpSocket, TcpStream};
use tokio::sync::{Notify, Semaphore, oneshot, watch};
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::classify::declared_tcp_port;
use crate::identity::{Keypair, PubKey};
use crate::inbox::InboxSender;
use crate::io_task::handle_tcp_connection_demux;
use crate::runtime::comms_runtime::{
    PAIRING_CHALLENGE_KIND, PAIRING_COMPLETE_KIND, PAIRING_VERSION, PairingClientMessage,
    PairingIdentityKind, comms_pairing_password_proof, constant_time_str_eq, parse_peer_address,
    read_pairing_message, validate_pairing_secret, write_pairing_json,
};

/// Validate an advertised signed-comms TCP route: `tcp://HOST:PORT`, where
/// HOST is a DNS name, an IPv4 address or a bracketed IPv6 address that
/// peers can dial (not a wildcard) and PORT is nonzero. A DNS name is not
/// resolved here: the transport resolves it when a peer connects.
pub fn validate_advertised_tcp_address(address: &str) -> Result<(), String> {
    let endpoint = parse_peer_address(address)?;
    validate_advertised_tcp_endpoint(&endpoint).map_err(str::to_string)
}

fn validate_advertised_tcp_endpoint(
    endpoint: &meerkat_core::comms::PeerAddress,
) -> Result<(), &'static str> {
    if declared_tcp_port(endpoint).is_none() {
        return Err("expected tcp://host:nonzero-port");
    }
    let authority = endpoint.endpoint();
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        let closing_bracket = bracketed
            .find(']')
            .ok_or("expected tcp://host:nonzero-port")?;
        let host = &bracketed[..closing_bracket];
        host.parse::<Ipv6Addr>()
            .map_err(|_| "bracketed advertised TCP hosts must be IPv6 addresses")?;
        host
    } else {
        authority
            .rsplit_once(':')
            .map(|(host, _)| host)
            .ok_or("expected tcp://host:nonzero-port")?
    };
    let wildcard_ip = host.parse::<IpAddr>().is_ok_and(|address| match address {
        IpAddr::V4(address) => address.is_unspecified(),
        IpAddr::V6(address) => {
            address.is_unspecified()
                || address
                    .to_ipv4_mapped()
                    .is_some_and(|mapped| mapped.is_unspecified())
        }
    });
    if host == "*" || wildcard_ip {
        return Err("advertised TCP host must be dialable, not a wildcard address");
    }
    Ok(())
}

/// Registration material one comms runtime hands to a host-acceptor
/// composer: the runtime's identity pubkey, the keypair the acceptor signs
/// transport acks with AS that identity, and the inbox sender inbound
/// envelopes are delivered through.
///
/// Produced by the concrete runtime behind the opaque
/// `CoreCommsRuntime::host_acceptor_registration_payload()` seam; consumed
/// by composers that hold this crate concretely (mob host daemon, the
/// controlling-side reverse-lane acceptor).
pub struct HostAcceptorRegistrationMaterial {
    pub pubkey: PubKey,
    pub keypair: Arc<Keypair>,
    pub inbox_sender: InboxSender,
}

/// Host-local projection of the daemon's registered inbound identities.
///
/// Installed/removed ONLY under the installed owner (machine-effect-driven
/// calls from the mob host actor); never self-populated, never seeded from
/// config or disk — the trust-store no-seed rule applies to this registry
/// too.
///
/// Comms cannot name the generated mob-side machine types (dependency
/// direction), so the comms-side gate is owner-token identity (Arc-ptr
/// equality, the `install_generated_mob_trust_owner` mechanics) and the
/// typed `from_transition` witness wraps the calls mob-side — the same
/// two-layer split the trust seam uses.
pub struct HostAcceptorIdentityRegistry {
    state: RwLock<HostAcceptorIdentityRegistryState>,
    /// How many accepted connections the acceptor currently keeps open
    /// without having answered or refused their envelope.
    parked: watch::Sender<usize>,
    /// The span in which peer trust rows may still be owed to an identity
    /// registered here (see [`Self::register_identity_owing_rows`]).
    rows_owed: Mutex<RowsOwed>,
    /// Wakes kept connections when a registration or a trust row landed.
    rows_wake: Notify,
}

/// One host-wide span. It names no identity on purpose: what the acceptor
/// does with an envelope it cannot deliver depends on whether the span is
/// open, never on whether the addressed key exists here.
struct RowsOwed {
    /// How long a span lasts from its last opening: the acceptor's
    /// per-connection deadline.
    length: Duration,
    /// When the open span ends. `None` when none was opened.
    until: Option<tokio::time::Instant>,
}

/// One connection kept open while trust rows are owed. Counted from its
/// creation to its drop, so a connection cut by its own deadline is
/// uncounted too.
pub(crate) struct KeptConnection<'a> {
    registry: &'a HostAcceptorIdentityRegistry,
}

impl Drop for KeptConnection<'_> {
    fn drop(&mut self) {
        self.registry
            .parked
            .send_modify(|kept| *kept = kept.saturating_sub(1));
    }
}

struct HostAcceptorIdentityRegistryState {
    identities: HashMap<PubKey, RegisteredAcceptorIdentity>,
    owner: Option<Arc<dyn Any + Send + Sync>>,
    reservation: Option<ReservedAcceptorIdentity>,
    replacement_reservation: Option<ReservedAcceptorIdentityReplacement>,
}

struct ReservedAcceptorIdentity {
    token: Arc<()>,
    owner: Arc<dyn Any + Send + Sync>,
    pubkey: PubKey,
    keypair: Arc<Keypair>,
}

struct ReservedAcceptorIdentityReplacement {
    token: Arc<()>,
    owner: Arc<dyn Any + Send + Sync>,
    current_pubkey: PubKey,
    current_sender: InboxSender,
    replacement_pubkey: PubKey,
    replacement_keypair: Arc<Keypair>,
}

/// Reversible reservation of the once-only registry owner and one identity.
///
/// The reservation prevents competing owners/identities without making the
/// identity resolvable by the acceptor. A composing daemon can therefore
/// publish its descriptor between [`HostAcceptorIdentityRegistry::reserve_identity`]
/// and [`Self::commit`]. Dropping the reservation rolls the exact private
/// owner/identity claim back.
#[must_use = "a host acceptor identity reservation must be committed or rolled back"]
pub struct HostAcceptorIdentityReservation {
    registry: Arc<HostAcceptorIdentityRegistry>,
    owner: Arc<dyn Any + Send + Sync>,
    token: Arc<()>,
    installed_owner: bool,
    committed: bool,
}

/// Prepared exact replacement of one registered acceptor identity.
///
/// Reserving validates the installed owner, the exact current inbox
/// generation, and the replacement key without changing the live route.
/// Dropping the reservation is therefore inert. [`Self::commit`] performs the
/// old-remove/new-install mutation under one registry write lock and has no
/// fallible path after an enclosing transaction has published related state.
#[must_use = "a host acceptor identity replacement must be committed or dropped"]
pub struct HostAcceptorIdentityReplacementReservation {
    registry: Arc<HostAcceptorIdentityRegistry>,
    owner: Arc<dyn Any + Send + Sync>,
    token: Arc<()>,
    committed: bool,
}

impl HostAcceptorIdentityReservation {
    /// Atomically make the reserved identity resolvable. Every fallible
    /// invariant was checked while reserving, and the reservation excludes a
    /// competing insert, so this commit has no error path after descriptor
    /// publication.
    pub fn commit(mut self, inbox_sender: InboxSender) {
        let mut state = self.registry.state.write();
        let reservation_is_exact = state.reservation.as_ref().is_some_and(|reservation| {
            Arc::ptr_eq(&reservation.token, &self.token)
                && Arc::ptr_eq(&reservation.owner, &self.owner)
        });
        if !reservation_is_exact {
            // This can only mean in-process authority corruption: the write
            // lock excludes races and the reservation API exposes no token
            // mutation. Do not continue with a different identity.
            std::process::abort();
        }
        let Some(reservation) = state.reservation.take() else {
            std::process::abort();
        };
        if state.identities.contains_key(&reservation.pubkey) {
            // Reservation excludes every other registry mutation. Reaching
            // this branch is likewise an impossible authority violation.
            std::process::abort();
        }
        state.identities.insert(
            reservation.pubkey,
            RegisteredAcceptorIdentity {
                keypair: reservation.keypair,
                inbox_sender,
            },
        );
        self.committed = true;
    }
}

impl Drop for HostAcceptorIdentityReservation {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        let mut state = self.registry.state.write();
        let owns_reservation = state
            .reservation
            .as_ref()
            .is_some_and(|reservation| Arc::ptr_eq(&reservation.token, &self.token));
        if owns_reservation {
            state.reservation = None;
        }
        if self.installed_owner
            && owns_reservation
            && state.identities.is_empty()
            && state
                .owner
                .as_ref()
                .is_some_and(|owner| Arc::ptr_eq(owner, &self.owner))
        {
            state.owner = None;
        }
    }
}

impl HostAcceptorIdentityReplacementReservation {
    /// Atomically fence the exact current identity and install its replacement.
    pub fn commit(mut self, replacement_sender: InboxSender) {
        let mut state = self.registry.state.write();
        let reservation_is_exact =
            state
                .replacement_reservation
                .as_ref()
                .is_some_and(|reservation| {
                    Arc::ptr_eq(&reservation.token, &self.token)
                        && Arc::ptr_eq(&reservation.owner, &self.owner)
                });
        if !reservation_is_exact {
            std::process::abort();
        }
        let Some(reservation) = state.replacement_reservation.take() else {
            std::process::abort();
        };
        let current_is_exact = state
            .identities
            .get(&reservation.current_pubkey)
            .is_some_and(|identity| {
                identity
                    .inbox_sender
                    .same_inbox(&reservation.current_sender)
            });
        if !current_is_exact
            || (reservation.replacement_pubkey != reservation.current_pubkey
                && state
                    .identities
                    .contains_key(&reservation.replacement_pubkey))
        {
            // A reservation excludes every registry mutation. Reaching this
            // branch means the in-process ownership invariant was corrupted.
            std::process::abort();
        }
        state.identities.remove(&reservation.current_pubkey);
        state.identities.insert(
            reservation.replacement_pubkey,
            RegisteredAcceptorIdentity {
                keypair: reservation.replacement_keypair,
                inbox_sender: replacement_sender,
            },
        );
        self.committed = true;
    }
}

impl Drop for HostAcceptorIdentityReplacementReservation {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        let mut state = self.registry.state.write();
        if state
            .replacement_reservation
            .as_ref()
            .is_some_and(|reservation| Arc::ptr_eq(&reservation.token, &self.token))
        {
            state.replacement_reservation = None;
        }
    }
}

struct RegisteredAcceptorIdentity {
    keypair: Arc<Keypair>,
    inbox_sender: InboxSender,
}

impl HostAcceptorIdentityRegistry {
    pub fn new() -> Self {
        Self {
            state: RwLock::new(HostAcceptorIdentityRegistryState {
                identities: HashMap::new(),
                owner: None,
                reservation: None,
                replacement_reservation: None,
            }),
            parked: watch::channel(0).0,
            rows_owed: Mutex::new(RowsOwed {
                length: DEFAULT_HOST_ACCEPTOR_READ_DEADLINE,
                until: None,
            }),
            rows_wake: Notify::new(),
        }
    }

    /// Register a member identity whose runtime was just built, so the trust
    /// rows of its wired peers are still owed by the controller.
    ///
    /// One lock section inserts the identity or replaces the entry of the
    /// same key, so the key never resolves to nothing in between (the member
    /// keypair is durable while its inbox is per runtime). Registering the
    /// inbox the key already resolves to changes nothing and opens no span:
    /// that runtime kept its rows.
    ///
    /// Otherwise it opens the host-wide span of one connection deadline. In
    /// that span the acceptor does not write a refusal for an envelope whose
    /// sender the addressed identity does not trust, or whose key no identity
    /// has: it keeps the connection open. What an identity admits without
    /// that row is still admitted at once. The kept envelope is admitted
    /// and answered as soon as the row is in (see
    /// [`Self::trust_rows_changed`]), and refused exactly as before when the
    /// span or the connection's own deadline ends first. The span is the
    /// same for every key, so neither the answer nor its timing tells a
    /// sender whether a key exists here.
    pub fn register_identity_owing_rows(
        &self,
        owner: &Arc<dyn Any + Send + Sync>,
        pubkey: PubKey,
        keypair: Arc<Keypair>,
        inbox_sender: InboxSender,
    ) -> Result<(), HostAcceptorError> {
        if keypair.public_key() != pubkey {
            return Err(HostAcceptorError::IdentityKeypairMismatch {
                pubkey: pubkey.to_pubkey_string(),
            });
        }
        {
            let mut state = self.state.write();
            if Self::reservation_in_progress(&state) {
                return Err(HostAcceptorError::RegistryReservationInProgress);
            }
            Self::validate_owner_state(&state, owner)?;
            let same_runtime = state
                .identities
                .get(&pubkey)
                .is_some_and(|current| current.inbox_sender.same_inbox(&inbox_sender));
            state.identities.insert(
                pubkey,
                RegisteredAcceptorIdentity {
                    keypair,
                    inbox_sender,
                },
            );
            if same_runtime {
                return Ok(());
            }
        }
        {
            let mut owed = self.rows_owed.lock();
            owed.until = Some(tokio::time::Instant::now() + owed.length);
        }
        self.rows_wake.notify_waiters();
        Ok(())
    }

    /// Tell the acceptor that a trust row landed on an identity registered
    /// here, so each kept connection looks again. A wake only: what is
    /// delivered is still decided by the identity's own admission.
    pub fn trust_rows_changed(&self) {
        self.rows_wake.notify_waiters();
    }

    /// Whether the span opened by [`Self::register_identity_owing_rows`] is
    /// open now. A reading: nothing is decided from it outside the acceptor.
    pub fn rows_owed(&self) -> bool {
        self.rows_owed_until().is_some()
    }

    /// How many identities the acceptor resolves now. A reading.
    pub fn registered_identity_count(&self) -> usize {
        self.state.read().identities.len()
    }

    /// When the open span ends, or `None` when no span is open now.
    pub(crate) fn rows_owed_until(&self) -> Option<tokio::time::Instant> {
        let owed = self.rows_owed.lock();
        owed.until
            .filter(|until| tokio::time::Instant::now() < *until)
    }

    /// The acceptor's per-connection deadline is the span's length.
    fn set_rows_owed_length(&self, length: Duration) {
        self.rows_owed.lock().length = length;
    }

    /// The wake a kept connection waits on.
    pub(crate) fn rows_wake(&self) -> &Notify {
        &self.rows_wake
    }

    /// Count one connection as kept open until the returned guard drops.
    pub(crate) fn keep_connection(&self) -> KeptConnection<'_> {
        self.parked.send_modify(|kept| *kept += 1);
        KeptConnection { registry: self }
    }

    /// End the open span now, as its timer would.
    #[cfg(test)]
    fn end_rows_owed_span_for_test(&self) {
        self.rows_owed.lock().until = None;
        self.rows_wake.notify_waiters();
    }

    /// Watch the number of connections the acceptor keeps open with their
    /// envelope neither answered nor refused. A reading, not an authority:
    /// nothing is decided from it.
    pub fn parked_connections(&self) -> watch::Receiver<usize> {
        self.parked.subscribe()
    }

    fn reservation_in_progress(state: &HostAcceptorIdentityRegistryState) -> bool {
        state.reservation.is_some() || state.replacement_reservation.is_some()
    }

    /// Reserve the once-only owner plus one inbound identity without exposing
    /// the identity to the acceptor yet.
    ///
    /// This is the startup transaction seam for descriptor-publishing
    /// daemons: all registry conflicts are reported before external
    /// publication, descriptor failure rolls back by dropping the returned
    /// reservation, and `commit` is infallible.
    pub fn reserve_identity(
        self: &Arc<Self>,
        owner: Arc<dyn Any + Send + Sync>,
        pubkey: PubKey,
        keypair: Arc<Keypair>,
    ) -> Result<HostAcceptorIdentityReservation, HostAcceptorError> {
        if keypair.public_key() != pubkey {
            return Err(HostAcceptorError::IdentityKeypairMismatch {
                pubkey: pubkey.to_pubkey_string(),
            });
        }
        let mut state = self.state.write();
        if Self::reservation_in_progress(&state) {
            return Err(HostAcceptorError::RegistryReservationInProgress);
        }
        let installed_owner = match state.owner.as_ref() {
            Some(existing) if Arc::ptr_eq(existing, &owner) => false,
            Some(_) => return Err(HostAcceptorError::OwnerAlreadyInstalled),
            None => {
                state.owner = Some(Arc::clone(&owner));
                true
            }
        };
        if state.identities.contains_key(&pubkey) {
            return Err(HostAcceptorError::IdentityAlreadyRegistered {
                pubkey: pubkey.to_pubkey_string(),
            });
        }
        let token = Arc::new(());
        state.reservation = Some(ReservedAcceptorIdentity {
            token: Arc::clone(&token),
            owner: Arc::clone(&owner),
            pubkey,
            keypair,
        });
        drop(state);
        Ok(HostAcceptorIdentityReservation {
            registry: Arc::clone(self),
            owner,
            token,
            installed_owner,
            committed: false,
        })
    }

    /// Reserve an exact live-identity replacement without changing routing.
    ///
    /// The current sender is the generation witness: participant names and
    /// signing keys may be reused, while an inbox is minted once per runtime.
    /// All conflicts are checked before the reservation is returned. While it
    /// is live, ordinary registry mutations are refused; `resolve` continues to
    /// expose only the current identity until commit.
    pub fn reserve_identity_replacement(
        self: &Arc<Self>,
        owner: Arc<dyn Any + Send + Sync>,
        current_pubkey: PubKey,
        current_sender: &InboxSender,
        replacement_pubkey: PubKey,
        replacement_keypair: Arc<Keypair>,
    ) -> Result<HostAcceptorIdentityReplacementReservation, HostAcceptorError> {
        if replacement_keypair.public_key() != replacement_pubkey {
            return Err(HostAcceptorError::IdentityKeypairMismatch {
                pubkey: replacement_pubkey.to_pubkey_string(),
            });
        }
        let mut state = self.state.write();
        if Self::reservation_in_progress(&state) {
            return Err(HostAcceptorError::RegistryReservationInProgress);
        }
        Self::validate_owner_state(&state, &owner)?;
        if !state
            .identities
            .get(&current_pubkey)
            .is_some_and(|identity| identity.inbox_sender.same_inbox(current_sender))
        {
            return Err(HostAcceptorError::ExpectedIdentityGenerationNotCurrent {
                pubkey: current_pubkey.to_pubkey_string(),
            });
        }
        if replacement_pubkey != current_pubkey
            && state.identities.contains_key(&replacement_pubkey)
        {
            return Err(HostAcceptorError::IdentityAlreadyRegistered {
                pubkey: replacement_pubkey.to_pubkey_string(),
            });
        }
        let token = Arc::new(());
        state.replacement_reservation = Some(ReservedAcceptorIdentityReplacement {
            token: Arc::clone(&token),
            owner: Arc::clone(&owner),
            current_pubkey,
            current_sender: current_sender.clone(),
            replacement_pubkey,
            replacement_keypair,
        });
        drop(state);
        Ok(HostAcceptorIdentityReplacementReservation {
            registry: Arc::clone(self),
            owner,
            token,
            committed: false,
        })
    }

    /// Once-only owner install: re-installing the SAME owner (Arc-ptr
    /// equality) is idempotent; rebinding to a different owner is refused.
    pub fn install_owner(
        &self,
        owner: Arc<dyn Any + Send + Sync>,
    ) -> Result<(), HostAcceptorError> {
        let mut state = self.state.write();
        if Self::reservation_in_progress(&state) {
            return Err(HostAcceptorError::RegistryReservationInProgress);
        }
        if let Some(existing) = state.owner.as_ref() {
            if Arc::ptr_eq(existing, &owner) {
                return Ok(());
            }
            return Err(HostAcceptorError::OwnerAlreadyInstalled);
        }
        state.owner = Some(owner);
        Ok(())
    }

    /// Register an inbound identity under the installed owner.
    ///
    /// `keypair` must be the signing keypair for `pubkey` — a mismatch would
    /// silently break ack verification sender-side, so it is a typed error
    /// here.
    pub fn register_identity(
        &self,
        owner: &Arc<dyn Any + Send + Sync>,
        pubkey: PubKey,
        keypair: Arc<Keypair>,
        inbox_sender: InboxSender,
    ) -> Result<(), HostAcceptorError> {
        if keypair.public_key() != pubkey {
            return Err(HostAcceptorError::IdentityKeypairMismatch {
                pubkey: pubkey.to_pubkey_string(),
            });
        }
        let mut state = self.state.write();
        if Self::reservation_in_progress(&state) {
            return Err(HostAcceptorError::RegistryReservationInProgress);
        }
        Self::validate_owner_state(&state, owner)?;
        if state.identities.contains_key(&pubkey) {
            return Err(HostAcceptorError::IdentityAlreadyRegistered {
                pubkey: pubkey.to_pubkey_string(),
            });
        }
        state.identities.insert(
            pubkey,
            RegisteredAcceptorIdentity {
                keypair,
                inbox_sender,
            },
        );
        Ok(())
    }

    /// Remove an identity under the installed owner. Returns whether the
    /// identity was present.
    pub fn remove_identity(
        &self,
        owner: &Arc<dyn Any + Send + Sync>,
        pubkey: &PubKey,
    ) -> Result<bool, HostAcceptorError> {
        let mut state = self.state.write();
        if Self::reservation_in_progress(&state) {
            return Err(HostAcceptorError::RegistryReservationInProgress);
        }
        Self::validate_owner_state(&state, owner)?;
        Ok(state.identities.remove(pubkey).is_some())
    }

    /// Resolve an inbound `envelope.to` to the addressed identity's ack
    /// keypair and inbox. `None` covers both never-registered and
    /// registered-then-removed identities — the demux path maps it to the
    /// typed misaddressed reject.
    pub(crate) fn resolve(&self, to: &PubKey) -> Option<(Arc<Keypair>, InboxSender)> {
        let state = self.state.read();
        let entry = state.identities.get(to)?;
        Some((entry.keypair.clone(), entry.inbox_sender.clone()))
    }

    fn validate_owner_state(
        state: &HostAcceptorIdentityRegistryState,
        owner: &Arc<dyn Any + Send + Sync>,
    ) -> Result<(), HostAcceptorError> {
        match state.owner.as_ref() {
            Some(installed) if Arc::ptr_eq(installed, owner) => Ok(()),
            Some(_) => Err(HostAcceptorError::OwnerMismatch),
            None => Err(HostAcceptorError::OwnerNotInstalled),
        }
    }
}

impl Default for HostAcceptorIdentityRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// Configuration for the host acceptor.
///
/// Note the deliberate ABSENCE of any peer-auth field: signature
/// verification on the demux path is hardwired on (D1). The acceptor never
/// consults `CoreCommsConfig.require_peer_auth`.
pub struct HostAcceptorConfig {
    pub listen_tcp: SocketAddr,
    /// REQUIRED for non-loopback binds (tightens the member listener's
    /// wildcard-only rule: any non-loopback bind must state what it
    /// advertises). An explicit value must be
    /// `tcp://<host>:<nonzero-port>`; loopback binds default to
    /// `tcp://<local_addr>`.
    pub advertise_address: Option<String>,
    pub registry: Arc<HostAcceptorIdentityRegistry>,
    pub pairing: Option<HostPairingConfig>,
    pub bounds: HostAcceptorBounds,
}

/// Host-scoped pairing ceremony configuration (§7.2 step 2).
///
/// Deliberately holds NO router, trust-store, or persistence handles: the
/// host pairing branch cannot install trust or write snapshots by
/// construction (DEC-P2-3).
pub struct HostPairingConfig {
    /// Pairing secret; minimum 32 chars, validated at spawn.
    pub password: String,
    /// Challenge/proof target identity — the HOST keypair (§7.2).
    pub host_keypair: Arc<Keypair>,
    /// Host participant name carried in the pairing challenge/complete
    /// messages.
    pub participant_name: String,
    /// Pre-serialized `WireHostBindingDescriptor` JSON supplied by the
    /// daemon (comms stays contracts-free); returned verbatim as the
    /// PAIRING_COMPLETE `binding` object. Carries the CURRENT one-time
    /// token — the daemon refreshes this slot on token re-mint (DEC-P2-4).
    pub descriptor_json: watch::Receiver<String>,
}

/// Pre-auth resource bounds for the host acceptor (§21.2), config-fed from
/// `[mob_host]` with safe defaults.
#[derive(Debug, Clone, Copy)]
pub struct HostAcceptorBounds {
    /// Concurrent-connection cap; connections over the cap are dropped at
    /// the accept loop before any read.
    pub max_connections: usize,
    /// Bounds the complete pre-auth exchange per connection, from the
    /// classify peek through either the single signed envelope or the whole
    /// pairing challenge/proof exchange. This is one wall-clock budget, not
    /// a fresh timeout for each handshake phase.
    pub read_deadline: Duration,
    /// Pairing-branch rate limit, token bucket keyed by source IP.
    pub pairing_rate: PairingRateLimit,
}

pub const DEFAULT_HOST_ACCEPTOR_MAX_CONNECTIONS: usize = 64;
pub const DEFAULT_HOST_ACCEPTOR_READ_DEADLINE: Duration = Duration::from_secs(10);

impl Default for HostAcceptorBounds {
    fn default() -> Self {
        Self {
            max_connections: DEFAULT_HOST_ACCEPTOR_MAX_CONNECTIONS,
            read_deadline: DEFAULT_HOST_ACCEPTOR_READ_DEADLINE,
            pairing_rate: PairingRateLimit::default(),
        }
    }
}

/// Token-bucket pairing rate limit per source IP: bursts up to
/// `max_attempts`, refilling at `max_attempts` per `window`.
#[derive(Debug, Clone, Copy)]
pub struct PairingRateLimit {
    pub max_attempts: u32,
    pub window: Duration,
}

impl Default for PairingRateLimit {
    fn default() -> Self {
        Self {
            max_attempts: 10,
            window: Duration::from_mins(1),
        }
    }
}

/// Bound on tracked source-IP buckets. An entry idle for a full window has
/// necessarily refilled to capacity, so pruning it is lossless.
const PAIRING_RATE_MAX_TRACKED_SOURCES: usize = 1024;
const HOST_ACCEPTOR_ACCEPT_RETRY_DELAY: Duration = Duration::from_millis(100);

struct PairingRateLimiter {
    limit: PairingRateLimit,
    buckets: Mutex<HashMap<IpAddr, TokenBucket>>,
}

struct TokenBucket {
    tokens: f64,
    last_refill: Instant,
}

impl PairingRateLimiter {
    fn new(limit: PairingRateLimit) -> Self {
        Self {
            limit,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    fn try_admit(&self, source: IpAddr) -> bool {
        if self.limit.max_attempts == 0 {
            return false;
        }
        let capacity = f64::from(self.limit.max_attempts);
        let now = Instant::now();
        let mut buckets = self.buckets.lock();
        if buckets.len() >= PAIRING_RATE_MAX_TRACKED_SOURCES && !buckets.contains_key(&source) {
            buckets.retain(|_, bucket| now.duration_since(bucket.last_refill) < self.limit.window);
            if buckets.len() >= PAIRING_RATE_MAX_TRACKED_SOURCES {
                // Every tracked source is currently active: refuse rather
                // than grow without bound (pre-auth fail-closed posture).
                return false;
            }
        }
        let bucket = buckets.entry(source).or_insert(TokenBucket {
            tokens: capacity,
            last_refill: now,
        });
        let window_secs = self.limit.window.as_secs_f64();
        if window_secs > 0.0 {
            let elapsed = now.duration_since(bucket.last_refill).as_secs_f64();
            bucket.tokens = (bucket.tokens + elapsed * capacity / window_secs).min(capacity);
        }
        bucket.last_refill = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// Typed host acceptor faults.
#[derive(Debug, thiserror::Error)]
pub enum HostAcceptorError {
    #[error("host acceptor registry is already bound to a different owner")]
    OwnerAlreadyInstalled,
    #[error("host acceptor registry has no installed owner")]
    OwnerNotInstalled,
    #[error("host acceptor registry mutation requires the installed owner")]
    OwnerMismatch,
    #[error("host acceptor registry has an identity reservation in progress")]
    RegistryReservationInProgress,
    #[error("identity {pubkey} is already registered on the host acceptor")]
    IdentityAlreadyRegistered { pubkey: String },
    #[error("expected current host acceptor identity generation {pubkey} is no longer installed")]
    ExpectedIdentityGenerationNotCurrent { pubkey: String },
    #[error("registered identity pubkey {pubkey} does not match the supplied keypair")]
    IdentityKeypairMismatch { pubkey: String },
    #[error("invalid host pairing secret: {reason}")]
    InvalidPairingSecret { reason: String },
    #[error(
        "host pairing may listen only on a loopback address; use the 0600 descriptor out-of-band or tunnel a loopback listener (got {addr})"
    )]
    PairingRequiresLoopback { addr: SocketAddr },
    #[error("invalid host acceptor advertise address '{address}': {reason}")]
    InvalidAdvertiseAddress { address: String, reason: String },
    #[error(
        "host acceptor bound to non-loopback address {addr} requires an explicit advertise address"
    )]
    AdvertiseAddressRequired { addr: SocketAddr },
    #[error("host acceptor bind failed: {0}")]
    Bind(#[from] std::io::Error),
}

/// Running host acceptor: the bound listener plus its accept-loop task.
pub struct HostAcceptorHandle {
    local_addr: SocketAddr,
    advertised_address: String,
    task: Option<tokio::task::JoinHandle<()>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    overflow_dropped: Arc<AtomicU64>,
    pairing_refused: Arc<AtomicU64>,
}

impl HostAcceptorHandle {
    /// Real bound address (ephemeral port resolved).
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// The address peers should dial: the configured advertise address, else
    /// `tcp://<local_addr>` for loopback binds.
    pub fn advertised_address(&self) -> &str {
        &self.advertised_address
    }

    /// Connections dropped at the accept loop because the concurrent
    /// connection cap was reached.
    pub fn overflow_dropped(&self) -> u64 {
        self.overflow_dropped.load(Ordering::Relaxed)
    }

    /// Pairing attempts refused by the per-source rate limit.
    pub fn pairing_refused(&self) -> u64 {
        self.pairing_refused.load(Ordering::Relaxed)
    }

    /// Stop accepting new connections and wait for every accepted
    /// connection task to finish under its single pre-auth deadline. No
    /// connection task outlives successful shutdown.
    pub async fn shutdown(mut self) {
        if let Some(shutdown_tx) = self.shutdown_tx.take() {
            let _ = shutdown_tx.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for HostAcceptorHandle {
    fn drop(&mut self) {
        if let Some(shutdown_tx) = self.shutdown_tx.take() {
            let _ = shutdown_tx.send(());
        }
        if let Some(task) = self.task.as_ref() {
            // Drop cannot await the bounded connection drain. Aborting the
            // owner task drops its JoinSet, which aborts every owned child;
            // explicit `shutdown` remains the orderly join path.
            task.abort();
        }
    }
}

/// A reserved TCP address that refuses connections until its host is ready.
///
/// Binding does not call listen: a peer cannot queue a frame that outlives
/// its send deadline while the host is recovering. Dropping this value
/// releases the address without ever making it reachable.
pub struct BoundHostAcceptor {
    socket: TcpSocket,
    local_addr: SocketAddr,
    advertised_address: String,
    registry: Arc<HostAcceptorIdentityRegistry>,
    pairing: Option<HostPairingConfig>,
    bounds: HostAcceptorBounds,
}

impl BoundHostAcceptor {
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn advertised_address(&self) -> &str {
        &self.advertised_address
    }

    /// Begin listening and transfer the listener to its owned accept loop.
    /// Call only after the registered identities' consumers are ready.
    /// Existing registration/trust grace deadlines remain unchanged; starting
    /// another acceptor does not grant a registry a new grace period.
    pub fn start(self) -> Result<HostAcceptorHandle, HostAcceptorError> {
        let Self {
            socket,
            local_addr,
            advertised_address,
            registry,
            pairing,
            bounds,
        } = self;
        // Tokio's current Mio listener uses the same backlog on supported
        // desktop/server platforms. Connection admission remains separately
        // bounded by HostAcceptorBounds::max_connections below.
        let listener = socket.listen(128)?;
        let semaphore = Arc::new(Semaphore::new(bounds.max_connections));
        let overflow_dropped = Arc::new(AtomicU64::new(0));
        let pairing_refused = Arc::new(AtomicU64::new(0));
        let rate_limiter = Arc::new(PairingRateLimiter::new(bounds.pairing_rate));
        let pairing = Arc::new(pairing);
        let read_deadline = bounds.read_deadline;

        let loop_advertised = advertised_address.clone();
        let loop_overflow = overflow_dropped.clone();
        let loop_pairing_refused = pairing_refused.clone();
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                let accepted = tokio::select! {
                    biased;
                    _ = &mut shutdown_rx => break,
                    joined = connections.join_next(), if !connections.is_empty() => {
                        if let Some(Err(error)) = joined {
                            tracing::warn!(%error, "mob host acceptor connection task failed");
                        }
                        continue;
                    }
                    accepted = listener.accept() => accepted,
                };
                let (stream, source) = match accepted {
                    Ok(accepted) => accepted,
                    Err(error) => {
                        // Tokio listeners may surface transient accept errors.
                        // Exiting here would leave the daemon and its published
                        // binding descriptor alive while ingress had silently
                        // stopped. Retry under a small backoff so a persistent
                        // descriptor never claims a dead listener after one
                        // recoverable kernel error.
                        tracing::error!(
                            %error,
                            retry_delay_ms = HOST_ACCEPTOR_ACCEPT_RETRY_DELAY.as_millis(),
                            "mob host acceptor failed to accept a connection; retrying"
                        );
                        tokio::select! {
                            biased;
                            _ = &mut shutdown_rx => break,
                            () = tokio::time::sleep(HOST_ACCEPTOR_ACCEPT_RETRY_DELAY) => {}
                        }
                        continue;
                    }
                };
                // Connection cap is enforced here, before any read, so an
                // over-cap connection costs nothing beyond the accept.
                let Ok(permit) = semaphore.clone().try_acquire_owned() else {
                    loop_overflow.fetch_add(1, Ordering::Relaxed);
                    tracing::warn!(
                        %source,
                        "host acceptor connection cap reached; dropping connection"
                    );
                    continue;
                };
                let registry = registry.clone();
                let pairing = pairing.clone();
                let rate_limiter = rate_limiter.clone();
                let advertised = loop_advertised.clone();
                let pairing_refused = loop_pairing_refused.clone();
                connections.spawn(async move {
                    let _permit = permit;
                    if let Err(err) = handle_host_connection(
                        stream,
                        source,
                        &registry,
                        pairing.as_ref().as_ref(),
                        &rate_limiter,
                        &pairing_refused,
                        read_deadline,
                        &advertised,
                    )
                    .await
                    {
                        tracing::debug!(
                            %source,
                            error = %err,
                            "host acceptor connection ended with error"
                        );
                    }
                });
            }

            // Stop kernel admission immediately. Keeping the listener alive
            // while draining children would leave its backlog connectable even
            // though no task polls `accept` anymore.
            drop(listener);
            // The listener is no longer polled. Retain ownership of accepted
            // tasks and wait for their already-running, deadline-bounded
            // exchanges so shutdown cannot return with a live pairing or demux
            // task still holding transport/state references.
            while let Some(joined) = connections.join_next().await {
                if let Err(error) = joined {
                    tracing::warn!(%error, "mob host acceptor connection task failed during shutdown");
                }
            }
        });

        Ok(HostAcceptorHandle {
            local_addr,
            advertised_address,
            task: Some(task),
            shutdown_tx: Some(shutdown_tx),
            overflow_dropped,
            pairing_refused,
        })
    }
}

/// Validate and reserve the host's address without listening for connections.
/// The actual ephemeral address is available for descriptor publication.
pub fn bind_host_acceptor(
    config: HostAcceptorConfig,
) -> Result<BoundHostAcceptor, HostAcceptorError> {
    let HostAcceptorConfig {
        listen_tcp,
        advertise_address,
        registry,
        pairing,
        bounds,
    } = config;
    // Pairing returns the one-time host binding descriptor. The signed comms
    // transport is deliberately plaintext, so exposing this branch on a
    // remotely reachable listener would disclose the bootstrap token to a
    // passive on-path observer. Remote mob traffic remains supported on this
    // acceptor; only descriptor transfer is loopback/tunnel scoped.
    if pairing.is_some() && !listen_tcp.ip().is_loopback() {
        return Err(HostAcceptorError::PairingRequiresLoopback { addr: listen_tcp });
    }
    if let Some(pairing) = pairing.as_ref() {
        validate_pairing_secret(&pairing.password).map_err(|err| {
            HostAcceptorError::InvalidPairingSecret {
                reason: err.to_string(),
            }
        })?;
    }
    // Validate the explicit route before binding. This acceptor serves TCP
    // only, so publishing any other transport (or an unusable port) would
    // create a healthy-looking daemon whose signed binding descriptor cannot
    // route back to it.
    let advertise_address = advertise_address
        .map(|address| match validate_advertised_tcp_address(&address) {
            Ok(()) => Ok(address),
            Err(reason) => Err(HostAcceptorError::InvalidAdvertiseAddress { address, reason }),
        })
        .transpose()?;
    let socket = if listen_tcp.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    // Match TcpListener::bind: Unix permits quick restart rebinding;
    // Windows must not enable reuseaddr, which permits socket hijacking.
    #[cfg(not(windows))]
    socket.set_reuseaddr(true)?;
    socket.bind(listen_tcp)?;
    let local_addr = socket.local_addr()?;
    let advertised_address = match advertise_address {
        Some(address) => address,
        None => {
            if !local_addr.ip().is_loopback() {
                return Err(HostAcceptorError::AdvertiseAddressRequired { addr: local_addr });
            }
            format!("tcp://{local_addr}")
        }
    };

    // Member identities may be registered during recovery. Keep their
    // existing grace bound aligned with the configured connection deadline.
    registry.set_rows_owed_length(bounds.read_deadline);
    Ok(BoundHostAcceptor {
        socket,
        local_addr,
        advertised_address,
        registry,
        pairing,
        bounds,
    })
}

/// Bind and immediately serve an acceptor whose consumers are already ready.
/// Hosts with asynchronous startup use bind_host_acceptor and start later.
#[allow(clippy::unused_async)] // Preserve the existing public asynchronous API.
pub async fn spawn_host_acceptor(
    config: HostAcceptorConfig,
) -> Result<HostAcceptorHandle, HostAcceptorError> {
    bind_host_acceptor(config)?.start()
}

#[allow(clippy::too_many_arguments)]
async fn handle_host_connection(
    stream: TcpStream,
    source: SocketAddr,
    registry: &HostAcceptorIdentityRegistry,
    pairing: Option<&HostPairingConfig>,
    rate_limiter: &PairingRateLimiter,
    pairing_refused: &AtomicU64,
    read_deadline: Duration,
    advertised_address: &str,
) -> Result<(), std::io::Error> {
    match tokio::time::timeout(
        read_deadline,
        handle_host_connection_within_deadline(
            stream,
            source,
            registry,
            pairing,
            rate_limiter,
            pairing_refused,
            advertised_address,
        ),
    )
    .await
    {
        Ok(outcome) => outcome,
        Err(_) => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "host acceptor read deadline elapsed",
        )),
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_host_connection_within_deadline(
    stream: TcpStream,
    source: SocketAddr,
    registry: &HostAcceptorIdentityRegistry,
    pairing: Option<&HostPairingConfig>,
    rate_limiter: &PairingRateLimiter,
    pairing_refused: &AtomicU64,
    advertised_address: &str,
) -> Result<(), std::io::Error> {
    // First-byte `{` sniff, exactly as the member listener classifies:
    // signed CBOR envelope frames never start with `{`.
    let mut first = [0_u8; 1];
    let is_pairing = pairing.is_some() && stream.peek(&mut first).await? == 1 && first[0] == b'{';
    if is_pairing && let Some(pairing) = pairing {
        // Pre-auth pairing rate limit: refused before the challenge is
        // issued, so an abusive source never advances the handshake.
        if !rate_limiter.try_admit(source.ip()) {
            pairing_refused.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(%source, "host pairing rate limit exceeded; refusing attempt");
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "host pairing rate limit exceeded",
            ));
        }
        return handle_host_pairing_connection(stream, pairing, advertised_address).await;
    }

    // Peer auth is hardwired on (no parameter exists). The caller's single
    // outer timeout also covers classification and the full pairing branch.
    handle_tcp_connection_demux(stream, source, registry)
        .await
        .map_err(|err| std::io::Error::other(err.to_string()))
}

/// Host-scoped pairing handshake (§7.2 step 2), modeled on the member
/// pairing recipe with two deliberate differences (DEC-P2-3): the
/// challenge/proof target identity is the HOST keypair, and completing the
/// handshake writes NOTHING — no `add_trusted_peer_for_source`, no trust
/// snapshot persistence. It hands out the daemon-supplied binding
/// descriptor and stops.
async fn handle_host_pairing_connection(
    stream: TcpStream,
    pairing: &HostPairingConfig,
    advertised_address: &str,
) -> Result<(), std::io::Error> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let PairingClientMessage::Hello { version } =
        read_pairing_message(&mut reader, &mut line).await?
    else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "expected meerkat pairing hello",
        ));
    };
    if version != PAIRING_VERSION {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "unsupported meerkat pairing version",
        ));
    }

    let challenge = Uuid::new_v4().to_string();
    write_pairing_json(
        reader.get_mut(),
        serde_json::json!({
            "kind": PAIRING_CHALLENGE_KIND,
            "version": PAIRING_VERSION,
            "challenge": challenge,
            "target": {
                "name": pairing.participant_name,
                "address": advertised_address,
                "identity": {
                    "kind": "ed25519_public_key",
                    "public_key": pairing.host_keypair.public_key().to_pubkey_string(),
                }
            }
        }),
    )
    .await?;

    let PairingClientMessage::Proof {
        caller,
        password_proof,
    } = read_pairing_message(&mut reader, &mut line).await?
    else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "expected meerkat pairing proof",
        ));
    };
    let PairingIdentityKind::Ed25519PublicKey = caller.identity.kind;
    let expected = comms_pairing_password_proof(
        &pairing.password,
        &challenge,
        &caller.identity.public_key.raw,
        &caller.address.0,
    );
    if !constant_time_str_eq(&password_proof, &expected) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "invalid pairing password proof",
        ));
    }

    // The descriptor is an opaque pass-through: the daemon owns the typed
    // `WireHostBindingDescriptor`; comms embeds the current serialized form
    // verbatim (the watch slot carries the CURRENT one-time token).
    let descriptor_json = pairing.descriptor_json.borrow().clone();
    let descriptor: serde_json::Value = serde_json::from_str(&descriptor_json).map_err(|err| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("host binding descriptor is not valid JSON: {err}"),
        )
    })?;
    write_pairing_json(
        reader.get_mut(),
        serde_json::json!({
            "kind": PAIRING_COMPLETE_KIND,
            "version": PAIRING_VERSION,
            "binding": descriptor,
            "comms_name": pairing.participant_name,
        }),
    )
    .await
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::identity::Signature;
    use crate::inbox::Inbox;
    use crate::router::{CommsConfig, Router, SendError};
    use crate::transport::codec::TransportCodec;
    use crate::trust::{TrustEntry, TrustStore};
    use crate::types::{Envelope, MessageKind};
    use futures::StreamExt;
    use meerkat_core::comms::{
        GeneratedCommsTrustAuthoritySourceKind, PeerAddress, PeerDeliveryOutcome, PeerId, PeerName,
    };
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
    use tokio_util::codec::FramedRead;

    #[cfg(feature = "workspace-tests")]
    struct MemberFixture {
        keypair: Keypair,
        trusted: Arc<parking_lot::RwLock<TrustStore>>,
        inbox: Arc<Inbox>,
        inbox_sender: InboxSender,
        runtime_finalizer: Arc<meerkat_runtime::TestPeerIngressRuntimeFinalizer>,
    }

    #[cfg(feature = "workspace-tests")]
    fn member_trusting(sender_pubkey: &PubKey, require_peer_auth: bool) -> MemberFixture {
        member_trusting_with_inbox_places(sender_pubkey, require_peer_auth, None)
    }

    /// [`member_trusting`] with an inbox of `places` entries, or the default
    /// inbox for `None`.
    #[cfg(feature = "workspace-tests")]
    fn member_trusting_with_inbox_places(
        sender_pubkey: &PubKey,
        require_peer_auth: bool,
        places: Option<usize>,
    ) -> MemberFixture {
        let keypair = Keypair::generate();
        let mut store = TrustStore::new();
        store
            .insert(TrustEntry {
                peer_id: sender_pubkey.to_peer_id(),
                name: PeerName::new("sender").expect("valid peer name"),
                pubkey: *sender_pubkey,
                address: PeerAddress::parse("tcp://127.0.0.1:1").expect("valid peer address"),
                meta: crate::PeerMeta::default(),
            })
            .expect("sender trust insert");
        let trusted = Arc::new(parking_lot::RwLock::new(store));
        let (peer_comms_handle, runtime_finalizer) =
            meerkat_runtime::test_peer_comms_handle_and_runtime_finalizer();
        let context = Arc::new(crate::classify::IngressClassificationContext {
            require_peer_auth,
            trusted_peers: trusted.clone(),
            peer_comms_handle: Arc::new(parking_lot::RwLock::new(Some(peer_comms_handle))),
            inproc_namespace: None,
            durable_runtime_consumer: true,
        });
        let (inbox, inbox_sender) = match places {
            Some(places) => Inbox::new_classified_with_capacity_for_test(context, places),
            None => Inbox::new_classified(context),
        };
        MemberFixture {
            keypair,
            trusted,
            inbox: Arc::new(inbox),
            inbox_sender,
            runtime_finalizer: Arc::new(runtime_finalizer),
        }
    }

    #[cfg(feature = "workspace-tests")]
    fn spawn_finalize_next_runtime(
        member: &MemberFixture,
    ) -> tokio::task::JoinHandle<meerkat_core::interaction::PeerInputCandidate> {
        let inbox = Arc::clone(&member.inbox);
        let finalizer = Arc::clone(&member.runtime_finalizer);
        tokio::spawn(async move {
            let claimed = loop {
                if let Some(claimed) = inbox.try_claim_one_classified() {
                    break claimed;
                }
                tokio::task::yield_now().await;
            };
            let claim = crate::runtime::comms_runtime::test_peer_ingress_queue_claim(claimed);
            finalizer
                .finalize(claim)
                .await
                .expect("real test MeerkatMachine must durably finalize the exact host claim")
        })
    }

    fn registry_with_owner() -> (
        Arc<HostAcceptorIdentityRegistry>,
        Arc<dyn Any + Send + Sync>,
    ) {
        let registry = Arc::new(HostAcceptorIdentityRegistry::new());
        let owner: Arc<dyn Any + Send + Sync> = Arc::new(());
        registry
            .install_owner(owner.clone())
            .expect("owner install");
        (registry, owner)
    }

    #[cfg(feature = "workspace-tests")]
    fn register_member(
        registry: &HostAcceptorIdentityRegistry,
        owner: &Arc<dyn Any + Send + Sync>,
        member: &MemberFixture,
    ) {
        registry
            .register_identity(
                owner,
                member.keypair.public_key(),
                Arc::new(member.keypair.clone()),
                member.inbox_sender.clone(),
            )
            .expect("identity registration");
    }

    async fn spawn_loopback_acceptor(
        registry: Arc<HostAcceptorIdentityRegistry>,
        pairing: Option<HostPairingConfig>,
        bounds: HostAcceptorBounds,
    ) -> HostAcceptorHandle {
        spawn_host_acceptor(HostAcceptorConfig {
            listen_tcp: "127.0.0.1:0".parse().expect("loopback socket addr"),
            advertise_address: None,
            registry,
            pairing,
            bounds,
        })
        .await
        .expect("host acceptor spawn")
    }

    /// Sender-side router whose ack validation (`ack.from == sent_to`) is
    /// the per-member ack-signing assertion.
    fn sender_router(sender_keypair: &Keypair) -> (Router, Inbox) {
        let (inbox, inbox_sender) = Inbox::new_transport_only();
        let router = Router::new(
            sender_keypair.clone(),
            CommsConfig::default(),
            inbox_sender,
            true,
        );
        (router, inbox)
    }

    fn trust_recipient(router: &Router, name: &str, pubkey: &PubKey, address: &str) -> PeerId {
        let peer_id = pubkey.to_peer_id();
        router
            .add_trusted_peer_for_source(
                TrustEntry {
                    peer_id,
                    name: PeerName::new(name).expect("valid peer name"),
                    pubkey: *pubkey,
                    address: PeerAddress::parse(address).expect("valid peer address"),
                    meta: crate::PeerMeta::default(),
                },
                GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustWiring,
                false,
            )
            .expect("recipient trust install");
        peer_id
    }

    fn test_message() -> MessageKind {
        MessageKind::Message {
            content_taint: None,
            blocks: None,
            body: "hello".to_string(),
            handling_mode: None,
            objective_id: None,
            in_reply_to: None,
        }
    }

    fn envelope_frame_bytes(envelope: &Envelope) -> Vec<u8> {
        let mut payload = Vec::new();
        ciborium::into_writer(envelope, &mut payload).unwrap();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&payload);
        bytes
    }

    #[tokio::test]
    async fn bound_host_acceptor_refuses_dials_until_started() {
        let (registry, _owner) = registry_with_owner();
        let bound = bind_host_acceptor(HostAcceptorConfig {
            listen_tcp: "127.0.0.1:0".parse().expect("loopback address"),
            advertise_address: None,
            registry,
            pairing: None,
            bounds: HostAcceptorBounds::default(),
        })
        .expect("reserve host address");
        let address = bound.local_addr();
        assert_ne!(
            address.port(),
            0,
            "the descriptor gets the actual reserved port"
        );
        let advertised = bound.advertised_address().to_string();
        assert_eq!(advertised, format!("tcp://{address}"));

        let (sender, _inbox) = sender_router(&Keypair::generate());
        let recipient = Keypair::generate().public_key();
        let peer = trust_recipient(&sender, "bound-host", &recipient, &advertised);
        let connection = crate::router::ConnectionOfASend::default();
        let sent = sender
            .send_with_extras_observed(
                peer,
                uuid::Uuid::new_v4(),
                test_message(),
                None,
                None,
                crate::signed_extras::SignedKindExtras::default(),
                &connection,
            )
            .await;
        assert!(
            matches!(sent, Err(crate::router::SendError::Io(ref error))
            if error.kind() == std::io::ErrorKind::ConnectionRefused),
            "a recovering host refuses the dial before any frame can leave: {sent:?}"
        );
        assert!(
            !connection.was_made(),
            "the typed request path can safely report not sent"
        );

        let acceptor = bound.start().expect("start serving the reserved address");
        assert_eq!(acceptor.local_addr(), address);
        assert_eq!(acceptor.advertised_address(), advertised);
        let stream = TcpStream::connect(address)
            .await
            .expect("ready host accepts connections");
        drop(stream);
        acceptor.shutdown().await;
    }

    #[tokio::test]
    async fn dropping_bound_host_acceptor_releases_its_address_without_listening() {
        let (registry, _owner) = registry_with_owner();
        let bound = bind_host_acceptor(HostAcceptorConfig {
            listen_tcp: "127.0.0.1:0".parse().expect("loopback address"),
            advertise_address: None,
            registry,
            pairing: None,
            bounds: HostAcceptorBounds::default(),
        })
        .expect("reserve host address");
        let address = bound.local_addr();
        drop(bound);
        let listener = tokio::net::TcpListener::bind(address)
            .await
            .expect("failed startup releases its port");
        drop(listener);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn bound_host_acceptor_listen_collision_leaves_other_listener_alive() {
        let (registry, _owner) = registry_with_owner();
        let bound = bind_host_acceptor(HostAcceptorConfig {
            listen_tcp: "127.0.0.1:0".parse().expect("loopback address"),
            advertise_address: None,
            registry,
            pairing: None,
            bounds: HostAcceptorBounds::default(),
        })
        .expect("reserve host address");
        let address = bound.local_addr();
        // Linux permits two reuse-enabled sockets to bind before either
        // listens. Starting still has to report a competing listener.
        let competitor = TcpSocket::new_v4().expect("competing socket");
        competitor
            .set_reuseaddr(true)
            .expect("match existing reuse policy");
        competitor.bind(address).expect("second bound socket");
        let listener = competitor
            .listen(128)
            .expect("competing listener starts first");
        match bound.start() {
            Err(HostAcceptorError::Bind(error)) => {
                assert_eq!(error.kind(), std::io::ErrorKind::AddrInUse);
            }
            Err(other) => panic!("wrong listen failure: {other}"),
            Ok(acceptor) => {
                acceptor.shutdown().await;
                panic!("two acceptors cannot listen on the same address");
            }
        }
        let client = TcpStream::connect(address)
            .await
            .expect("winner remains reachable");
        let (server, _) = listener.accept().await.expect("winner still accepts");
        drop((client, server, listener));
    }

    // ---- registry owner gate ----

    #[test]
    fn registry_owner_install_is_once_only_and_idempotent() {
        let registry = HostAcceptorIdentityRegistry::new();
        let owner: Arc<dyn Any + Send + Sync> = Arc::new(());
        registry.install_owner(owner.clone()).unwrap();
        // Same Arc: idempotent.
        registry.install_owner(owner.clone()).unwrap();
        // Different owner: refused.
        let other: Arc<dyn Any + Send + Sync> = Arc::new(());
        assert!(matches!(
            registry.install_owner(other),
            Err(HostAcceptorError::OwnerAlreadyInstalled)
        ));
    }

    #[test]
    fn registry_identity_reservation_is_hidden_reversible_and_exactly_committed() {
        let registry = Arc::new(HostAcceptorIdentityRegistry::new());
        let owner: Arc<dyn Any + Send + Sync> = Arc::new(());
        let keypair = Arc::new(Keypair::generate());
        let reservation = registry
            .reserve_identity(
                Arc::clone(&owner),
                keypair.public_key(),
                Arc::clone(&keypair),
            )
            .expect("reserve host identity");
        assert!(
            registry.resolve(&keypair.public_key()).is_none(),
            "reserved identity must remain invisible to the acceptor"
        );
        assert!(matches!(
            registry.install_owner(Arc::clone(&owner)),
            Err(HostAcceptorError::RegistryReservationInProgress)
        ));
        drop(reservation);

        let replacement_owner: Arc<dyn Any + Send + Sync> = Arc::new(());
        registry
            .install_owner(replacement_owner)
            .expect("dropped reservation restores an unowned registry");

        let committed_registry = Arc::new(HostAcceptorIdentityRegistry::new());
        let committed_owner: Arc<dyn Any + Send + Sync> = Arc::new(());
        let committed_keypair = Arc::new(Keypair::generate());
        let (_inbox, committed_inbox_sender) = Inbox::new_transport_only();
        committed_registry
            .reserve_identity(
                committed_owner,
                committed_keypair.public_key(),
                Arc::clone(&committed_keypair),
            )
            .expect("reserve committed host identity")
            .commit(committed_inbox_sender);
        assert!(
            committed_registry
                .resolve(&committed_keypair.public_key())
                .is_some(),
            "reservation commit makes the exact identity resolvable"
        );
    }

    #[test]
    fn identity_replacement_reservation_is_inert_until_atomic_commit() {
        let registry = Arc::new(HostAcceptorIdentityRegistry::new());
        let owner: Arc<dyn Any + Send + Sync> = Arc::new(());
        registry
            .install_owner(Arc::clone(&owner))
            .expect("owner install");
        let current = Arc::new(Keypair::generate());
        let replacement = Arc::new(Keypair::generate());
        let (_current_inbox, current_sender) = Inbox::new_transport_only();
        let (_replacement_inbox, replacement_sender) = Inbox::new_transport_only();
        registry
            .register_identity(
                &owner,
                current.public_key(),
                Arc::clone(&current),
                current_sender.clone(),
            )
            .expect("current identity registration");

        let prepared = registry
            .reserve_identity_replacement(
                Arc::clone(&owner),
                current.public_key(),
                &current_sender,
                replacement.public_key(),
                Arc::clone(&replacement),
            )
            .expect("prepare exact replacement");
        let still_current = registry
            .resolve(&current.public_key())
            .expect("current route remains sole route while prepared");
        assert!(still_current.1.same_inbox(&current_sender));
        assert!(registry.resolve(&replacement.public_key()).is_none());
        drop(prepared);

        let after_drop = registry
            .resolve(&current.public_key())
            .expect("dropping preparation leaves current route intact");
        assert!(after_drop.1.same_inbox(&current_sender));
        assert!(registry.resolve(&replacement.public_key()).is_none());

        registry
            .reserve_identity_replacement(
                Arc::clone(&owner),
                current.public_key(),
                &current_sender,
                replacement.public_key(),
                Arc::clone(&replacement),
            )
            .expect("prepare committed replacement")
            .commit(replacement_sender.clone());
        assert!(registry.resolve(&current.public_key()).is_none());
        let committed = registry
            .resolve(&replacement.public_key())
            .expect("replacement route becomes visible at commit");
        assert!(committed.1.same_inbox(&replacement_sender));
    }

    #[test]
    fn identity_replacement_rejects_stale_generation_without_mutation() {
        let registry = Arc::new(HostAcceptorIdentityRegistry::new());
        let owner: Arc<dyn Any + Send + Sync> = Arc::new(());
        registry
            .install_owner(Arc::clone(&owner))
            .expect("owner install");
        let current = Arc::new(Keypair::generate());
        let replacement = Arc::new(Keypair::generate());
        let (_current_inbox, current_sender) = Inbox::new_transport_only();
        let (_stale_inbox, stale_sender) = Inbox::new_transport_only();
        registry
            .register_identity(
                &owner,
                current.public_key(),
                Arc::clone(&current),
                current_sender.clone(),
            )
            .expect("current identity registration");

        assert!(matches!(
            registry.reserve_identity_replacement(
                Arc::clone(&owner),
                current.public_key(),
                &stale_sender,
                replacement.public_key(),
                replacement,
            ),
            Err(HostAcceptorError::ExpectedIdentityGenerationNotCurrent { .. })
        ));
        let retained = registry
            .resolve(&current.public_key())
            .expect("stale reservation must retain current route");
        assert!(retained.1.same_inbox(&current_sender));
    }

    #[test]
    fn registry_mutations_require_installed_owner() {
        let registry = HostAcceptorIdentityRegistry::new();
        let keypair = Keypair::generate();
        let (_inbox, inbox_sender) = Inbox::new_transport_only();
        let stranger: Arc<dyn Any + Send + Sync> = Arc::new(());

        // No owner installed yet: register/remove fail closed.
        assert!(matches!(
            registry.register_identity(
                &stranger,
                keypair.public_key(),
                Arc::new(keypair.clone()),
                inbox_sender.clone(),
            ),
            Err(HostAcceptorError::OwnerNotInstalled)
        ));
        assert!(matches!(
            registry.remove_identity(&stranger, &keypair.public_key()),
            Err(HostAcceptorError::OwnerNotInstalled)
        ));

        let owner: Arc<dyn Any + Send + Sync> = Arc::new(());
        registry.install_owner(owner.clone()).unwrap();

        // Wrong owner: refused, registry never mutated.
        assert!(matches!(
            registry.register_identity(
                &stranger,
                keypair.public_key(),
                Arc::new(keypair.clone()),
                inbox_sender.clone(),
            ),
            Err(HostAcceptorError::OwnerMismatch)
        ));
        assert!(registry.resolve(&keypair.public_key()).is_none());

        registry
            .register_identity(
                &owner,
                keypair.public_key(),
                Arc::new(keypair.clone()),
                inbox_sender,
            )
            .unwrap();
        assert!(registry.resolve(&keypair.public_key()).is_some());
    }

    #[test]
    fn registry_rejects_duplicate_and_mismatched_identities() {
        let registry = HostAcceptorIdentityRegistry::new();
        let owner: Arc<dyn Any + Send + Sync> = Arc::new(());
        registry.install_owner(owner.clone()).unwrap();
        let keypair = Keypair::generate();
        let other_keypair = Keypair::generate();
        let (_inbox, inbox_sender) = Inbox::new_transport_only();

        // A keypair that cannot sign for the claimed pubkey is a typed error.
        assert!(matches!(
            registry.register_identity(
                &owner,
                keypair.public_key(),
                Arc::new(other_keypair),
                inbox_sender.clone(),
            ),
            Err(HostAcceptorError::IdentityKeypairMismatch { .. })
        ));

        registry
            .register_identity(
                &owner,
                keypair.public_key(),
                Arc::new(keypair.clone()),
                inbox_sender.clone(),
            )
            .unwrap();
        assert!(matches!(
            registry.register_identity(
                &owner,
                keypair.public_key(),
                Arc::new(keypair),
                inbox_sender,
            ),
            Err(HostAcceptorError::IdentityAlreadyRegistered { .. })
        ));
    }

    // ---- spawn validation ----

    #[tokio::test]
    async fn spawn_rejects_short_pairing_secret() {
        let (registry, _owner) = registry_with_owner();
        let (_tx, rx) = watch::channel(String::from("{}"));
        let result = spawn_host_acceptor(HostAcceptorConfig {
            listen_tcp: "127.0.0.1:0".parse().unwrap(),
            advertise_address: None,
            registry,
            pairing: Some(HostPairingConfig {
                password: "short".to_string(),
                host_keypair: Arc::new(Keypair::generate()),
                participant_name: "host".to_string(),
                descriptor_json: rx,
            }),
            bounds: HostAcceptorBounds::default(),
        })
        .await;
        assert!(matches!(
            result,
            Err(HostAcceptorError::InvalidPairingSecret { .. })
        ));
    }

    #[tokio::test]
    async fn spawn_rejects_pairing_on_a_non_loopback_listener_before_bind() {
        let (registry, _owner) = registry_with_owner();
        let (_tx, rx) = watch::channel(String::from("{}"));
        let addr: SocketAddr = "0.0.0.0:0".parse().expect("wildcard socket address");
        let result = spawn_host_acceptor(HostAcceptorConfig {
            listen_tcp: addr,
            advertise_address: Some("tcp://203.0.113.10:7801".to_string()),
            registry,
            pairing: Some(HostPairingConfig {
                password: "a-very-long-host-pairing-secret-0123456789".to_string(),
                host_keypair: Arc::new(Keypair::generate()),
                participant_name: "host".to_string(),
                descriptor_json: rx,
            }),
            bounds: HostAcceptorBounds::default(),
        })
        .await;
        assert!(matches!(
            result,
            Err(HostAcceptorError::PairingRequiresLoopback { addr: rejected })
                if rejected == addr
        ));
    }

    #[tokio::test]
    async fn spawn_requires_advertise_address_for_non_loopback_bind() {
        let (registry, _owner) = registry_with_owner();
        let result = spawn_host_acceptor(HostAcceptorConfig {
            listen_tcp: "0.0.0.0:0".parse().unwrap(),
            advertise_address: None,
            registry,
            pairing: None,
            bounds: HostAcceptorBounds::default(),
        })
        .await;
        assert!(matches!(
            result,
            Err(HostAcceptorError::AdvertiseAddressRequired { .. })
        ));
    }

    #[tokio::test]
    async fn spawn_rejects_unparseable_advertise_address() {
        let (registry, _owner) = registry_with_owner();
        let result = spawn_host_acceptor(HostAcceptorConfig {
            listen_tcp: "127.0.0.1:0".parse().unwrap(),
            advertise_address: Some("not a peer address".to_string()),
            registry,
            pairing: None,
            bounds: HostAcceptorBounds::default(),
        })
        .await;
        assert!(matches!(
            result,
            Err(HostAcceptorError::InvalidAdvertiseAddress { .. })
        ));
    }

    #[tokio::test]
    async fn spawn_rejects_non_tcp_or_unusable_tcp_advertise_address() {
        for address in [
            "inproc://host",
            "uds:///tmp/host.sock",
            "tcp://host:0",
            "tcp://0.0.0.0:7801",
            "tcp://[::]:7801",
            "tcp://[::ffff:0.0.0.0]:7801",
            "tcp://*:7801",
            "tcp://[not-an-ip]:7801",
            "tcp://[127.0.0.1]:7801",
            "tcp://host",
            "tcp://host:not-a-port",
            "tcp://host:65536",
            "tcp://:7801",
            "tcp://2001:db8::1:7801",
        ] {
            let (registry, _owner) = registry_with_owner();
            let result = spawn_host_acceptor(HostAcceptorConfig {
                listen_tcp: "127.0.0.1:0".parse().unwrap(),
                advertise_address: Some(address.to_string()),
                registry,
                pairing: None,
                bounds: HostAcceptorBounds::default(),
            })
            .await;
            assert!(
                matches!(
                    result,
                    Err(HostAcceptorError::InvalidAdvertiseAddress { .. })
                ),
                "invalid TCP advertise route {address} must fail before the acceptor starts"
            );
        }
    }

    #[tokio::test]
    async fn spawn_accepts_dns_and_bracketed_ipv6_tcp_advertise_addresses() {
        for address in ["tcp://worker.example:7801", "tcp://[2001:db8::1]:7801"] {
            let (registry, _owner) = registry_with_owner();
            let handle = spawn_host_acceptor(HostAcceptorConfig {
                listen_tcp: "127.0.0.1:0".parse().unwrap(),
                advertise_address: Some(address.to_string()),
                registry,
                pairing: None,
                bounds: HostAcceptorBounds::default(),
            })
            .await
            .expect("valid advertised TCP route should not require DNS resolution at startup");
            assert_eq!(handle.advertised_address(), address);
            handle.shutdown().await;
        }
    }

    /// The public route validator the CLI's `--comms-advertise-tcp` shares:
    /// DNS names and IP literals pass unresolved; a wildcard host, a zero or
    /// missing port, and a non-TCP scheme are refused.
    #[test]
    fn advertised_tcp_address_validator_accepts_names_and_refuses_unusable_routes() {
        for address in [
            "tcp://worker.example:7801",
            "tcp://localhost:4200",
            "tcp://203.0.113.10:4200",
            "tcp://[2001:db8::1]:7801",
        ] {
            assert_eq!(
                validate_advertised_tcp_address(address),
                Ok(()),
                "{address}"
            );
        }
        for address in [
            "worker.example:7801",
            "uds:///tmp/host.sock",
            "tcp://worker.example",
            "tcp://worker.example:0",
            "tcp://0.0.0.0:7801",
            "tcp://[::]:7801",
            "tcp://*:7801",
            "tcp://2001:db8::1:7801",
        ] {
            assert!(
                validate_advertised_tcp_address(address).is_err(),
                "{address} must be refused"
            );
        }
    }

    // ---- §11 demux rows over real loopback TCP ----

    /// Two identities on one acceptor: an envelope to A is durably admitted by
    /// A's real runtime before the byte-compatible signed ACK comes from A's
    /// keypair. The same holds independently for B.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn acceptor_demuxes_by_to_and_acks_per_member() {
        let sender_keypair = Keypair::generate();
        let member_a = member_trusting(&sender_keypair.public_key(), true);
        let member_b = member_trusting(&sender_keypair.public_key(), true);
        let (registry, owner) = registry_with_owner();
        register_member(&registry, &owner, &member_a);
        register_member(&registry, &owner, &member_b);
        let handle = spawn_loopback_acceptor(registry, None, HostAcceptorBounds::default()).await;
        let address = handle.advertised_address().to_string();

        let (router, _sender_inbox) = sender_router(&sender_keypair);
        let peer_a = trust_recipient(
            &router,
            "member-a",
            &member_a.keypair.public_key(),
            &address,
        );
        let peer_b = trust_recipient(
            &router,
            "member-b",
            &member_b.keypair.public_key(),
            &address,
        );

        let finalize_a = spawn_finalize_next_runtime(&member_a);
        let outcome_a = router
            .send(peer_a, test_message())
            .await
            .expect("send to A");
        assert_eq!(outcome_a.delivery, PeerDeliveryOutcome::Acked);
        let candidate_a = finalize_a.await.expect("A finalizer task");
        assert_eq!(candidate_a.interaction.id.0, outcome_a.envelope_id);
        assert!(
            member_b.inbox.test_classified_entries_snapshot().is_empty(),
            "B must not see A's envelope"
        );

        let finalize_b = spawn_finalize_next_runtime(&member_b);
        let outcome_b = router
            .send(peer_b, test_message())
            .await
            .expect("send to B");
        assert_eq!(outcome_b.delivery, PeerDeliveryOutcome::Acked);
        let candidate_b = finalize_b.await.expect("B finalizer task");
        assert_eq!(candidate_b.interaction.id.0, outcome_b.envelope_id);
        assert!(member_a.inbox.test_classified_entries_snapshot().is_empty());

        handle.shutdown().await;
    }

    /// An envelope addressed to an unregistered identity is refused with no
    /// ack — the sender observes `PeerOffline`.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn acceptor_send_to_unregistered_identity_reports_peer_offline() {
        let sender_keypair = Keypair::generate();
        let member_a = member_trusting(&sender_keypair.public_key(), true);
        let stranger = Keypair::generate();
        let (registry, owner) = registry_with_owner();
        register_member(&registry, &owner, &member_a);
        let handle = spawn_loopback_acceptor(registry, None, HostAcceptorBounds::default()).await;
        let address = handle.advertised_address().to_string();

        let (router, _sender_inbox) = sender_router(&sender_keypair);
        let peer_stranger = trust_recipient(&router, "stranger", &stranger.public_key(), &address);

        let outcome = router.send(peer_stranger, test_message()).await;
        assert!(
            matches!(outcome, Err(SendError::PeerOffline)),
            "misaddressed envelope must surface sender-side as PeerOffline, got {outcome:?}"
        );
        assert!(member_a.inbox.test_classified_entries_snapshot().is_empty());

        handle.shutdown().await;
    }

    /// Register → remove → send is rejected exactly like never-registered.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn acceptor_rejects_registered_then_removed_identity() {
        let sender_keypair = Keypair::generate();
        let member_a = member_trusting(&sender_keypair.public_key(), true);
        let (registry, owner) = registry_with_owner();
        register_member(&registry, &owner, &member_a);
        let handle =
            spawn_loopback_acceptor(registry.clone(), None, HostAcceptorBounds::default()).await;
        let address = handle.advertised_address().to_string();

        let (router, _sender_inbox) = sender_router(&sender_keypair);
        let peer_a = trust_recipient(
            &router,
            "member-a",
            &member_a.keypair.public_key(),
            &address,
        );

        let finalize_before = spawn_finalize_next_runtime(&member_a);
        let before = router
            .send(peer_a, test_message())
            .await
            .expect("send while registered");
        assert_eq!(before.delivery, PeerDeliveryOutcome::Acked);
        let candidate = finalize_before.await.expect("registered finalizer task");
        assert_eq!(candidate.interaction.id.0, before.envelope_id);

        assert!(
            registry
                .remove_identity(&owner, &member_a.keypair.public_key())
                .expect("owner removal")
        );

        let after = router.send(peer_a, test_message()).await;
        assert!(
            matches!(after, Err(SendError::PeerOffline)),
            "removed identity must reject like never-registered, got {after:?}"
        );
        assert!(member_a.inbox.test_classified_entries_snapshot().is_empty());

        handle.shutdown().await;
    }

    /// D1 type-level pin: `HostAcceptorConfig` has no peer-auth field to
    /// consult, so even an identity whose own inbox context was built from a
    /// `require_peer_auth = false` configuration still rejects unsigned
    /// envelopes at the acceptor's hardwired signature gate.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn acceptor_rejects_unsigned_envelope_and_has_no_auth_knob() {
        let sender_keypair = Keypair::generate();
        let member_a = member_trusting(&sender_keypair.public_key(), false);
        let (registry, owner) = registry_with_owner();
        register_member(&registry, &owner, &member_a);
        let handle = spawn_loopback_acceptor(registry, None, HostAcceptorBounds::default()).await;

        let envelope = Envelope {
            id: Uuid::new_v4(),
            from: sender_keypair.public_key(),
            to: member_a.keypair.public_key(),
            kind: test_message(),
            sig: Signature::new([0u8; 64]), // unsigned
        };
        let bytes = envelope_frame_bytes(&envelope);

        let mut stream = TcpStream::connect(handle.local_addr())
            .await
            .expect("connect");
        stream.write_all(&bytes).await.expect("write frame");
        let mut buf = [0u8; 64];
        let read = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf))
            .await
            .expect("read completes before deadline")
            .expect("read");
        assert_eq!(
            read, 0,
            "connection must close with no ack for an unsigned envelope"
        );
        assert!(member_a.inbox.test_classified_entries_snapshot().is_empty());

        handle.shutdown().await;
    }

    /// §11 byte-compat row at the acceptor: hand-encoded frame bytes (u32-BE
    /// length prefix + ciborium CBOR) drive the demux path end to end; the
    /// signature verifies, delivery happens, and the ack decodes with the
    /// addressed member as signer.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn acceptor_accepts_hand_encoded_envelope_bytes() {
        let sender_keypair = Keypair::generate();
        let member_a = member_trusting(&sender_keypair.public_key(), true);
        let (registry, owner) = registry_with_owner();
        register_member(&registry, &owner, &member_a);
        let handle = spawn_loopback_acceptor(registry, None, HostAcceptorBounds::default()).await;

        let mut envelope = Envelope {
            id: Uuid::new_v4(),
            from: sender_keypair.public_key(),
            to: member_a.keypair.public_key(),
            kind: test_message(),
            sig: Signature::new([0u8; 64]),
        };
        envelope.sign(&sender_keypair);
        let original_id = envelope.id;
        let bytes = envelope_frame_bytes(&envelope);

        let mut stream = TcpStream::connect(handle.local_addr())
            .await
            .expect("connect");
        let finalize = spawn_finalize_next_runtime(&member_a);
        stream.write_all(&bytes).await.expect("write frame");
        let mut framed = FramedRead::new(
            &mut stream,
            TransportCodec::new(crate::transport::MAX_PAYLOAD_SIZE),
        );
        let ack = match tokio::time::timeout(Duration::from_secs(5), framed.next()).await {
            Ok(Some(Ok(frame))) => frame.envelope,
            other => panic!("expected ack frame, got {other:?}"),
        };
        match ack.kind {
            MessageKind::Ack { in_reply_to } => assert_eq!(in_reply_to, original_id),
            _ => panic!("expected Ack"),
        }
        assert_eq!(ack.from, member_a.keypair.public_key());
        assert!(ack.verify());

        let candidate = finalize.await.expect("hand-encoded finalizer task");
        assert_eq!(candidate.interaction.id.0, original_id);

        handle.shutdown().await;
    }

    // ---- connections kept open while trust rows are owed ----

    /// Bounds whose deadline no row below reaches: a span opened under them
    /// ends only when the row ends it.
    #[cfg(feature = "workspace-tests")]
    fn bounds_with_a_distant_deadline(max_connections: usize) -> HostAcceptorBounds {
        HostAcceptorBounds {
            max_connections,
            read_deadline: Duration::from_mins(10),
            pairing_rate: PairingRateLimit::default(),
        }
    }

    /// A member that trusts nobody the rows below send as.
    #[cfg(feature = "workspace-tests")]
    fn member_trusting_somebody_else() -> MemberFixture {
        member_trusting(&Keypair::generate().public_key(), true)
    }

    #[cfg(feature = "workspace-tests")]
    fn register_member_owing_rows(
        registry: &HostAcceptorIdentityRegistry,
        owner: &Arc<dyn Any + Send + Sync>,
        member: &MemberFixture,
    ) {
        registry
            .register_identity_owing_rows(
                owner,
                member.keypair.public_key(),
                Arc::new(member.keypair.clone()),
                member.inbox_sender.clone(),
            )
            .expect("identity registration owing rows");
    }

    #[cfg(feature = "workspace-tests")]
    fn trust_sender(member: &MemberFixture, sender_pubkey: &PubKey) {
        member
            .trusted
            .write()
            .insert(TrustEntry {
                peer_id: sender_pubkey.to_peer_id(),
                name: PeerName::new("late-sender").expect("valid peer name"),
                pubkey: *sender_pubkey,
                address: PeerAddress::parse("tcp://127.0.0.1:1").expect("valid peer address"),
                meta: crate::PeerMeta::default(),
            })
            .expect("late sender trust insert");
    }

    /// One signed message frame from `sender` to `to`, with its envelope id.
    #[cfg(feature = "workspace-tests")]
    fn signed_message_frame(sender: &Keypair, to: PubKey) -> (Uuid, Vec<u8>) {
        let mut envelope = Envelope {
            id: Uuid::new_v4(),
            from: sender.public_key(),
            to,
            kind: test_message(),
            sig: Signature::new([0u8; 64]),
        };
        envelope.sign(sender);
        (envelope.id, envelope_frame_bytes(&envelope))
    }

    /// Open a connection and hand over one whole frame.
    #[cfg(feature = "workspace-tests")]
    async fn connect_and_write(addr: SocketAddr, frame: &[u8]) -> TcpStream {
        let mut stream = TcpStream::connect(addr).await.expect("connect");
        stream.write_all(frame).await.expect("write frame");
        stream
    }

    /// Everything the acceptor writes before it closes the connection.
    #[cfg(feature = "workspace-tests")]
    async fn bytes_until_close(stream: &mut TcpStream) -> Vec<u8> {
        let mut bytes = Vec::new();
        tokio::time::timeout(Duration::from_mins(1), stream.read_to_end(&mut bytes))
            .await
            .expect("the acceptor closes the connection")
            .expect("read until close");
        bytes
    }

    #[cfg(feature = "workspace-tests")]
    async fn wait_for_kept(kept: &mut watch::Receiver<usize>, exactly: usize) {
        tokio::time::timeout(
            Duration::from_mins(1),
            kept.wait_for(|kept_open| *kept_open == exactly),
        )
        .await
        .expect("the acceptor reports its kept connections")
        .expect("the registry outlives the row");
    }

    /// Present but not yet trusted: inside the span the envelope is neither
    /// refused nor answered; once the sender's row is in and the acceptor is
    /// told, it is taken once and acknowledged by the addressed identity.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn an_envelope_kept_while_its_row_is_owed_is_taken_once_the_row_lands() {
        let sender = Keypair::generate();
        let member = member_trusting_somebody_else();
        let (registry, owner) = registry_with_owner();
        let handle =
            spawn_loopback_acceptor(registry.clone(), None, bounds_with_a_distant_deadline(8))
                .await;
        register_member_owing_rows(&registry, &owner, &member);
        assert!(registry.rows_owed(), "the registration opened the span");

        let mut kept = registry.parked_connections();
        let (envelope_id, frame) = signed_message_frame(&sender, member.keypair.public_key());
        let mut stream = connect_and_write(handle.local_addr(), &frame).await;
        wait_for_kept(&mut kept, 1).await;
        assert!(
            member.inbox.test_classified_entries_snapshot().is_empty(),
            "nothing is admitted while the sender's row is owed"
        );

        trust_sender(&member, &sender.public_key());
        registry.trust_rows_changed();
        let finalize = spawn_finalize_next_runtime(&member);
        let mut framed = FramedRead::new(
            &mut stream,
            TransportCodec::new(crate::transport::MAX_PAYLOAD_SIZE),
        );
        let ack = match tokio::time::timeout(Duration::from_mins(1), framed.next()).await {
            Ok(Some(Ok(frame))) => frame.envelope,
            other => panic!("expected ack frame once the row landed, got {other:?}"),
        };
        match ack.kind {
            MessageKind::Ack { in_reply_to } => assert_eq!(in_reply_to, envelope_id),
            _ => panic!("expected Ack"),
        }
        assert_eq!(ack.from, member.keypair.public_key());
        assert!(ack.verify());
        let candidate = finalize.await.expect("finalizer task");
        assert_eq!(candidate.interaction.id.0, envelope_id);
        wait_for_kept(&mut kept, 0).await;
        assert!(
            member.inbox.test_classified_entries_snapshot().is_empty(),
            "the envelope was taken exactly once"
        );

        handle.shutdown().await;
    }

    /// A message with `marks` that arrives at the host's one listener while
    /// its sender's row is owed, and is admitted once the row lands: the
    /// queue entry holds the marks the sender signed, and the
    /// acknowledgement names `named` as taken, as for a marked message that
    /// is answered at once.
    #[cfg(feature = "workspace-tests")]
    async fn a_kept_marked_message_is_taken_with(
        marks: meerkat_core::comms::PeerMessageMarks,
        named: Vec<meerkat_core::comms::PeerMessageMember>,
    ) {
        use crate::signed_extras::SignedKindExtras;

        let sender = Keypair::generate();
        let member = member_trusting_somebody_else();
        let (registry, owner) = registry_with_owner();
        let handle =
            spawn_loopback_acceptor(registry.clone(), None, bounds_with_a_distant_deadline(8))
                .await;
        register_member_owing_rows(&registry, &owner, &member);

        let marked = SignedKindExtras::marks(marks.clone())
            .frame(
                Envelope {
                    id: Uuid::new_v4(),
                    from: sender.public_key(),
                    to: member.keypair.public_key(),
                    kind: test_message(),
                    sig: Signature::new([0u8; 64]),
                },
                Some(&sender),
            )
            .expect("the marks ride a peer message");
        let envelope_id = marked.envelope.id;
        let mut frame = u32::try_from(marked.raw.len())
            .expect("frame length fits")
            .to_be_bytes()
            .to_vec();
        frame.extend_from_slice(&marked.raw);

        let mut kept = registry.parked_connections();
        let mut stream = connect_and_write(handle.local_addr(), &frame).await;
        wait_for_kept(&mut kept, 1).await;
        assert!(
            member.inbox.test_classified_entries_snapshot().is_empty(),
            "nothing is admitted while the sender's row is owed"
        );

        trust_sender(&member, &sender.public_key());
        registry.trust_rows_changed();
        let inbox = Arc::clone(&member.inbox);
        let finalizer = Arc::clone(&member.runtime_finalizer);
        let claim = tokio::spawn(async move {
            let claimed = loop {
                if let Some(claimed) = inbox.try_claim_one_classified() {
                    break claimed;
                }
                tokio::task::yield_now().await;
            };
            let entry_marks = claimed.entry.message_marks.clone();
            let claim = crate::runtime::comms_runtime::test_peer_ingress_queue_claim(claimed);
            let candidate = finalizer
                .finalize(claim)
                .await
                .expect("real test MeerkatMachine must durably finalize the exact host claim");
            (entry_marks, candidate)
        });
        let mut framed = FramedRead::new(
            &mut stream,
            TransportCodec::new(crate::transport::MAX_PAYLOAD_SIZE),
        );
        let ack = match tokio::time::timeout(Duration::from_mins(1), framed.next()).await {
            Ok(Some(Ok(frame))) => frame,
            other => panic!("expected ack frame once the row landed, got {other:?}"),
        };
        assert!(
            matches!(ack.envelope.kind, MessageKind::Ack { in_reply_to } if in_reply_to == envelope_id),
            "{:?}",
            ack.envelope.kind
        );
        assert_eq!(ack.envelope.from, member.keypair.public_key());
        assert!(
            ack.verify_signature(),
            "the naming acknowledgement is signed"
        );
        assert_eq!(SignedKindExtras::of_received(&ack).took, Some(named));
        let (entry_marks, candidate) = claim.await.expect("claim task");
        assert_eq!(
            entry_marks, marks,
            "the admission that follows the landed row carries the marks"
        );
        assert_eq!(candidate.interaction.id.0, envelope_id);
        wait_for_kept(&mut kept, 0).await;

        handle.shutdown().await;
    }

    /// A kept message carries its delivery marks into the admission that
    /// follows the landed row: a brief and the fact that an attachment was
    /// too large.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn a_marked_message_kept_while_its_row_is_owed_is_taken_with_its_marks() {
        use meerkat_core::comms::{
            PeerAttachment, PeerBrief, PeerBriefTopic, PeerMessageMarks, PeerMessageMember,
        };

        a_kept_marked_message_is_taken_with(
            PeerMessageMarks::default()
                .with_brief(PeerBrief::new(
                    PeerBriefTopic::parse("status").expect("a topic"),
                ))
                .with_attachments(vec![PeerAttachment::too_large(
                    Some("report.pdf".to_string()),
                    "application/pdf",
                    7_000_000,
                    1_048_576,
                )]),
            vec![PeerMessageMember::Brief, PeerMessageMember::Attachments],
        )
        .await;
    }

    /// A reference to a blob of the sender's store crosses the host's one
    /// listener as any mark does: the member's queue entry holds the
    /// reference with its name, media type, size and blob id, and the
    /// acknowledgement names the attachments as taken.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn a_reference_to_a_senders_blob_is_taken_through_the_hosts_listener() {
        use meerkat_core::comms::{PeerAttachment, PeerMessageMarks, PeerMessageMember};

        a_kept_marked_message_is_taken_with(
            PeerMessageMarks::default().with_attachments(vec![PeerAttachment::blob(
                Some("report.pdf".to_string()),
                "application/pdf",
                5,
                meerkat_core::BlobId::from("sha256:host-listener-document".to_string()),
            )]),
            vec![PeerMessageMember::Attachments],
        )
        .await;
    }

    /// The span, not the key, decides. Inside it an envelope for a key no
    /// identity has is kept exactly like one for an identity that does not
    /// trust its sender; one span end releases both, and both close with the
    /// bytes an absent key and an untrusted sender get at once outside it.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn inside_the_span_an_absent_key_is_kept_and_closed_like_an_untrusted_sender() {
        let sender = Keypair::generate();
        let member = member_trusting_somebody_else();
        let absent_key = Keypair::generate().public_key();
        let (registry, owner) = registry_with_owner();
        let handle =
            spawn_loopback_acceptor(registry.clone(), None, bounds_with_a_distant_deadline(8))
                .await;
        register_member_owing_rows(&registry, &owner, &member);

        let mut kept = registry.parked_connections();
        let (_, to_absent) = signed_message_frame(&sender, absent_key);
        let (_, to_untrusting) = signed_message_frame(&sender, member.keypair.public_key());
        let mut absent_inside = connect_and_write(handle.local_addr(), &to_absent).await;
        let mut untrusting_inside = connect_and_write(handle.local_addr(), &to_untrusting).await;
        wait_for_kept(&mut kept, 2).await;
        assert!(
            registry.rows_owed(),
            "both are kept under the one open span"
        );

        registry.end_rows_owed_span_for_test();
        let absent_inside_bytes = bytes_until_close(&mut absent_inside).await;
        let untrusting_inside_bytes = bytes_until_close(&mut untrusting_inside).await;
        wait_for_kept(&mut kept, 0).await;
        assert!(!registry.rows_owed());

        // Outside the span: the same two envelopes, refused at once. The
        // kept count never moves again.
        kept.borrow_and_update();
        let (_, to_absent) = signed_message_frame(&sender, absent_key);
        let (_, to_untrusting) = signed_message_frame(&sender, member.keypair.public_key());
        let mut absent_outside = connect_and_write(handle.local_addr(), &to_absent).await;
        let absent_outside_bytes = bytes_until_close(&mut absent_outside).await;
        let mut untrusting_outside = connect_and_write(handle.local_addr(), &to_untrusting).await;
        let untrusting_outside_bytes = bytes_until_close(&mut untrusting_outside).await;
        assert!(
            !kept.has_changed().expect("the registry outlives the row"),
            "outside a span no connection is kept"
        );

        assert_eq!(absent_outside_bytes, Vec::<u8>::new());
        assert_eq!(absent_inside_bytes, absent_outside_bytes);
        assert_eq!(untrusting_inside_bytes, absent_outside_bytes);
        assert_eq!(untrusting_outside_bytes, absent_outside_bytes);
        assert!(
            member.inbox.test_classified_entries_snapshot().is_empty(),
            "nothing from the untrusted sender was admitted"
        );

        handle.shutdown().await;
    }

    /// A sender the addressed identity already trusts is never kept, span or
    /// no span: it is acknowledged at once.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn inside_the_span_a_trusted_sender_is_answered_at_once() {
        let sender = Keypair::generate();
        let member = member_trusting(&sender.public_key(), true);
        let (registry, owner) = registry_with_owner();
        let handle =
            spawn_loopback_acceptor(registry.clone(), None, bounds_with_a_distant_deadline(8))
                .await;
        register_member_owing_rows(&registry, &owner, &member);
        assert!(registry.rows_owed());

        let mut kept = registry.parked_connections();
        kept.borrow_and_update();
        let (envelope_id, frame) = signed_message_frame(&sender, member.keypair.public_key());
        let finalize = spawn_finalize_next_runtime(&member);
        let mut stream = connect_and_write(handle.local_addr(), &frame).await;
        let mut framed = FramedRead::new(
            &mut stream,
            TransportCodec::new(crate::transport::MAX_PAYLOAD_SIZE),
        );
        let ack = match tokio::time::timeout(Duration::from_mins(1), framed.next()).await {
            Ok(Some(Ok(frame))) => frame.envelope,
            other => panic!("expected ack frame, got {other:?}"),
        };
        assert!(matches!(ack.kind, MessageKind::Ack { in_reply_to } if in_reply_to == envelope_id));
        finalize.await.expect("finalizer task");
        assert!(
            !kept.has_changed().expect("the registry outlives the row"),
            "a trusted sender's connection is never kept"
        );

        handle.shutdown().await;
    }

    /// The host has observed EOF before the trust row is published. Closing
    /// the sender locally does not establish that ordering: the I/O driver
    /// may still report its close after the trust notification. The scripted
    /// rows in `io_task::tests::kept_close_rows` cover both observations at
    /// the final admission probe without depending on reactor scheduling.
    #[cfg(feature = "workspace-tests")]
    async fn a_kept_envelope_is_not_taken_after_the_host_observes_the_sender_close() {
        let sender = Keypair::generate();
        let member = member_trusting_somebody_else();
        let (registry, owner) = registry_with_owner();
        let handle =
            spawn_loopback_acceptor(registry.clone(), None, bounds_with_a_distant_deadline(8))
                .await;
        register_member_owing_rows(&registry, &owner, &member);

        let mut kept = registry.parked_connections();
        let (_, frame) = signed_message_frame(&sender, member.keypair.public_key());
        let stream = connect_and_write(handle.local_addr(), &frame).await;
        wait_for_kept(&mut kept, 1).await;
        assert!(member.inbox.test_classified_entries_snapshot().is_empty());

        drop(stream);
        // Trust is still absent, the span stays open, and no runtime takes
        // an entry. Only the host observing EOF can finish this connection.
        wait_for_kept(&mut kept, 0).await;
        assert!(registry.rows_owed(), "the trust span did not expire");
        assert!(!member.inbox_sender.trusts_sender(&sender.public_key()));
        assert!(member.inbox.test_classified_entries_snapshot().is_empty());

        trust_sender(&member, &sender.public_key());
        registry.trust_rows_changed();
        handle.shutdown().await;
        assert!(
            member.inbox.test_classified_entries_snapshot().is_empty(),
            "a trust row cannot revive an envelope after the host observed EOF"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn a_kept_envelope_is_not_taken_after_observed_close_on_a_current_thread_runtime() {
        a_kept_envelope_is_not_taken_after_the_host_observes_the_sender_close().await;
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_kept_envelope_is_not_taken_after_observed_close_on_a_multi_thread_runtime() {
        a_kept_envelope_is_not_taken_after_the_host_observes_the_sender_close().await;
    }

    /// Only a refusal that judged nothing but the address and the sender's
    /// trust row is followed by a second admission. An envelope refused for
    /// another reason (here: the member's inbox was full) is kept like any
    /// refusal while its sender is not trusted, and is refused as first
    /// judged once the sender is: it is never admitted again, although the
    /// inbox has a place by then.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn a_refusal_that_is_not_about_trust_is_never_followed_by_a_second_admission() {
        let sender = Keypair::generate();
        let first_sender = Keypair::generate();
        let member = member_trusting_with_inbox_places(&first_sender.public_key(), true, Some(1));
        let (registry, owner) = registry_with_owner();
        let handle =
            spawn_loopback_acceptor(registry.clone(), None, bounds_with_a_distant_deadline(8))
                .await;
        register_member_owing_rows(&registry, &owner, &member);
        let mut kept = registry.parked_connections();

        // The inbox's one place is taken by a trusted sender's envelope that
        // no runtime has consumed yet.
        let (first_id, first_frame) =
            signed_message_frame(&first_sender, member.keypair.public_key());
        let _first_stream = connect_and_write(handle.local_addr(), &first_frame).await;
        tokio::time::timeout(Duration::from_mins(1), async {
            while member.inbox.test_classified_entries_snapshot().len() != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the trusted sender's envelope is queued");

        // The untrusted sender's envelope is refused for the full inbox, and
        // kept, because its sender is not trusted and the span is open.
        let (_, frame) = signed_message_frame(&sender, member.keypair.public_key());
        let mut stream = connect_and_write(handle.local_addr(), &frame).await;
        wait_for_kept(&mut kept, 1).await;

        // The place frees, then the sender's row lands.
        let candidate = spawn_finalize_next_runtime(&member)
            .await
            .expect("finalizer task");
        assert_eq!(candidate.interaction.id.0, first_id);
        assert!(member.inbox.test_classified_entries_snapshot().is_empty());
        trust_sender(&member, &sender.public_key());
        registry.trust_rows_changed();

        // Refused as first judged, at once: a trusted sender is never kept.
        assert_eq!(bytes_until_close(&mut stream).await, Vec::<u8>::new());
        wait_for_kept(&mut kept, 0).await;
        assert!(
            member.inbox.test_classified_entries_snapshot().is_empty(),
            "the envelope refused for a full inbox was admitted a second time"
        );

        handle.shutdown().await;
    }

    /// Kept connections are bounded by the acceptor's existing connection
    /// cap: each holds its accept permit, so one connection over the cap is
    /// dropped at the accept loop exactly as before, with nothing read.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn kept_connections_count_against_the_connection_cap() {
        let sender = Keypair::generate();
        let member = member_trusting_somebody_else();
        let (registry, owner) = registry_with_owner();
        let handle =
            spawn_loopback_acceptor(registry.clone(), None, bounds_with_a_distant_deadline(1))
                .await;
        register_member_owing_rows(&registry, &owner, &member);

        let mut kept = registry.parked_connections();
        let (_, frame) = signed_message_frame(&sender, member.keypair.public_key());
        let mut held = connect_and_write(handle.local_addr(), &frame).await;
        wait_for_kept(&mut kept, 1).await;

        let mut over_the_cap = TcpStream::connect(handle.local_addr())
            .await
            .expect("connect over the cap");
        assert_eq!(
            bytes_until_close(&mut over_the_cap).await,
            Vec::<u8>::new(),
            "the connection over the cap is dropped without data"
        );
        assert_eq!(handle.overflow_dropped(), 1);
        assert_eq!(
            *kept.borrow(),
            1,
            "the kept connection is still the only one"
        );

        registry.end_rows_owed_span_for_test();
        assert_eq!(bytes_until_close(&mut held).await, Vec::<u8>::new());

        handle.shutdown().await;
    }

    /// The span ends by itself one connection deadline after it was opened,
    /// and a connection kept until then closes with nothing written.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn the_span_ends_at_the_connection_deadline_and_closes_what_it_kept() {
        let sender = Keypair::generate();
        let member = member_trusting_somebody_else();
        let (registry, owner) = registry_with_owner();
        let bounds = HostAcceptorBounds {
            max_connections: 8,
            read_deadline: Duration::from_secs(3),
            pairing_rate: PairingRateLimit::default(),
        };
        let handle = spawn_loopback_acceptor(registry.clone(), None, bounds).await;
        let mut kept = registry.parked_connections();
        kept.borrow_and_update();
        let (_, frame) = signed_message_frame(&sender, Keypair::generate().public_key());

        // The span opens before the connection is accepted, so the span's
        // end comes before the connection's own deadline.
        register_member_owing_rows(&registry, &owner, &member);
        let mut stream = connect_and_write(handle.local_addr(), &frame).await;
        assert_eq!(bytes_until_close(&mut stream).await, Vec::<u8>::new());
        assert!(
            kept.has_changed().expect("the registry outlives the row"),
            "the connection was kept before the span ended"
        );
        wait_for_kept(&mut kept, 0).await;
        assert!(!registry.rows_owed(), "the span ended by its own bound");

        handle.shutdown().await;
    }

    /// Registering the inbox a key already resolves to opens no span (that
    /// runtime kept its rows); a new inbox for the key does.
    #[test]
    fn registering_the_same_runtime_again_opens_no_span() {
        let (registry, owner) = registry_with_owner();
        let keypair = Arc::new(Keypair::generate());
        let (_inbox, inbox_sender) = Inbox::new_transport_only();
        assert!(!registry.rows_owed());
        registry
            .register_identity_owing_rows(
                &owner,
                keypair.public_key(),
                Arc::clone(&keypair),
                inbox_sender.clone(),
            )
            .expect("first registration");
        assert!(registry.rows_owed());
        registry.end_rows_owed_span_for_test();

        registry
            .register_identity_owing_rows(
                &owner,
                keypair.public_key(),
                Arc::clone(&keypair),
                inbox_sender.clone(),
            )
            .expect("same runtime again");
        assert!(!registry.rows_owed(), "the same inbox owes no rows");
        let resolved = registry
            .resolve(&keypair.public_key())
            .expect("the key still resolves");
        assert!(resolved.1.same_inbox(&inbox_sender));

        let (_next_inbox, next_sender) = Inbox::new_transport_only();
        registry
            .register_identity_owing_rows(
                &owner,
                keypair.public_key(),
                Arc::clone(&keypair),
                next_sender.clone(),
            )
            .expect("a rebuilt runtime under the same key");
        assert!(registry.rows_owed(), "a new inbox owes its rows");
        let resolved = registry
            .resolve(&keypair.public_key())
            .expect("the key resolves to the new inbox");
        assert!(resolved.1.same_inbox(&next_sender));
    }

    /// Replacing a registered key never leaves a moment in which the key
    /// resolves to nothing: a reader that resolves without pause while the
    /// entry is replaced many times always finds an identity.
    ///
    /// This row is a search, not a proof. A replacement made in two steps
    /// (remove, then register) fails it only when a read falls between the
    /// two, which is by chance: tried once with that form, the reader found
    /// the key unresolved 868 times in 151407 reads. The one lock section of
    /// `register_identity_owing_rows` is what holds; the row would notice
    /// its loss with that likelihood, not with certainty.
    #[test]
    fn replacing_a_registered_identity_never_leaves_the_key_unresolved() {
        let (registry, owner) = registry_with_owner();
        let keypair = Arc::new(Keypair::generate());
        let pubkey = keypair.public_key();
        let (_inbox, inbox_sender) = Inbox::new_transport_only();
        registry
            .register_identity_owing_rows(&owner, pubkey, Arc::clone(&keypair), inbox_sender)
            .expect("first registration");

        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reads = Arc::new(AtomicU64::new(0));
        let reader = {
            let registry = Arc::clone(&registry);
            let stop = Arc::clone(&stop);
            let reads = Arc::clone(&reads);
            std::thread::spawn(move || {
                let mut unresolved = 0_u64;
                while !stop.load(Ordering::Acquire) {
                    if registry.resolve(&pubkey).is_none() {
                        unresolved += 1;
                    }
                    reads.fetch_add(1, Ordering::Release);
                }
                unresolved
            })
        };
        // The replacements start only once the reader is reading, and the
        // reader stops only after the last of them.
        while reads.load(Ordering::Acquire) == 0 {
            std::thread::yield_now();
        }
        for _ in 0..200_000 {
            let (_inbox, replacement) = Inbox::new_transport_only();
            registry
                .register_identity_owing_rows(&owner, pubkey, Arc::clone(&keypair), replacement)
                .expect("replacement");
        }
        stop.store(true, Ordering::Release);
        let unresolved = reader.join().expect("reader thread");
        let reads = reads.load(Ordering::Acquire);
        assert_eq!(
            unresolved, 0,
            "the key resolved to nothing {unresolved} times in {reads} reads"
        );
    }

    // ---- pre-auth bounds (§21.2) ----

    #[tokio::test]
    async fn acceptor_connection_cap_drops_overflow() {
        let (registry, _owner) = registry_with_owner();
        let bounds = HostAcceptorBounds {
            max_connections: 1,
            read_deadline: Duration::from_secs(30),
            pairing_rate: PairingRateLimit::default(),
        };
        let handle = spawn_loopback_acceptor(registry, None, bounds).await;

        // First connection stalls, holding the single permit.
        let _held = TcpStream::connect(handle.local_addr())
            .await
            .expect("connect held");
        // Second connection must be dropped at the accept loop.
        let mut overflow = TcpStream::connect(handle.local_addr())
            .await
            .expect("connect overflow");
        let mut buf = [0u8; 8];
        let read = tokio::time::timeout(Duration::from_secs(5), overflow.read(&mut buf))
            .await
            .expect("overflow connection must be closed promptly")
            .expect("read");
        assert_eq!(read, 0, "over-cap connection must be dropped without data");
        assert_eq!(handle.overflow_dropped(), 1);

        handle.shutdown().await;
    }

    #[tokio::test]
    async fn acceptor_read_deadline_closes_stalled_connection() {
        let (registry, _owner) = registry_with_owner();
        let bounds = HostAcceptorBounds {
            max_connections: 4,
            read_deadline: Duration::from_millis(200),
            pairing_rate: PairingRateLimit::default(),
        };
        let handle = spawn_loopback_acceptor(registry, None, bounds).await;

        // Open and stall: send nothing.
        let mut stream = TcpStream::connect(handle.local_addr())
            .await
            .expect("connect");
        let mut buf = [0u8; 8];
        let read = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf))
            .await
            .expect("stalled connection must be closed by the read deadline")
            .expect("read");
        assert_eq!(read, 0, "stalled connection must be closed with no data");

        handle.shutdown().await;
    }

    #[tokio::test]
    async fn host_pairing_entire_handshake_obeys_acceptor_read_deadline() {
        let (pairing, _tx, _host_keypair, _password) =
            pairing_fixture(r#"{"kind":"host","bootstrap_token":"tok-1"}"#);
        let (registry, _owner) = registry_with_owner();
        let bounds = HostAcceptorBounds {
            max_connections: 4,
            read_deadline: Duration::from_millis(200),
            pairing_rate: PairingRateLimit::default(),
        };
        let handle = spawn_loopback_acceptor(registry, Some(pairing), bounds).await;

        let stream = TcpStream::connect(handle.local_addr())
            .await
            .expect("connect");
        let mut reader = tokio::io::BufReader::new(stream);
        reader
            .get_mut()
            .write_all(b"{\"kind\":\"meerkat_pairing_hello\",\"version\":1}\n")
            .await
            .expect("write hello");
        let mut line = String::new();
        reader.read_line(&mut line).await.expect("read challenge");
        let challenge: serde_json::Value = serde_json::from_str(&line).expect("challenge JSON");
        assert_eq!(challenge["kind"], PAIRING_CHALLENGE_KIND);

        // Stall before proof. This used to bypass the configured 200ms
        // acceptor budget and inherit read_pairing_message's independent
        // ten-second timeout. The one outer connection deadline must close
        // the socket promptly instead.
        let mut byte = [0_u8; 1];
        let read = tokio::time::timeout(Duration::from_secs(1), reader.read(&mut byte))
            .await
            .expect("the configured host acceptor deadline must close pairing");
        match read {
            Ok(0) => {}
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
            other => panic!("stalled pairing must close without data, got {other:?}"),
        }

        handle.shutdown().await;
    }

    #[tokio::test]
    async fn host_acceptor_shutdown_joins_accepted_pairing_tasks() {
        let (pairing, _tx, _host_keypair, _password) =
            pairing_fixture(r#"{"kind":"host","bootstrap_token":"tok-1"}"#);
        let (registry, _owner) = registry_with_owner();
        let bounds = HostAcceptorBounds {
            max_connections: 4,
            read_deadline: Duration::from_millis(200),
            pairing_rate: PairingRateLimit::default(),
        };
        let handle = spawn_loopback_acceptor(registry, Some(pairing), bounds).await;

        let stream = TcpStream::connect(handle.local_addr())
            .await
            .expect("connect");
        let mut reader = tokio::io::BufReader::new(stream);
        reader
            .get_mut()
            .write_all(b"{\"kind\":\"meerkat_pairing_hello\",\"version\":1}\n")
            .await
            .expect("write hello");
        let mut line = String::new();
        reader.read_line(&mut line).await.expect("read challenge");

        tokio::time::timeout(Duration::from_secs(1), handle.shutdown())
            .await
            .expect("shutdown must join the deadline-bounded child task");

        // Successful shutdown is an ownership boundary: no detached pairing
        // task may retain the accepted socket after it returns.
        let mut byte = [0_u8; 1];
        let read = tokio::time::timeout(Duration::from_millis(50), reader.read(&mut byte))
            .await
            .expect("joined child must already have released its socket");
        match read {
            Ok(0) => {}
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
            other => panic!("shutdown must leave no live child transport, got {other:?}"),
        }
    }

    // ---- host pairing branch (DEC-P2-3 / DEC-P2-4) ----

    fn pairing_fixture(
        descriptor: &str,
    ) -> (
        HostPairingConfig,
        watch::Sender<String>,
        Arc<Keypair>,
        String,
    ) {
        let password = "a-very-long-host-pairing-secret-0123456789".to_string();
        let host_keypair = Arc::new(Keypair::generate());
        let (tx, rx) = watch::channel(descriptor.to_string());
        (
            HostPairingConfig {
                password: password.clone(),
                host_keypair: host_keypair.clone(),
                participant_name: "mob-host".to_string(),
                descriptor_json: rx,
            },
            tx,
            host_keypair,
            password,
        )
    }

    async fn pairing_handshake(
        addr: SocketAddr,
        password: &str,
    ) -> (serde_json::Value, serde_json::Value) {
        let caller_keypair = Keypair::generate();
        let caller_pubkey = caller_keypair.public_key().to_pubkey_string();
        let caller_address = "tcp://127.0.0.1:9";
        let stream = TcpStream::connect(addr).await.expect("connect");
        let mut reader = tokio::io::BufReader::new(stream);
        reader
            .get_mut()
            .write_all(b"{\"kind\":\"meerkat_pairing_hello\",\"version\":1}\n")
            .await
            .expect("write hello");
        let mut line = String::new();
        reader.read_line(&mut line).await.expect("read challenge");
        let challenge_msg: serde_json::Value = serde_json::from_str(&line).expect("challenge JSON");
        let challenge = challenge_msg["challenge"].as_str().expect("challenge str");
        let proof =
            comms_pairing_password_proof(password, challenge, &caller_pubkey, caller_address);
        let proof_msg = serde_json::json!({
            "kind": "meerkat_pairing_proof",
            "caller": {
                "name": "caller",
                "address": caller_address,
                "identity": {
                    "kind": "ed25519_public_key",
                    "public_key": caller_pubkey,
                }
            },
            "password_proof": proof,
        });
        let mut proof_line = serde_json::to_vec(&proof_msg).expect("proof encode");
        proof_line.push(b'\n');
        reader
            .get_mut()
            .write_all(&proof_line)
            .await
            .expect("write proof");
        line.clear();
        reader.read_line(&mut line).await.expect("read complete");
        let complete: serde_json::Value = serde_json::from_str(&line).expect("complete JSON");
        (challenge_msg, complete)
    }

    /// DEC-P2-3 regression pin: host pairing proves possession of the HOST
    /// secret (the challenge targets the HOST identity), returns the
    /// daemon-supplied descriptor verbatim, and writes NOTHING — the
    /// registered identity's trust view is untouched and the registry is
    /// never mutated. Type-level backstop: `HostPairingConfig` holds no
    /// router/trust-store/persistence handles at all.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn host_pairing_returns_descriptor_and_installs_no_trust() {
        let descriptor =
            r#"{"kind":"host","address":"tcp://127.0.0.1:4400","bootstrap_token":"tok-1"}"#;
        let (pairing, _tx, host_keypair, password) = pairing_fixture(descriptor);
        let sender_keypair = Keypair::generate();
        let member_a = member_trusting(&sender_keypair.public_key(), true);
        let (registry, owner) = registry_with_owner();
        register_member(&registry, &owner, &member_a);
        let trusted_before = member_a.trusted.read().clone();
        let handle = spawn_loopback_acceptor(
            registry.clone(),
            Some(pairing),
            HostAcceptorBounds::default(),
        )
        .await;

        let (challenge_msg, complete) = pairing_handshake(handle.local_addr(), &password).await;

        // Challenge targets the HOST identity at the advertised address.
        assert_eq!(
            challenge_msg["target"]["identity"]["public_key"],
            serde_json::Value::String(host_keypair.public_key().to_pubkey_string()),
        );
        assert_eq!(
            challenge_msg["target"]["address"],
            serde_json::Value::String(handle.advertised_address().to_string()),
        );

        assert_eq!(complete["kind"], "meerkat_pairing_complete");
        assert_eq!(
            complete["binding"],
            serde_json::from_str::<serde_json::Value>(descriptor).unwrap(),
            "the binding object must be the daemon-supplied descriptor verbatim"
        );
        assert_eq!(complete["comms_name"], "mob-host");

        // Zero trust writes: the member's trust view is unchanged.
        let trusted_after = member_a.trusted.read().clone();
        assert_eq!(
            trusted_before, trusted_after,
            "host pairing must not install trust"
        );
        assert_eq!(
            trusted_after.len(),
            1,
            "only the pre-existing sender entry remains"
        );
        // Registry unchanged: still exactly the one registered identity.
        assert!(registry.resolve(&member_a.keypair.public_key()).is_some());

        handle.shutdown().await;
    }

    /// DEC-P2-4: the descriptor watch slot serves the CURRENT value — after
    /// a re-mint pushes a new serialized descriptor, the next pairing
    /// returns the new one.
    #[tokio::test]
    async fn host_pairing_serves_reminted_descriptor_from_watch() {
        let first = r#"{"kind":"host","bootstrap_token":"tok-1"}"#;
        let second = r#"{"kind":"host","bootstrap_token":"tok-2"}"#;
        let (pairing, tx, _host_keypair, password) = pairing_fixture(first);
        let (registry, _owner) = registry_with_owner();
        let handle =
            spawn_loopback_acceptor(registry, Some(pairing), HostAcceptorBounds::default()).await;

        let (_, complete_one) = pairing_handshake(handle.local_addr(), &password).await;
        assert_eq!(complete_one["binding"]["bootstrap_token"], "tok-1");

        tx.send(second.to_string())
            .expect("descriptor re-mint push");

        let (_, complete_two) = pairing_handshake(handle.local_addr(), &password).await;
        assert_eq!(
            complete_two["binding"]["bootstrap_token"], "tok-2",
            "pairing must serve the re-minted descriptor"
        );

        handle.shutdown().await;
    }

    #[tokio::test]
    async fn host_pairing_wrong_password_is_refused() {
        let (pairing, _tx, _host_keypair, _password) =
            pairing_fixture(r#"{"kind":"host","bootstrap_token":"tok-1"}"#);
        let (registry, _owner) = registry_with_owner();
        let handle =
            spawn_loopback_acceptor(registry, Some(pairing), HostAcceptorBounds::default()).await;

        let caller_keypair = Keypair::generate();
        let caller_pubkey = caller_keypair.public_key().to_pubkey_string();
        let stream = TcpStream::connect(handle.local_addr())
            .await
            .expect("connect");
        let mut reader = tokio::io::BufReader::new(stream);
        reader
            .get_mut()
            .write_all(b"{\"kind\":\"meerkat_pairing_hello\",\"version\":1}\n")
            .await
            .expect("write hello");
        let mut line = String::new();
        reader.read_line(&mut line).await.expect("read challenge");
        let challenge_msg: serde_json::Value = serde_json::from_str(&line).expect("challenge JSON");
        let challenge = challenge_msg["challenge"].as_str().expect("challenge str");
        let proof = comms_pairing_password_proof(
            "the-wrong-password-entirely-0123456789012345",
            challenge,
            &caller_pubkey,
            "tcp://127.0.0.1:9",
        );
        let proof_msg = serde_json::json!({
            "kind": "meerkat_pairing_proof",
            "caller": {
                "name": "caller",
                "address": "tcp://127.0.0.1:9",
                "identity": { "kind": "ed25519_public_key", "public_key": caller_pubkey },
            },
            "password_proof": proof,
        });
        let mut proof_line = serde_json::to_vec(&proof_msg).expect("proof encode");
        proof_line.push(b'\n');
        reader
            .get_mut()
            .write_all(&proof_line)
            .await
            .expect("write proof");
        line.clear();
        let read = reader.read_line(&mut line).await.expect("read refusal");
        assert_eq!(
            read, 0,
            "wrong password proof must close with no pairing-complete"
        );

        handle.shutdown().await;
    }

    /// Pairing attempts beyond the per-source budget are refused BEFORE the
    /// challenge is issued.
    #[tokio::test]
    async fn host_pairing_rate_limit_refuses_before_challenge() {
        let (pairing, _tx, _host_keypair, _password) =
            pairing_fixture(r#"{"kind":"host","bootstrap_token":"tok-1"}"#);
        let (registry, _owner) = registry_with_owner();
        let bounds = HostAcceptorBounds {
            max_connections: 8,
            read_deadline: Duration::from_secs(10),
            pairing_rate: PairingRateLimit {
                max_attempts: 2,
                window: Duration::from_mins(1),
            },
        };
        let handle = spawn_loopback_acceptor(registry, Some(pairing), bounds).await;

        for attempt in 0..2 {
            let stream = TcpStream::connect(handle.local_addr())
                .await
                .expect("connect");
            let mut reader = tokio::io::BufReader::new(stream);
            reader
                .get_mut()
                .write_all(b"{\"kind\":\"meerkat_pairing_hello\",\"version\":1}\n")
                .await
                .expect("write hello");
            let mut line = String::new();
            let read = reader.read_line(&mut line).await.expect("read challenge");
            assert!(
                read > 0,
                "attempt {attempt} within budget must receive a challenge"
            );
            let challenge_msg: serde_json::Value =
                serde_json::from_str(&line).expect("challenge JSON");
            assert_eq!(challenge_msg["kind"], "meerkat_pairing_challenge");
        }

        // Third attempt from the same source: refused before the challenge.
        let stream = TcpStream::connect(handle.local_addr())
            .await
            .expect("connect");
        let mut reader = tokio::io::BufReader::new(stream);
        reader
            .get_mut()
            .write_all(b"{\"kind\":\"meerkat_pairing_hello\",\"version\":1}\n")
            .await
            .expect("write hello");
        let mut line = String::new();
        let read = tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line))
            .await
            .expect("refused attempt must close promptly");
        // A refusal closes the socket without a challenge. The close may
        // surface as EOF or, on platforms that RST a socket closed with
        // unread inbound data (macOS), as ConnectionReset — both are the
        // refused shape; a challenge line is the failure.
        match read {
            Ok(0) => {}
            Ok(n) => {
                panic!("over-budget pairing attempt must be refused, got {n}-byte reply: {line}")
            }
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
            Err(error) => panic!("unexpected read error shape: {error}"),
        }
        assert_eq!(handle.pairing_refused(), 1);

        handle.shutdown().await;
    }

    #[test]
    fn pairing_rate_limiter_zero_budget_refuses_everything() {
        let limiter = PairingRateLimiter::new(PairingRateLimit {
            max_attempts: 0,
            window: Duration::from_mins(1),
        });
        assert!(!limiter.try_admit("127.0.0.1".parse().unwrap()));
    }

    #[test]
    fn pairing_rate_limiter_is_per_source() {
        let limiter = PairingRateLimiter::new(PairingRateLimit {
            max_attempts: 1,
            window: Duration::from_mins(1),
        });
        let a: IpAddr = "127.0.0.1".parse().unwrap();
        let b: IpAddr = "127.0.0.2".parse().unwrap();
        assert!(limiter.try_admit(a));
        assert!(!limiter.try_admit(a), "source A exhausted its budget");
        assert!(limiter.try_admit(b), "source B has an independent budget");
    }
}
