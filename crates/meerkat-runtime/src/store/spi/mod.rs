//! Host store adapters: Core's realm state kept in a host's own database
//! through the host store SPI ([`meerkat_core::host_store`]).
//!
//! - [`SpiRealm`] is the one per-process handle of a realm: the fence and
//!   its lease, the per-scope journal state and the commit engine. Every
//!   adapter of the process commits through it.
//! - [`SpiRuntimeStore`] is the [`crate::store::RuntimeStore`] over the
//!   realm: it keeps the in-memory store's semantics
//!   ([`crate::store::InMemoryRuntimeStore`], WholeBlobV1) and writes every
//!   mutation through to the host as one batch before it answers.
//! - [`SpiSessionStore`] is the realm's session slot: reads of the committed
//!   documents and the catalog through the runtime store, writes refused.
//! - `chapter::large_documents`, built with the `test-support` feature, is a
//!   check a host runs against its own store: Core's adapter puts 20 MiB
//!   documents through a round commit and a re-base, and reads them back
//!   byte-exact from the host after each restart.
//!
//! # Layout
//!
//! Each runtime is one session scope ([`RUNTIME_FAMILY`]): its head pins
//! the facts a boot needs (the catalog entry, the machine lifecycle, the
//! delivery authority and the boot facts), and its rows carry everything
//! else as keyed entries (input states, receipts, the WholeBlob body and
//! its provisional tail, ...). Realm-wide maps are record scopes, one per
//! entry: continuation key bindings, direct member high waters, mob host
//! bindings and their revocations. Values larger than
//! [`realm::INLINE_VALUE_LIMIT`] live in chunk scopes, written before the
//! batch that references them. See [`codec`] for the durable formats.
//!
//! A runtime's two session documents (the committed one and its run's
//! candidate) are kept as the host declares
//! ([`meerkat_core::host_store::SessionDocumentLayout`]): whole, each one
//! value that every save writes again, or segmented, each a manifest that
//! names segments cut at points the document's content decides. A segment is
//! a row entry of the runtime's own scope under its digest, shared by every
//! document that names it, so a save appends the segments the scope does not
//! hold yet and the manifest, in the call's one batch. A load reads either
//! form whatever is declared, and puts a segmented document together only
//! after it checked every segment against its digest.
//!
//! A release without the segmented layout cannot read a session that holds
//! segments, and no turn saves an archived session, or the session of a
//! retired or destroyed member, again. A host that withdrew the declaration
//! therefore has [`SpiRuntimeStore::save_session_documents_whole`]: it saves
//! whole every document the realm still holds as segments, each session in
//! one batch that checkpoints the session's journal, and
//! [`SpiRuntimeStore::sessions_holding_segments`] lists the sessions that
//! still hold any. Nothing calls either at an open.
//!
//! # Boot and memory
//!
//! A boot lists every head once. The pinned entries of every runtime are
//! imported, so listings, the delivery authority listing and the controller
//! inventory see every runtime. A runtime's body is loaded at boot only
//! when recovery must act on it: it has nonterminal inputs or work its ops
//! lifecycle snapshot owes (an undelivered background operation completion,
//! a running detached job wait), pending terminal owners, a provisional
//! tail (an open run cursor), a current run in its lifecycle, or input rows
//! without a lifecycle. Archived runtimes are never loaded at boot. Every
//! other body loads on the first call that names the runtime and stays
//! resident until the runtime is archived.
//! Resident memory is therefore bounded by the bodies of the runtimes
//! opened since the process started and not archived since, plus every
//! runtime's pinned head entries, plus a view of the status of each runtime
//! that a read or a call has named since the process started (see "Reads
//! during a save"). The store's obligation scan asks
//! the same predicate as the boot and answers from memory, with no host
//! read.
//!
//! The boot reads the runtimes up to 16 at once (the head entries a runtime
//! keeps as chunks, and the bodies it loads at boot); one runtime's reads
//! stay in order. It installs nothing until every read succeeded, then each
//! runtime in key order, so a failed read fails the open with no runtime
//! installed.
//!
//! # Retention
//!
//! A row entry that changes is appended again, whole, so a scope's rows
//! hold superseded values until a journal checkpoint drops them (the host
//! store reference calls it a re-base; it is not the run re-base of a
//! WholeBlob run after a compaction): once the rows appended since the last
//! checkpoint pass four times the scope's live bytes or
//! [`realm::CHECKPOINT_MIN_BYTES`], whichever is larger, its next commit
//! writes the live image and drops every earlier row in one batch. Only a
//! loaded scope is checkpointed: a body that stays on the host keeps its
//! rows until its next commit. An adapter can ask for a checkpoint whatever
//! a scope's rows amount to (`ScopeState::checkpoint_at_next_commit`): the
//! call that saves segmented session documents whole does, so that no row
//! that carried a segment stays on the host.
//!
//! # Reads during a save
//!
//! A save changes memory first and holds its runtime's scope until its
//! batch settled, so memory is provisional meanwhile and a reader must not
//! be told it. For the store reads a read of one session makes, the runtime
//! adapter therefore keeps a committed view per runtime: the answers memory
//! gave for those reads when the adapter last held the scope with no change
//! of memory in flight. The reads answer from it without the store's gate
//! and without the scope, so they wait for no save.
//!
//! A view has two parts. The session's status (its catalog entry, its
//! lifecycle record and what the record observes) is what memory holds of
//! every runtime, loaded or not: every view has it. The answers that need
//! the runtime's body (the two authorities, the resume observation, the
//! committed document) are in a view only once the body is in memory; a view
//! published while the body is on the host has no such part, and a read of
//! the body does not answer from it.
//!
//! A runtime has no view until something asks about it: the open builds
//! none. A read that finds no view takes the runtime's scope when it is
//! free, by a try that joins no queue and takes no share of the gate,
//! publishes what memory holds of the runtime and answers from that; the
//! host is asked nothing. The id a read names gets a view whether or not it
//! names a runtime: for an id that names none, the view holds what the
//! status reads answer while there is none.
//!
//! A call publishes the status of a runtime as soon as it has taken its
//! scope, before it waits for anything else (another scope, the host),
//! publishes the full view once it has loaded the body and before it
//! changes anything, and publishes the view again once its batch landed,
//! before it lets the scope go. A read the view cannot answer waits for the
//! scope while it listens for the next published view. A read that found
//! the scope just taken answers at that call's publish, and only memory's
//! own reads come before it. A read of a body that is being loaded answers
//! when the load ends, not when the save that loaded it has settled.
//!
//! So a read of a runtime's status never waits for a call that has the
//! runtime's scope, on one condition that every function taking a scope has
//! to keep: it publishes the status of a runtime it takes before it waits
//! for anything, or it holds the scope for no wait at all. A row of the
//! adapter's tests names the functions that take a scope, and fails when
//! another one does.
//!
//! A recovery of a runtime's scope keeps the condition in a third way. It
//! holds the scope across its reads of the host, and the scope refuses
//! every call for all of that time, so a read of the runtime answers that
//! refusal at once and does not wait. Once its last step has made the scope
//! usable again, the recovery publishes the runtime's view before it asks
//! the host for anything else: a read that falls between the two waits for
//! memory's reads of that publish and for nothing of the host.
//!
//! Any call that needs a runtime's poisoned scope starts such a recovery
//! once the scope's writer holds its fence again: a call that takes the
//! scope recovers it at the take, a read across the runtimes recovers the
//! scopes that refuse it before it takes the gate, and a read of a
//! runtime's committed state recovers the scope when a share of the gate
//! and the scope are both free at once. That read joins no queue: when
//! either is taken it answers the scope's refusal as before, so one read
//! waits for the host's answers to a recovery, the one that started it.
//! While it does, it holds its share of the gate, so a read across the
//! runtimes waits for that recovery as it waits behind any call that holds
//! a share across a call to the host. A
//! handle stamped with a writer generation of the runtime recovers nothing
//! by a call of its own; its holder opens a generation again.
//!
//! The view is the committed state because the realm, which owns the slot,
//! takes it out wherever a scope's committed state changes or stops being
//! known: at every adopted batch (a delete included), at every poison and
//! at a quarantine; the adapter takes it out before a body leaves memory. A
//! realm that loses its fence takes every view out, and publishes none
//! after that. A view is published only for a usable scope, a realm that
//! lost its fence refuses before the view is asked, and a runtime without a
//! view is read under its scope's lock. So a path that changes a scope and
//! publishes nothing leaves the runtime without a view, never with a stale
//! one. A scope that refuses its calls has no view: a read of it answers the
//! scope's refusal, under the scope's lock when the scope is free and from
//! the realm's record of the scope when a call has it. A read that is
//! waiting when the scope, or the realm, starts to refuse is woken and
//! answers that refusal. The view holds no copy of the session's document:
//! it shares the allocation memory holds.
//!
//! A step that changes what memory or the host holds for a runtime scope
//! must run under that scope's lock; where the scope can be usable at that
//! moment it takes the view out first (`SpiRealm::withdraw_committed_view`),
//! and where it leaves the scope usable it publishes the view again before
//! it lets the scope go.
//!
//! # Limits of this adapter
//!
//! - OAuth login flow snapshots are process-local: the three snapshot
//!   methods of [`crate::store::RuntimeStore`] are synchronous and the SPI
//!   is not, so an interactive login in progress does not survive a
//!   restart (the user starts it again). Completed credentials are kept by
//!   the credential stores and are not affected.
//! - Temporary councils are process-local too: they have no host store
//!   adapter, and the default council store declares itself process-bound,
//!   so a council that requires durable custody is refused and a
//!   process-bound one does not survive a restart.
//! - With whole session documents (the default), the candidate document is
//!   written whole at every per-round commit, so the bytes a run writes grow
//!   with the square of its rounds. Its chunks are replaced, not
//!   accumulated. With segmented documents a save writes what it changed,
//!   and the cost moves to the journal: superseded segments stay in the
//!   scope's rows until its next checkpoint, which writes every live segment
//!   again, so a load can read several times the document.
//! - A call that names a runtime waits for that runtime's scope, and a save
//!   holds the scope until its batch settled, whatever the layout. The reads
//!   of one session's committed state do not wait for it (see "Reads during a
//!   save"). A read that answers for every runtime still waits for the
//!   saves in flight, and so does a read with an argument of its own (one
//!   input's state, one receipt). With segmented documents a save is one
//!   small batch.

#![cfg(not(target_arch = "wasm32"))]

#[cfg(any(test, feature = "test-support"))]
pub mod chapter;
pub mod codec;
pub(crate) mod handoff;
pub mod realm;
mod runtime;
mod segments;
mod session;
#[cfg(test)]
pub(crate) mod test_host;
#[cfg(test)]
mod tests;
pub mod writer_fence;

use std::time::Duration;

use meerkat_core::host_store::{FenceToken, HostStoreError};

pub use realm::{
    ArmedScopes, PoisonedScope, QuarantinedScope, ScopeCell, ScopeDelta, ScopeFamily, ScopeGuard,
    ScopeId, ScopeState, SpiRealm, SpiRealmConfig,
};
pub use runtime::{
    RUNTIME_FAMILY, SegmentedSessions, SessionDocumentsRefusal, SpiRuntimeStore,
    WholeDocumentsReport,
};
pub use session::SpiSessionStore;

use super::{RefusedScope, RuntimeStoreError};

/// Why a host store adapter refused or failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SpiError {
    /// The realm lost its fence: every call refuses until it is reopened.
    #[error("host store realm is poisoned: {0}")]
    RealmPoisoned(String),
    /// A batch touching this scope failed after memory changed: the scope
    /// refuses every call until it is recovered or the realm is reopened.
    #[error("host store scope {scope} is poisoned: {cause}")]
    ScopePoisoned { scope: String, cause: String },
    /// The call came through a handle stamped with an earlier writer
    /// generation of this scope: the scope's generation advanced since, and
    /// the handle refuses every call that names the scope from then on.
    #[error(
        "host store scope {scope} is written by a later writer generation: this handle holds \
         generation {held} and the scope is at {current}"
    )]
    StaleGeneration {
        scope: String,
        held: u64,
        current: u64,
    },
    /// The store reports a conflict for this scope (two batches hold one of
    /// its versions): the realm quarantined it, and it refuses every call
    /// until it is repaired in the store and the realm is reopened. `cause`
    /// names each conflicted incarnation, its version and the repair.
    #[error("host store scope {scope} is quarantined: {cause}")]
    ScopeQuarantined { scope: String, cause: String },
    /// A read across the scopes of some families met poisoned ones: it
    /// refuses until they are recovered or the realm is reopened. Names each
    /// with its cause.
    #[error("{}", PoisonedScopesDisplay(scopes))]
    ScopesPoisoned { scopes: Vec<PoisonedScope> },
    /// A read across the scopes of some families met quarantined ones, and
    /// maybe poisoned ones: it refuses until they are repaired in the store
    /// and the realm is reopened. Names each with its cause.
    #[error("{}", QuarantinedScopesDisplay(quarantined, poisoned))]
    ScopesQuarantined {
        quarantined: Vec<QuarantinedScope>,
        poisoned: Vec<PoisonedScope>,
    },
    /// An exclusive acquire met a live holder.
    #[error("host store fence is held by token {holder} for {remaining:?} more")]
    Held {
        holder: FenceToken,
        remaining: Duration,
    },
    /// The local lease is not live and a renew could not restore it; the
    /// call changed nothing.
    #[error("host store lease is not live: {0}")]
    LeaseLapsed(String),
    /// A commit stopped settling its batch when the self-fence window of the
    /// fence token the batch carries closed: Core sends no batch past that
    /// window, since the token's lease at the store may have ended by then.
    /// The batch was sent `attempts` times, `last` answering the last of them
    /// (`None`: it was never sent, and did not land); a batch that was sent
    /// may or may not have landed. The
    /// scopes it touched are poisoned like those of any batch whose outcome
    /// stays unknown; the realm keeps its fence.
    #[error(
        "host store batch is unsettled: the self-fence window of fence token {token} closed \
         (attempts sent: {attempts}{})",
        LastAnswer(.last.as_ref())
    )]
    UnsettledAtFenceWindow {
        token: FenceToken,
        attempts: u32,
        last: Option<HostStoreError>,
    },
    /// A commit stopped settling its batch when its retry budget ran out,
    /// the self-fence window of its fence token open throughout: every
    /// attempt answered unknown or unavailable and no head read showed the
    /// batch. The batch was sent `attempts` times, `last` answering the last
    /// of them, so it may or may not have landed. The scopes it touched are
    /// poisoned like those of any batch whose outcome stays unknown; the
    /// realm keeps its fence.
    #[error(
        "host store batch is unsettled: its retry budget ran out (attempts sent: {attempts}; \
         last answer: {last})"
    )]
    UnsettledPastRetryBudget { attempts: u32, last: HostStoreError },
    /// The host store failed.
    #[error("host store: {0}")]
    Host(#[from] HostStoreError),
    /// One call's change does not fit one batch: its heads and rows
    /// exceed the byte budget even with every large row set spilled to a
    /// chunk. The scopes it touched are poisoned like any failed batch's.
    #[error(
        "host store batch too large: {head_bytes} head bytes and {row_bytes} row bytes exceed the {budget} byte budget"
    )]
    TooLarge {
        head_bytes: usize,
        row_bytes: usize,
        budget: usize,
    },
    /// Host data does not decode or is inconsistent.
    #[error("host store data is invalid: {0}")]
    Corrupt(String),
    /// The adapter was used against its rules (a bug).
    #[error("host store adapter misuse: {0}")]
    Misuse(String),
}

impl SpiError {
    /// The error a mutating store call answers. A poisoned realm or scope
    /// answers its typed refusal ([`RuntimeStoreError::RealmRefused`] or
    /// [`RuntimeStoreError::ScopeRefused`]), and a batch left unsettled
    /// answers its typed stop: [`RuntimeStoreError::UnsettledAtFenceWindow`]
    /// when its fence window closed, [`RuntimeStoreError::UnsettledPastRetryBudget`]
    /// when its retry budget ran out.
    #[must_use]
    pub fn into_write(self) -> RuntimeStoreError {
        match self.into_typed() {
            Ok(typed) => typed,
            Err(other) => RuntimeStoreError::WriteFailed(other.to_string()),
        }
    }

    /// The error a reading store call answers. A poisoned realm or scope
    /// answers its typed refusal ([`RuntimeStoreError::RealmRefused`] or
    /// [`RuntimeStoreError::ScopeRefused`]), a host store that could not
    /// serve now reads as [`RuntimeStoreError::Unavailable`], and
    /// data that does not decode or fails the host's own integrity check as
    /// [`RuntimeStoreError::Corrupt`], so a reader can tell a refusal that
    /// lasts until the realm reopens or its scope is recovered, and an
    /// outage a later read may get past, from state that needs a repair. A
    /// read that changed memory commits
    /// like a write, and a batch it left unsettled answers its typed stop, as
    /// a write's does ([`Self::into_write`]).
    #[must_use]
    pub fn into_read(self) -> RuntimeStoreError {
        match self.into_typed() {
            Ok(typed) => typed,
            Err(error @ Self::Host(HostStoreError::Unavailable(_))) => {
                RuntimeStoreError::Unavailable(error.to_string())
            }
            Err(error @ (Self::Corrupt(_) | Self::Host(HostStoreError::Corrupt(_)))) => {
                RuntimeStoreError::Corrupt(error.to_string())
            }
            Err(other) => RuntimeStoreError::ReadFailed(other.to_string()),
        }
    }

    /// The typed error a read and a write both answer: the refusal of a
    /// poisoned realm or of a poisoned or quarantined scope
    /// ([`Self::into_refusal`]), or a batch left unsettled
    /// when its fence window closed or its retry budget ran out. Any other
    /// error comes back unchanged.
    fn into_typed(self) -> Result<RuntimeStoreError, Self> {
        match self.into_refusal() {
            Ok(refusal) => Ok(refusal),
            Err(error @ Self::UnsettledAtFenceWindow { .. }) => {
                Ok(RuntimeStoreError::UnsettledAtFenceWindow {
                    cause: error.to_string(),
                })
            }
            Err(error @ Self::UnsettledPastRetryBudget { .. }) => {
                Ok(RuntimeStoreError::UnsettledPastRetryBudget {
                    cause: error.to_string(),
                })
            }
            Err(other) => Err(other),
        }
    }

    /// The typed refusal a poisoned realm answers until it is reopened, a
    /// poisoned scope until it is recovered or the realm is reopened, and a
    /// quarantined scope until it is repaired in the
    /// store and the realm is reopened: [`RuntimeStoreError::RealmRefused`]
    /// for a realm that lost its fence, [`RuntimeStoreError::ScopeRefused`]
    /// naming each poisoned or quarantined scope the call needs. A call
    /// through a handle of an earlier writer generation answers
    /// [`RuntimeStoreError::ScopeRefused`] too, naming the scope and the two
    /// generations. Any other error comes back unchanged.
    fn into_refusal(self) -> Result<RuntimeStoreError, Self> {
        match self {
            Self::RealmPoisoned(cause) => Ok(RuntimeStoreError::RealmRefused { cause }),
            Self::ScopePoisoned { scope, cause } => Ok(RuntimeStoreError::ScopeRefused {
                scopes: vec![RefusedScope::new(scope, cause)],
            }),
            Self::StaleGeneration {
                scope,
                held,
                current,
            } => Ok(RuntimeStoreError::ScopeRefused {
                scopes: vec![RefusedScope::of_stale_handle(
                    scope,
                    format!("the handle holds generation {held} and the scope is at {current}"),
                )],
            }),
            Self::ScopeQuarantined { scope, cause } => Ok(RuntimeStoreError::ScopeRefused {
                scopes: vec![RefusedScope::of_quarantined(scope, cause)],
            }),
            Self::ScopesPoisoned { scopes } => Ok(RuntimeStoreError::ScopeRefused {
                scopes: scopes
                    .into_iter()
                    .map(|poisoned| RefusedScope::new(poisoned.id.to_string(), poisoned.cause))
                    .collect(),
            }),
            Self::ScopesQuarantined {
                quarantined,
                poisoned,
            } => {
                Ok(RuntimeStoreError::ScopeRefused {
                    scopes: quarantined
                        .into_iter()
                        .map(|quarantined| {
                            RefusedScope::of_quarantined(quarantined.scope, quarantined.cause)
                        })
                        .chain(poisoned.into_iter().map(|poisoned| {
                            RefusedScope::new(poisoned.id.to_string(), poisoned.cause)
                        }))
                        .collect(),
                })
            }
            other => Err(other),
        }
    }
}

/// The last answer of a [`SpiError::UnsettledAtFenceWindow`] batch, when it
/// was sent.
struct LastAnswer<'a>(Option<&'a HostStoreError>);

impl std::fmt::Display for LastAnswer<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(last) => write!(f, "; last answer: {last}"),
            None => Ok(()),
        }
    }
}

/// The scopes of a [`SpiError::ScopesQuarantined`], each with its cause.
struct QuarantinedScopesDisplay<'a>(&'a [QuarantinedScope], &'a [PoisonedScope]);

impl std::fmt::Display for QuarantinedScopesDisplay<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "host store scopes refuse until the quarantined ones are repaired in the store and \
             the realm is reopened (",
        )?;
        let quarantined = self
            .0
            .iter()
            .map(|scope| (scope.scope.clone(), "quarantined", scope.cause.as_str()));
        let poisoned = self
            .1
            .iter()
            .map(|scope| (scope.id.to_string(), "poisoned", scope.cause.as_str()));
        for (index, (scope, state, cause)) in quarantined.chain(poisoned).enumerate() {
            if index > 0 {
                f.write_str("; ")?;
            }
            write!(f, "{scope} is {state}: {cause}")?;
        }
        f.write_str(")")
    }
}

/// The scopes of a [`SpiError::ScopesPoisoned`], each with its cause.
struct PoisonedScopesDisplay<'a>(&'a [PoisonedScope]);

impl std::fmt::Display for PoisonedScopesDisplay<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            [] => f.write_str("a host store scope is poisoned"),
            [only] => write!(
                f,
                "host store scope {} is poisoned: {}",
                only.id, only.cause
            ),
            several => {
                f.write_str("host store scopes ")?;
                for (index, scope) in several.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{}", scope.id)?;
                }
                f.write_str(" are poisoned (")?;
                for (index, scope) in several.iter().enumerate() {
                    if index > 0 {
                        f.write_str("; ")?;
                    }
                    write!(f, "{}: {}", scope.id, scope.cause)?;
                }
                f.write_str(")")
            }
        }
    }
}
