//! RuntimeStore — atomic persistence for runtime state.
//!
//! Machine-owned runtime commands durably persist [`RunBoundaryReceipt`] values
//! atomically with their session and input-state effects.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

mod execution_custody;
#[cfg(any(test, feature = "test-support"))]
pub(crate) use execution_custody::final_drop_holds::hold as execution_custody_final_drop_hold;
pub use execution_custody::{
    RuntimeStoreExecutionClaim, RuntimeStoreExecutionCustody, RuntimeStoreExecutionCustodyError,
};

#[cfg(all(test, feature = "sqlite-store", not(target_arch = "wasm32")))]
mod instruction_envelope_tests;
pub mod memory;
pub(crate) mod recovery_obligation;
pub(crate) mod release_thread;
pub mod spi;
#[cfg(feature = "sqlite-store")]
pub mod sqlite;
#[cfg(any(test, feature = "test-support"))]
mod test_faults;
pub mod whole_blob_repair;
mod whole_blob_rewrite;

#[cfg(any(test, feature = "test-support"))]
pub use test_faults::InputPersistAckLossFault;

pub use meerkat_core::{HeadCanonicalProvisionalTailAuthority, WholeBlobProvisionalTailAuthority};
pub use whole_blob_rewrite::{
    PreparedWholeBlobRewriteBoundary, PreparedWholeBlobRewriteStoreParts,
    PreparedWholeBlobRunRebase, PreparedWholeBlobRunRebaseStoreParts,
    VerifiedCommittedWholeBlobPayload,
};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
use meerkat_core::lifecycle::{InputId, RunBoundaryReceipt, RunId};
use sha2::{Digest, Sha256};

use crate::identifiers::{IdempotencyKey, LogicalRuntimeId};
use crate::input_state::{InputStatePersistenceRecord, StoredInputState};
use crate::runtime_state::RuntimeState;

const LEGACY_MACHINE_LIFECYCLE_STORE_RECORD_VERSION: u16 = 1;
const SUPERVISOR_MACHINE_LIFECYCLE_STORE_RECORD_VERSION: u16 = 2;
const UNREGISTER_MACHINE_LIFECYCLE_STORE_RECORD_VERSION: u16 = 3;
const RUN_MACHINE_LIFECYCLE_STORE_RECORD_VERSION: u16 = 4;
pub(crate) const MACHINE_LIFECYCLE_STORE_RECORD_VERSION: u16 = 5;
/// A record whose unregister progress keeps inputs for the next start: a
/// requeue, or the keep of a materialization rollback. Only such records
/// carry it, so a host that never keeps inputs writes version 5 byte for
/// byte, and an older reader refuses such a record as an unsupported
/// version instead of stopping its kept inputs.
pub(crate) const REQUEUE_MACHINE_LIFECYCLE_STORE_RECORD_VERSION: u16 = 6;
/// A record that carries a placement witness: the version 6 shape plus the
/// complete runtime placement a predecessor settlement keeps in the row
/// between its internal registration and its sweep commit. Only such
/// records carry it, so every other record stays version 5 or 6 byte for
/// byte, and an older reader refuses such a record as an unsupported version
/// and writes nothing.
pub(crate) const PLACEMENT_WITNESS_MACHINE_LIFECYCLE_STORE_RECORD_VERSION: u16 = 7;

/// Maximum number of exact input-state rows admitted by one compare-and-swap
/// boundary. Directed-terminal outbox batches share the same 256-row bound as
/// their publication seam.
pub const MAX_INPUT_STATE_BATCH_CAS: usize = 256;

/// Maximum number of canonical pending-terminal owner ids returned by one
/// discovery page.
pub const MAX_PENDING_TERMINAL_OWNER_PAGE: usize = 256;

pub(crate) fn input_state_is_pending_terminal_owner(
    state: &crate::input_state::InputState,
) -> bool {
    let owns_pending_completion = state
        .terminal_completion
        .as_ref()
        .is_some_and(|completion| {
            completion.owner_input_id == state.input_id
                && matches!(
                    &completion.phase,
                    crate::input_state::InputTerminalCompletionPhase::Pending
                )
        });
    let owns_unpublished_interaction =
        state
            .interaction_terminal_outbox
            .as_ref()
            .is_some_and(|outbox| {
                outbox.candidate_owner_input_id == state.input_id
                    && !matches!(
                        &outbox.phase,
                        crate::input_state::InteractionTerminalOutboxPhase::Published { .. }
                    )
            });
    owns_pending_completion || owns_unpublished_interaction
}

pub(crate) fn input_state_is_recovery_nonterminal(state: &StoredInputState) -> bool {
    !matches!(
        state.seed.phase,
        crate::input_state::InputLifecycleState::Consumed
            | crate::input_state::InputLifecycleState::Superseded
            | crate::input_state::InputLifecycleState::Coalesced
            | crate::input_state::InputLifecycleState::Abandoned
    )
}

/// Whether an input row has enough durable terminal evidence to retire its
/// original ingress payload.
///
/// The payload is crash-redelivery and durable-tail-attribution material, not
/// terminal history. Keep it until the generated lifecycle is terminal and
/// every row-local completion/publication saga is closed. Callers must apply
/// the resulting omission in the same transaction that commits the closing
/// evidence (or in a later exact-CAS compaction); serialize-time projection
/// alone would leave the live shell and durable row divergent.
pub(crate) fn input_state_payload_is_retirable(state: &StoredInputState) -> bool {
    let lifecycle_terminal = matches!(
        state.seed.phase,
        crate::input_state::InputLifecycleState::Consumed
            | crate::input_state::InputLifecycleState::Superseded
            | crate::input_state::InputLifecycleState::Coalesced
            | crate::input_state::InputLifecycleState::Abandoned
    ) && state.seed.terminal_outcome.is_some();
    let completion_closed = state
        .state
        .terminal_completion
        .as_ref()
        .is_none_or(|completion| {
            matches!(
                completion.phase,
                crate::input_state::InputTerminalCompletionPhase::Finalized { .. }
            )
        });
    let publication_closed =
        state
            .state
            .interaction_terminal_outbox
            .as_ref()
            .is_none_or(|outbox| {
                matches!(
                    outbox.phase,
                    crate::input_state::InteractionTerminalOutboxPhase::Published { .. }
                )
            });
    // A directed input's payload is itself the only pre-outbox carrier of
    // the Interaction identity. A terminal row without an outbox therefore
    // has an unmaterialized publication obligation and must retain content.
    // Malformed payloads also fail closed here; their validation error must
    // remain observable rather than being erased as if they were ordinary
    // terminal inputs.
    let has_unmaterialized_directed_terminal =
        state.state.persisted_input.as_ref().is_some_and(|input| {
            crate::input::validated_directed_interaction_id(input)
                .map(|interaction_id| {
                    interaction_id.is_some() && state.state.interaction_terminal_outbox.is_none()
                })
                .unwrap_or(true)
        });
    let has_compact_directed_attribution = state
        .state
        .interaction_terminal_outbox
        .as_ref()
        .is_none_or(|_| {
            state
                .state
                .directed_run_started_attribution
                .as_ref()
                .is_some_and(|attribution| !attribution.content_digest().is_empty())
        });
    lifecycle_terminal
        && completion_closed
        && publication_closed
        && !has_unmaterialized_directed_terminal
        && has_compact_directed_attribution
}

#[cfg(test)]
mod terminal_payload_retirement_tests {
    use super::*;
    use crate::input::{Input, PromptInput};
    use crate::input_state::{InputLifecycleState, InputTerminalOutcome, StoredInputState};

    fn prompt_payload() -> Input {
        Input::Prompt(PromptInput::new("large durable prompt", None))
    }

    fn with_terminal_seed(mut stored: StoredInputState) -> StoredInputState {
        stored.seed.phase = InputLifecycleState::Consumed;
        stored.seed.terminal_outcome = Some(InputTerminalOutcome::Consumed);
        stored.seed.recovery_lane = None;
        stored
    }

    #[test]
    fn payload_retirement_requires_terminal_lifecycle_and_closed_obligations() {
        let input_id = InputId::new();
        let mut accepted = StoredInputState::new_accepted(input_id.clone());
        accepted.state.persisted_input = Some(prompt_payload());
        assert!(!input_state_payload_is_retirable(&accepted));

        let mut staged = accepted.clone();
        staged.seed.phase = InputLifecycleState::Staged;
        assert!(!input_state_payload_is_retirable(&staged));

        let terminal = with_terminal_seed(accepted);
        assert!(input_state_payload_is_retirable(&terminal));

        let (mut pending, _) = pending_terminal_owner_fixture(input_id.clone(), false);
        pending.state.persisted_input = Some(prompt_payload());
        pending = with_terminal_seed(pending);
        assert!(!input_state_payload_is_retirable(&pending));

        let (mut published, _) = pending_terminal_owner_fixture(input_id, true);
        published.state.persisted_input = Some(prompt_payload());
        published = with_terminal_seed(published);
        assert!(input_state_payload_is_retirable(&published));
    }

    #[test]
    fn retired_terminal_wire_image_omits_only_the_payload() {
        let mut terminal = StoredInputState::new_accepted(InputId::new());
        terminal.state.persisted_input = Some(prompt_payload());
        terminal = with_terminal_seed(terminal);
        let before_seed = terminal.seed.clone();

        assert!(input_state_payload_is_retirable(&terminal));
        terminal.state.persisted_input = None;
        let encoded = serde_json::to_value(&terminal).unwrap();
        let decoded: StoredInputState = serde_json::from_value(encoded.clone()).unwrap();

        assert!(encoded.get("persisted_input").is_none());
        assert_eq!(decoded.seed, before_seed);
        assert_eq!(decoded.seed.phase, InputLifecycleState::Consumed);
        assert_eq!(
            decoded.seed.terminal_outcome,
            Some(InputTerminalOutcome::Consumed)
        );
    }
}

pub(crate) fn validate_pending_terminal_owner_page(
    after: Option<&InputId>,
    limit: usize,
    owner_input_ids: &[InputId],
) -> Result<(), RuntimeStoreError> {
    if limit == 0 || limit > MAX_PENDING_TERMINAL_OWNER_PAGE {
        return Err(RuntimeStoreError::InvalidInputStateBatchCas {
            reason: format!(
                "pending-terminal owner page limit {limit} is outside 1..={MAX_PENDING_TERMINAL_OWNER_PAGE}"
            ),
        });
    }
    if owner_input_ids.len() > limit {
        return Err(RuntimeStoreError::ReadFailed(format!(
            "pending-terminal owner page returned {} ids for limit {limit}",
            owner_input_ids.len()
        )));
    }
    if owner_input_ids
        .windows(2)
        .any(|window| window[0].0 >= window[1].0)
    {
        return Err(RuntimeStoreError::ReadFailed(
            "pending-terminal owner page is not strictly ordered".to_string(),
        ));
    }
    if let (Some(after), Some(first)) = (after, owner_input_ids.first())
        && first.0 <= after.0
    {
        return Err(RuntimeStoreError::ReadFailed(
            "pending-terminal owner page did not advance its stable cursor".to_string(),
        ));
    }
    Ok(())
}

/// Result of an exact input-state batch compare-and-swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputStateBatchCasOutcome {
    /// Every expected durable row matched and every replacement committed, or
    /// every durable row was already byte-identical to its replacement from an
    /// earlier invocation whose acknowledgement was lost.
    Swapped,
    /// At least one expected row was missing or no longer byte-identical; no
    /// replacement was written.
    Stale,
}

/// Backend realization profile for logical exact-batch input-state CAS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputStateBatchCasImplementationProfile {
    /// The store does not provide the exact atomic batch contract.
    Unsupported,
    /// Per-row comparison and the complete replacement set commit in one
    /// durable multi-writer transaction.
    MultiWriter,
    /// A whole-batch backend write is safe only while every write validates a
    /// durable exclusive-writer fence epoch.
    ///
    /// A process-local mutex alone never satisfies this profile. The epoch
    /// token must be conditionally checked by the backing store, the complete
    /// batch must persist in one conditional write, and publication must wait
    /// for that durable success. A crash leaves the receipt Pending for cold
    /// deterministic retry.
    ExclusiveWriterFenced,
}

/// Result of an exact input-state batch compare-and-swap performed under an
/// external authority fence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FencedInputStateBatchCasOutcome {
    /// The target rows matched and the replacements committed, or were already
    /// byte-identical, while the external authority was current.
    Swapped,
    /// At least one target row no longer matched. The external fence was not
    /// consulted and no replacement was written.
    Stale,
    /// The external authority was superseded. No replacement was written.
    FenceConflict { reason: String },
    /// The external authority could not be checked temporarily. No replacement
    /// was written.
    FenceBackoff { reason: String },
}

#[derive(Debug)]
struct PreparedInputStateBatchCasRow {
    input_id: InputId,
    expected_json: Vec<u8>,
    replacement: StoredInputState,
    // SQLite writes the already-validated bytes; the in-memory implementation
    // stores the typed replacement directly.
    #[cfg_attr(not(feature = "sqlite-store"), allow(dead_code))]
    replacement_json: Vec<u8>,
}

fn prepare_input_state_batch_cas(
    expected: &[StoredInputState],
    replacements: &[InputStatePersistenceRecord],
) -> Result<Vec<PreparedInputStateBatchCasRow>, RuntimeStoreError> {
    if expected.len() != replacements.len() {
        return Err(RuntimeStoreError::InvalidInputStateBatchCas {
            reason: format!(
                "expected row count {} does not match replacement row count {}",
                expected.len(),
                replacements.len()
            ),
        });
    }
    if expected.len() > MAX_INPUT_STATE_BATCH_CAS {
        return Err(RuntimeStoreError::InvalidInputStateBatchCas {
            reason: format!(
                "batch contains {} rows, exceeding the maximum of {MAX_INPUT_STATE_BATCH_CAS}",
                expected.len()
            ),
        });
    }

    let mut expected_ids = HashSet::with_capacity(expected.len());
    for row in expected {
        if !expected_ids.insert(row.state.input_id.clone()) {
            return Err(RuntimeStoreError::InvalidInputStateBatchCas {
                reason: format!("expected batch repeats input {}", row.state.input_id),
            });
        }
    }

    let mut replacement_by_id = HashMap::with_capacity(replacements.len());
    for record in replacements {
        let replacement = record.clone_stored();
        let input_id = replacement.state.input_id.clone();
        let replacement_json = serde_json::to_vec(&replacement)
            .map_err(|error| RuntimeStoreError::WriteFailed(error.to_string()))?;
        if replacement_by_id
            .insert(input_id.clone(), (replacement, replacement_json))
            .is_some()
        {
            return Err(RuntimeStoreError::InvalidInputStateBatchCas {
                reason: format!("replacement batch repeats input {input_id}"),
            });
        }
    }

    let mut prepared = Vec::with_capacity(expected.len());
    for expected_row in expected {
        let input_id = expected_row.state.input_id.clone();
        let Some((replacement, replacement_json)) = replacement_by_id.remove(&input_id) else {
            return Err(RuntimeStoreError::InvalidInputStateBatchCas {
                reason: format!("replacement batch does not contain expected input {input_id}"),
            });
        };
        let expected_json = serde_json::to_vec(expected_row)
            .map_err(|error| RuntimeStoreError::WriteFailed(error.to_string()))?;
        prepared.push(PreparedInputStateBatchCasRow {
            input_id,
            expected_json,
            replacement,
            replacement_json,
        });
    }
    if let Some(extra) = replacement_by_id.keys().next() {
        return Err(RuntimeStoreError::InvalidInputStateBatchCas {
            reason: format!("replacement batch contains unexpected input {extra}"),
        });
    }
    Ok(prepared)
}

pub(crate) fn validate_input_state_batch_read_ids(
    input_ids: &[InputId],
) -> Result<(), RuntimeStoreError> {
    if input_ids.len() > MAX_INPUT_STATE_BATCH_CAS {
        return Err(RuntimeStoreError::InvalidInputStateBatchCas {
            reason: format!(
                "batch read contains {} rows, exceeding the maximum of {MAX_INPUT_STATE_BATCH_CAS}",
                input_ids.len()
            ),
        });
    }
    let mut unique = HashSet::with_capacity(input_ids.len());
    for input_id in input_ids {
        if !unique.insert(input_id.clone()) {
            return Err(RuntimeStoreError::InvalidInputStateBatchCas {
                reason: format!("batch read repeats input {input_id}"),
            });
        }
    }
    Ok(())
}

/// Durable representation selected for runtime-owned session authority.
///
/// The profile is explicit because the physical commit is materially
/// different: a whole-blob store owns one lazy body encoding plus its exact
/// row authority, while a head-canonical store owns delta rows and the small
/// head inside the runtime transaction itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RuntimeSessionPersistenceProfile {
    /// RuntimeStore retains an authoritative serialized Session document.
    WholeBlobV1,
    /// RuntimeStore atomically commits canonical strand rows and a small head.
    HeadCanonicalV1,
}

/// Small RuntimeStore-owned catalog projection for session listing and
/// lifecycle discovery.
///
/// This is intentionally incapable of carrying transcript, graph, component,
/// or serialized Session body data. WholeBlob and HeadCanonical stores update
/// it in the same atomic commit as their physical session authority.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RuntimeSessionCatalogEntry {
    session_id: meerkat_core::types::SessionId,
    persistence_profile: RuntimeSessionPersistenceProfile,
    created_at: meerkat_core::time_compat::SystemTime,
    updated_at: meerkat_core::time_compat::SystemTime,
    message_count: usize,
    total_tokens: u64,
    labels: BTreeMap<String, String>,
    lifecycle_terminal: Option<meerkat_core::SessionLifecycleTerminal>,
    runtime_state: Option<RuntimeState>,
}

impl RuntimeSessionCatalogEntry {
    const SESSION_LABELS_KEY: &'static str = "session_labels";

    /// Derive a validated, body-free catalog projection from a typed Session.
    ///
    /// This value is listing metadata only. It does not certify the Session,
    /// issue store authority, authorize adoption, or prove that any physical
    /// row is current. A custom [`RuntimeStore`] must commit the returned entry
    /// atomically with the physical body and its own store-issued authority.
    ///
    /// Malformed catalog-owned metadata is rejected rather than omitted.
    pub fn from_session(
        session: &meerkat_core::Session,
        persistence_profile: RuntimeSessionPersistenceProfile,
        runtime_state: Option<RuntimeState>,
    ) -> Result<Self, RuntimeStoreError> {
        let labels = session
            .metadata()
            .get(Self::SESSION_LABELS_KEY)
            .map(|value| {
                serde_json::from_value::<BTreeMap<String, String>>(value.clone()).map_err(|error| {
                    RuntimeStoreError::WriteFailed(format!(
                        "session {} has malformed catalog labels: {error}",
                        session.id()
                    ))
                })
            })
            .transpose()?
            .unwrap_or_default();
        let lifecycle_terminal = session.try_lifecycle_terminal().map_err(|error| {
            RuntimeStoreError::WriteFailed(format!(
                "session {} has malformed lifecycle-terminal metadata: {error}",
                session.id()
            ))
        })?;
        Ok(Self {
            session_id: session.id().clone(),
            persistence_profile,
            created_at: session.created_at(),
            updated_at: session.updated_at(),
            message_count: session.messages().len(),
            total_tokens: session.total_tokens(),
            labels,
            lifecycle_terminal,
            runtime_state,
        })
    }

    /// Derive a validated, body-free catalog projection from a canonical head.
    ///
    /// This is the HeadCanonical counterpart of [`Self::from_session`]. It
    /// materializes only the head's bounded catalog metadata projection and
    /// does not mint CAS authority or authorize a store transition. The custom
    /// backend remains responsible for atomically committing this projection
    /// with its exact physical head and store-issued authority.
    pub fn from_head(
        head: &meerkat_core::session_store::SessionHead,
        persistence_profile: RuntimeSessionPersistenceProfile,
        runtime_state: Option<RuntimeState>,
    ) -> Result<Self, RuntimeStoreError> {
        let metadata = head.materialized_metadata().map_err(|error| {
            RuntimeStoreError::WriteFailed(format!(
                "session {} head has no exact catalog metadata projection: {error}",
                head.id
            ))
        })?;
        let labels = metadata
            .get(Self::SESSION_LABELS_KEY)
            .map(|value| {
                serde_json::from_value::<BTreeMap<String, String>>(value.clone()).map_err(|error| {
                    RuntimeStoreError::WriteFailed(format!(
                        "session {} head has malformed catalog labels: {error}",
                        head.id
                    ))
                })
            })
            .transpose()?
            .unwrap_or_default();
        let lifecycle_terminal =
            meerkat_core::try_lifecycle_terminal_from_map(&metadata).map_err(|error| {
                RuntimeStoreError::WriteFailed(format!(
                    "session {} head has malformed lifecycle-terminal metadata: {error}",
                    head.id
                ))
            })?;
        Self::from_head_facts(
            head,
            labels,
            lifecycle_terminal,
            persistence_profile,
            runtime_state,
        )
    }

    pub(crate) fn from_head_facts(
        head: &meerkat_core::session_store::SessionHead,
        labels: BTreeMap<String, String>,
        lifecycle_terminal: Option<meerkat_core::SessionLifecycleTerminal>,
        persistence_profile: RuntimeSessionPersistenceProfile,
        runtime_state: Option<RuntimeState>,
    ) -> Result<Self, RuntimeStoreError> {
        Ok(Self {
            session_id: head.id.clone(),
            persistence_profile,
            created_at: head.created_at,
            updated_at: head.updated_at,
            message_count: usize::try_from(head.message_count).map_err(|_| {
                RuntimeStoreError::WriteFailed(format!(
                    "session {} head message count exceeds host range",
                    head.id
                ))
            })?,
            total_tokens: head.usage.total_tokens(),
            labels,
            lifecycle_terminal,
            runtime_state,
        })
    }

    #[must_use]
    pub fn session_id(&self) -> &meerkat_core::types::SessionId {
        &self.session_id
    }

    #[must_use]
    pub const fn persistence_profile(&self) -> RuntimeSessionPersistenceProfile {
        self.persistence_profile
    }

    #[must_use]
    pub const fn created_at(&self) -> meerkat_core::time_compat::SystemTime {
        self.created_at
    }

    #[must_use]
    pub const fn updated_at(&self) -> meerkat_core::time_compat::SystemTime {
        self.updated_at
    }

    #[must_use]
    pub const fn message_count(&self) -> usize {
        self.message_count
    }

    #[must_use]
    pub const fn total_tokens(&self) -> u64 {
        self.total_tokens
    }

    #[must_use]
    pub fn labels(&self) -> &BTreeMap<String, String> {
        &self.labels
    }

    #[must_use]
    pub const fn lifecycle_terminal(&self) -> Option<meerkat_core::SessionLifecycleTerminal> {
        self.lifecycle_terminal
    }

    #[must_use]
    pub const fn runtime_state(&self) -> Option<RuntimeState> {
        self.runtime_state
    }

    /// Whether this session participates in service listings and summaries.
    #[must_use]
    pub fn is_listed(&self) -> bool {
        self.lifecycle_terminal != Some(meerkat_core::SessionLifecycleTerminal::Archived)
            && !matches!(
                self.runtime_state,
                Some(RuntimeState::Retired | RuntimeState::Destroyed)
            )
    }

    fn matches_page(&self, query: &meerkat_core::service::SessionQuery) -> bool {
        query.limit != Some(0)
            && self.is_listed()
            && query
                .labels
                .as_ref()
                .is_none_or(|labels| labels.iter().all(|(k, v)| self.labels.get(k) == Some(v)))
    }

    // Consume offset and limit only for visible matches, without adding them
    // together (both can be usize::MAX).
    fn take_for_page(&self, query: &mut meerkat_core::service::SessionQuery) -> bool {
        if !self.matches_page(query) {
            return false;
        }
        if let Some(offset) = &mut query.offset
            && *offset != 0
        {
            *offset -= 1;
            return false;
        }
        if let Some(limit) = &mut query.limit {
            *limit -= 1;
        }
        true
    }

    pub(crate) fn set_runtime_state(&mut self, runtime_state: Option<RuntimeState>) {
        self.runtime_state = runtime_state;
    }
}

/// Upper bound for observing the currently committed session authority.
///
/// Reconciliation and health probes may poll this seam. A store must therefore
/// state whether the observation is a bounded metadata read; silently parsing
/// an accumulated WholeBlob document here recreates an O(document) hot loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeSessionAuthorityReadCost {
    /// Reads only a fixed-size authority row or in-memory authority value.
    Bounded,
    /// This implementation has no bounded authority observation.
    Unsupported,
}

/// Store-issued physical identity of one committed WholeBlob row.
///
/// The Session is ordinary domain payload. Currentness is owned only by the
/// store revision and digest of the exact bytes in the row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WholeBlobStoreAuthority {
    authority_version: u16,
    session_id: meerkat_core::types::SessionId,
    store_revision: u64,
    blob_sha256: String,
}

fn is_canonical_row_sha256_token(token: &str) -> bool {
    let Some(hex) = token.strip_prefix("row-sha256:") else {
        return false;
    };
    hex.len() == 64
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

impl WholeBlobStoreAuthority {
    /// Current fixed-size ledger format.
    pub const VERSION: u16 = 1;

    /// Validate the fixed-size fields decoded from one backend store record.
    ///
    /// This constructs a value carrier only. Calling it does not make the
    /// record current and does not mint authority for a caller. The value is
    /// authoritative only when an honest [`RuntimeStore`] returns it from the
    /// same atomic observation or commit that proved the named physical row.
    pub fn from_store_record(
        authority_version: u16,
        session_id: meerkat_core::types::SessionId,
        store_revision: u64,
        blob_sha256: String,
    ) -> Result<Self, RuntimeStoreError> {
        if authority_version != Self::VERSION
            || store_revision == 0
            || !is_canonical_row_sha256_token(&blob_sha256)
        {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: session_id.to_string(),
                detail: "WholeBlob store authority requires the current version, nonzero \
                         revision, and canonical physical row digest"
                    .to_string(),
            });
        }
        Ok(Self {
            authority_version,
            session_id,
            store_revision,
            blob_sha256,
        })
    }

    pub(crate) fn issued(
        session_id: meerkat_core::types::SessionId,
        store_revision: u64,
        blob_sha256: String,
    ) -> Result<Self, RuntimeStoreError> {
        Self::from_store_record(Self::VERSION, session_id, store_revision, blob_sha256)
    }

    #[must_use]
    pub const fn authority_version(&self) -> u16 {
        self.authority_version
    }

    #[must_use]
    pub fn session_id(&self) -> &meerkat_core::types::SessionId {
        &self.session_id
    }

    #[must_use]
    pub const fn store_revision(&self) -> u64 {
        self.store_revision
    }

    #[must_use]
    pub fn blob_sha256(&self) -> &str {
        &self.blob_sha256
    }
}

/// One atomically observed WholeBlob row and its store-issued identity.
///
/// Backends construct this under one lock/transaction so rewrite preparation
/// cannot accidentally pair bytes from one revision with another revision's
/// digest.
#[derive(Debug, Clone)]
pub struct CommittedWholeBlobSnapshot {
    session: Arc<meerkat_core::Session>,
    bytes: Arc<Vec<u8>>,
    authority: WholeBlobStoreAuthority,
}

/// One typed whole-document successor bound to an exact store-issued
/// predecessor.
///
/// This carrier is intentionally free of Session checkpoint facts. The
/// predecessor is identified only by the store revision and exact physical
/// digest, while the successor is encoded and hashed once inside this
/// WholeBlob preparation boundary.
#[derive(Debug, Clone)]
pub struct PreparedWholeBlobSnapshotCas {
    expected_authority: WholeBlobStoreAuthority,
    candidate_session: Arc<meerkat_core::Session>,
    candidate_bytes: Arc<Vec<u8>>,
    candidate_blob_sha256: String,
}

/// Result of one exact-authority WholeBlob snapshot compare-and-swap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WholeBlobSnapshotCasOutcome {
    /// The candidate is current, either after this write or as an exact
    /// idempotent observation.
    Committed(WholeBlobStoreAuthority),
    /// The expected store-issued predecessor is no longer current.
    Conflict,
}

impl PreparedWholeBlobSnapshotCas {
    pub fn prepare(
        expected_authority: WholeBlobStoreAuthority,
        candidate: BoundSessionCommit,
    ) -> Result<Self, RuntimeStoreError> {
        let candidate_session = candidate.into_session_arc().ok_or_else(|| {
            RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: expected_authority.session_id().to_string(),
                detail: "WholeBlob snapshot CAS requires a sealed typed Session".to_string(),
            }
        })?;
        if candidate_session.id() != expected_authority.session_id() {
            return Err(RuntimeStoreError::SessionKeyMismatch {
                expected: expected_authority.session_id().clone(),
                actual: candidate_session.id().clone(),
            });
        }
        let (candidate_bytes, candidate_blob_sha256) =
            encode_whole_blob_session(candidate_session.as_ref())?;
        Ok(Self {
            expected_authority,
            candidate_session,
            candidate_bytes,
            candidate_blob_sha256,
        })
    }

    #[must_use]
    pub fn expected_authority(&self) -> &WholeBlobStoreAuthority {
        &self.expected_authority
    }

    #[must_use]
    pub fn candidate_blob_sha256(&self) -> &str {
        &self.candidate_blob_sha256
    }

    /// Whether a bounded store observation proves this candidate current.
    #[must_use]
    pub fn accepts_committed_authority(&self, observed: &WholeBlobStoreAuthority) -> bool {
        if observed.session_id() != self.expected_authority.session_id()
            || observed.blob_sha256() != self.candidate_blob_sha256
        {
            return false;
        }
        (observed.store_revision() == self.expected_authority.store_revision()
            && self.candidate_blob_sha256 == self.expected_authority.blob_sha256())
            || self
                .expected_authority
                .store_revision()
                .checked_add(1)
                .is_some_and(|successor| observed.store_revision() == successor)
    }

    pub(crate) fn into_parts(
        self,
    ) -> (
        WholeBlobStoreAuthority,
        Arc<meerkat_core::Session>,
        Arc<Vec<u8>>,
        String,
    ) {
        (
            self.expected_authority,
            self.candidate_session,
            self.candidate_bytes,
            self.candidate_blob_sha256,
        )
    }
}

struct WholeBlobSessionWriter {
    bytes: Vec<u8>,
    hasher: Sha256,
}

impl std::io::Write for WholeBlobSessionWriter {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.bytes.extend_from_slice(buffer);
        self.hasher.update(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The current-envelope ingress guard's refusal text (meerkat-core session
/// ingress). Matching it classifies a refused committed body as the typed
/// audited-endpoint divergence rather than a generic read failure.
pub const AUDITED_ENDPOINT_INGRESS_REFUSAL: &str =
    "live transcript does not preserve the graph-proved audited endpoint";

fn encode_whole_blob_session(
    session: &meerkat_core::Session,
) -> Result<(Arc<Vec<u8>>, String), RuntimeStoreError> {
    // Same writer-side refusal as `Session::to_persisted_artifact`: never mint
    // a WholeBlob body the current-envelope decoder would refuse.
    if let Some(divergence) = session.audited_endpoint_divergence().map_err(|error| {
        RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: session.id().to_string(),
            detail: format!("audited endpoint could not be verified before encoding: {error}"),
        }
    })? {
        return Err(RuntimeStoreError::AuditedEndpointDivergence {
            runtime_id: session.id().to_string(),
            detail: format!(
                "{}{divergence}",
                meerkat_core::AUDITED_ENDPOINT_WRITE_REFUSAL_PREFIX
            ),
        });
    }
    let mut writer = WholeBlobSessionWriter {
        bytes: Vec::new(),
        hasher: Sha256::new(),
    };
    serde_json::to_writer(&mut writer, session)
        .map_err(|error| RuntimeStoreError::WriteFailed(error.to_string()))?;
    let blob_sha256 = format!("row-sha256:{:x}", writer.hasher.finalize());
    Ok((Arc::new(writer.bytes), blob_sha256))
}

/// Opaque typed candidate prepared for one provisional WholeBlob body write.
#[derive(Debug, Clone)]
pub struct PreparedWholeBlobProvisionalTail {
    authority: WholeBlobProvisionalTailAuthority,
    candidate_artifact: meerkat_core::SerializedSessionArtifact,
    conversation_digest: String,
    message_count: u64,
    catalog_entry: RuntimeSessionCatalogEntry,
    compaction_projection_intents: Vec<meerkat_core::CompactionProjectionIntent>,
    #[cfg(test)]
    whole_blob_encode_count: Arc<std::sync::atomic::AtomicUsize>,
}

impl PreparedWholeBlobProvisionalTail {
    /// Prepare from an existing sealed boundary.
    ///
    /// Compatibility callers may already own a `BoundSessionCommit`; the
    /// artifact's single-assignment cache is reused without retaining the
    /// candidate `Session` in this carrier.
    pub fn prepare(
        base: WholeBlobStoreAuthority,
        run_id: RunId,
        candidate_sequence: u64,
        candidate: &BoundSessionCommit,
    ) -> Result<Self, RuntimeStoreError> {
        let candidate_session = candidate.session_arc_cloned().ok_or_else(|| {
            RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: base.session_id().to_string(),
                detail: "WholeBlob provisional candidate requires a sealed typed Session"
                    .to_string(),
            }
        })?;
        let artifact = candidate
            .whole_blob_artifact()
            .map_err(|error| {
                RuntimeStoreError::WriteFailed(format!(
                    "failed to materialize WholeBlob provisional candidate: {error}"
                ))
            })?
            .clone();
        Self::prepare_from_artifact(
            base,
            run_id,
            candidate_sequence,
            candidate_session.as_ref(),
            artifact,
            #[cfg(test)]
            Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        )
    }

    /// Borrow one live candidate while deriving the exact persisted artifact
    /// and every bounded projection.
    ///
    /// JSON bytes and SHA-256 are produced in one streaming pass. The returned
    /// carrier owns only the sealed artifact and bounded metadata; it does not
    /// clone or retain the accumulated `Session`.
    pub fn prepare_from_session(
        base: WholeBlobStoreAuthority,
        run_id: RunId,
        candidate_sequence: u64,
        candidate: &meerkat_core::Session,
    ) -> Result<Self, RuntimeStoreError> {
        #[cfg(test)]
        let whole_blob_encode_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let artifact = candidate.to_persisted_artifact().map_err(|error| {
            RuntimeStoreError::WriteFailed(format!(
                "failed to materialize WholeBlob provisional candidate: {error}"
            ))
        })?;
        #[cfg(test)]
        whole_blob_encode_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self::prepare_from_artifact(
            base,
            run_id,
            candidate_sequence,
            candidate,
            artifact,
            #[cfg(test)]
            whole_blob_encode_count,
        )
    }

    fn prepare_from_artifact(
        base: WholeBlobStoreAuthority,
        run_id: RunId,
        candidate_sequence: u64,
        candidate_session: &meerkat_core::Session,
        candidate_artifact: meerkat_core::SerializedSessionArtifact,
        #[cfg(test)] whole_blob_encode_count: Arc<std::sync::atomic::AtomicUsize>,
    ) -> Result<Self, RuntimeStoreError> {
        if candidate_session.id() != base.session_id() {
            return Err(RuntimeStoreError::SessionKeyMismatch {
                expected: base.session_id().clone(),
                actual: candidate_session.id().clone(),
            });
        }
        let authority = WholeBlobProvisionalTailAuthority::issued(
            base.session_id().clone(),
            base.store_revision(),
            base.blob_sha256().to_string(),
            run_id,
            candidate_artifact.row_sha256_token().to_string(),
            candidate_sequence,
        )
        .map_err(
            |error| RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: base.session_id().to_string(),
                detail: error.to_string(),
            },
        )?;
        let catalog_entry = RuntimeSessionCatalogEntry::from_session(
            candidate_session,
            RuntimeSessionPersistenceProfile::WholeBlobV1,
            None,
        )?;
        let conversation_digest =
            candidate_session
                .transcript_content_digest()
                .map_err(
                    |error| RuntimeStoreError::SessionPersistenceAuthorityConflict {
                        runtime_id: base.session_id().to_string(),
                        detail: format!(
                            "failed to derive WholeBlob provisional conversation digest: {error}"
                        ),
                    },
                )?;
        let message_count = u64::try_from(candidate_session.messages().len()).map_err(|_| {
            RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: base.session_id().to_string(),
                detail: "WholeBlob provisional message count exceeds the durable range".to_string(),
            }
        })?;
        let compaction_projection_intents =
            validated_compaction_projection_intents(candidate_session)?;
        Ok(Self {
            authority,
            candidate_artifact,
            conversation_digest,
            message_count,
            catalog_entry,
            compaction_projection_intents,
            #[cfg(test)]
            whole_blob_encode_count,
        })
    }

    #[must_use]
    pub fn authority(&self) -> &WholeBlobProvisionalTailAuthority {
        &self.authority
    }

    #[must_use]
    pub fn conversation_digest(&self) -> &str {
        &self.conversation_digest
    }

    #[must_use]
    pub const fn message_count(&self) -> u64 {
        self.message_count
    }

    #[cfg(test)]
    fn whole_blob_encode_count(&self) -> usize {
        self.whole_blob_encode_count
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(crate) fn into_parts(
        self,
    ) -> (
        WholeBlobProvisionalTailAuthority,
        meerkat_core::SerializedSessionArtifact,
        String,
        u64,
        RuntimeSessionCatalogEntry,
        Vec<meerkat_core::CompactionProjectionIntent>,
    ) {
        (
            self.authority,
            self.candidate_artifact,
            self.conversation_digest,
            self.message_count,
            self.catalog_entry,
            self.compaction_projection_intents,
        )
    }
}

/// One atomically observed provisional authority and its exact candidate body.
#[derive(Debug, Clone)]
pub struct CommittedWholeBlobProvisionalTail {
    authority: WholeBlobProvisionalTailAuthority,
    candidate_bytes: Arc<Vec<u8>>,
}

/// Exact metadata-only request to promote one store-owned WholeBlob candidate.
///
/// The candidate body, digest, catalog facts, and compaction intents were
/// already committed by [`PreparedWholeBlobProvisionalTail`]. This carrier
/// deliberately has no `Session` or serialized artifact, so the final boundary
/// cannot encode or hash the accumulated document a second time.
#[derive(Debug, Clone)]
pub struct PreparedWholeBlobProvisionalPromotion {
    authority: WholeBlobProvisionalTailAuthority,
    conversation_digest: String,
    message_count: u64,
}

impl PreparedWholeBlobProvisionalPromotion {
    pub fn prepare(
        checkpoint: meerkat_core::RunCheckpointReceipt,
        run_id: &RunId,
    ) -> Result<Self, RuntimeStoreError> {
        let authority = checkpoint.whole_blob().cloned().ok_or_else(|| {
            RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: checkpoint.session_id().to_string(),
                detail: "HeadCanonical checkpoint cannot authorize WholeBlob promotion".to_string(),
            }
        })?;
        if authority.run_id() != run_id {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: authority.session_id().to_string(),
                detail: "WholeBlob promotion run differs from store-issued candidate run"
                    .to_string(),
            });
        }
        Ok(Self {
            authority,
            conversation_digest: checkpoint.conversation_digest().to_string(),
            message_count: checkpoint.message_count(),
        })
    }

    #[must_use]
    pub fn authority(&self) -> &WholeBlobProvisionalTailAuthority {
        &self.authority
    }

    #[must_use]
    pub(crate) fn into_parts(self) -> (WholeBlobProvisionalTailAuthority, String, u64) {
        (self.authority, self.conversation_digest, self.message_count)
    }
}

/// Which standing WholeBlob provisional tail a receipt-only boundary may
/// commit beside.
///
/// A run's round commits keep its provisional tail standing from its first
/// tool round until its terminal boundary promotes it. A mid-run checkpoint
/// receipt of that run ([`PreparedRuntimeSessionCommit::run_checkpoint`])
/// commits beside it; any other receipt-only boundary beside a store-owned
/// candidate would end a run without promoting the candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReceiptOnlyTailAdmission {
    /// Beside no tail: an ordinary receipt-only boundary.
    NoTail,
    /// Beside a tail of the receipt's own run: a mid-run checkpoint receipt.
    OwnRunTail,
}

impl ReceiptOnlyTailAdmission {
    /// Whether a receipt-only boundary of `receipt_run` commits beside a
    /// standing tail of `tail_run`.
    pub(crate) fn admits(self, receipt_run: &RunId, tail_run: &RunId) -> bool {
        self == Self::OwnRunTail && receipt_run == tail_run
    }
}

/// Exact WholeBlob recovery action bound to one store-owned provisional row.
///
/// A completed candidate carries no body: the store promotes its existing
/// candidate allocation with metadata-only writes. An interrupted repair
/// carries the one sealed successor artifact produced during classification;
/// the backend installs those exact bytes without encoding or hashing again.
#[derive(Debug, Clone)]
pub(crate) struct PreparedWholeBlobRecoveryPromotion {
    authority: WholeBlobProvisionalTailAuthority,
    repaired_snapshot: Option<PreparedWholeBlobSnapshot>,
}

impl PreparedWholeBlobRecoveryPromotion {
    fn prepare(
        repaired_document: Option<&BoundSessionCommit>,
        evidence: &PreparedRecoveryEvidence,
    ) -> Result<Self, RuntimeStoreError> {
        let (
            base_store_revision,
            base_blob_sha256,
            candidate_blob_sha256,
            candidate_sequence,
            recovered_blob_sha256,
        ) = evidence.whole_blob_authority_transition().ok_or_else(|| {
            RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: evidence.session_id().to_string(),
                detail: "HeadCanonical recovery evidence cannot authorize WholeBlob promotion"
                    .to_string(),
            }
        })?;
        let authority = WholeBlobProvisionalTailAuthority::issued(
            evidence.session_id().clone(),
            base_store_revision,
            base_blob_sha256.to_string(),
            evidence.candidate_run_id().clone(),
            candidate_blob_sha256.to_string(),
            candidate_sequence,
        )
        .map_err(
            |error| RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: evidence.session_id().to_string(),
                detail: error.to_string(),
            },
        )?;
        let repaired_snapshot = if recovered_blob_sha256 == candidate_blob_sha256 {
            if repaired_document.is_some() {
                return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                    runtime_id: evidence.session_id().to_string(),
                    detail: "completed WholeBlob recovery must not carry a materialized body"
                        .to_string(),
                });
            }
            None
        } else {
            let document = repaired_document.ok_or_else(|| {
                RuntimeStoreError::SessionPersistenceAuthorityConflict {
                    runtime_id: evidence.session_id().to_string(),
                    detail: "WholeBlob repair has no sealed successor artifact".to_string(),
                }
            })?;
            let prepared = prepared_whole_blob_snapshot(document)?;
            if prepared.session().id() != evidence.session_id()
                || prepared.blob_sha256() != recovered_blob_sha256
            {
                return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                    runtime_id: evidence.session_id().to_string(),
                    detail: "WholeBlob repaired artifact differs from sealed recovery authority"
                        .to_string(),
                });
            }
            Some(prepared)
        };
        Ok(Self {
            authority,
            repaired_snapshot,
        })
    }

    pub(crate) fn into_parts(
        self,
    ) -> (
        WholeBlobProvisionalTailAuthority,
        Option<PreparedWholeBlobSnapshot>,
    ) {
        (self.authority, self.repaired_snapshot)
    }
}

/// Opaque metadata-only promotion of an already-applied HeadCanonical tail.
///
/// The physical rows were committed by the checkpoint CAS named by
/// `authority`; final runtime commit consumes only this fixed-size receipt.
#[derive(Debug, Clone)]
pub struct PreparedHeadCanonicalProvisionalPromotion {
    checkpoint: meerkat_core::RunCheckpointReceipt,
    authority: HeadCanonicalProvisionalTailAuthority,
    deferred_transcript_retirement: Option<u64>,
}

impl PreparedHeadCanonicalProvisionalPromotion {
    pub fn prepare(
        checkpoint: meerkat_core::RunCheckpointReceipt,
        run_id: &RunId,
    ) -> Result<Self, RuntimeStoreError> {
        let authority = checkpoint.head_canonical().cloned().ok_or_else(|| {
            RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: checkpoint.session_id().to_string(),
                detail: "HeadCanonical promotion received a WholeBlob checkpoint".to_string(),
            }
        })?;
        if authority.run_id() != run_id {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: authority.session_id().to_string(),
                detail: "HeadCanonical promotion run differs from store-issued physical tail"
                    .to_string(),
            });
        }
        Ok(Self {
            checkpoint,
            authority,
            deferred_transcript_retirement: None,
        })
    }

    /// The same promotion, applying the store-side retention cut the run's
    /// intra-run checkpoints deferred (the live graph's retired count at its
    /// last checkpoint). The store clamps it to the promoted head, so it can
    /// never strand the new boundary.
    #[must_use]
    pub fn with_deferred_transcript_retirement(mut self, retired: Option<u64>) -> Self {
        self.deferred_transcript_retirement = retired;
        self
    }

    #[must_use]
    pub const fn deferred_transcript_retirement(&self) -> Option<u64> {
        self.deferred_transcript_retirement
    }

    #[must_use]
    pub fn authority(&self) -> &HeadCanonicalProvisionalTailAuthority {
        &self.authority
    }

    #[must_use]
    pub fn checkpoint(&self) -> &meerkat_core::RunCheckpointReceipt {
        &self.checkpoint
    }

    #[must_use]
    #[cfg(feature = "sqlite-store")]
    pub(crate) fn into_parts(
        self,
    ) -> (
        meerkat_core::RunCheckpointReceipt,
        HeadCanonicalProvisionalTailAuthority,
    ) {
        (self.checkpoint, self.authority)
    }
}

impl CommittedWholeBlobProvisionalTail {
    pub(crate) fn new(
        authority: WholeBlobProvisionalTailAuthority,
        candidate_bytes: Arc<Vec<u8>>,
    ) -> Self {
        Self {
            authority,
            candidate_bytes,
        }
    }

    #[must_use]
    pub fn authority(&self) -> &WholeBlobProvisionalTailAuthority {
        &self.authority
    }

    #[must_use]
    pub fn candidate_bytes(&self) -> &[u8] {
        self.candidate_bytes.as_ref()
    }

    #[must_use]
    pub fn candidate_bytes_arc(&self) -> Arc<Vec<u8>> {
        Arc::clone(&self.candidate_bytes)
    }
}

impl CommittedWholeBlobSnapshot {
    pub(crate) fn new(
        bytes: Arc<Vec<u8>>,
        authority: WholeBlobStoreAuthority,
    ) -> Result<Self, RuntimeStoreError> {
        let decoded =
            meerkat_core::Session::decode_whole_blob_document(bytes.as_ref()).map_err(|error| {
                let detail = format!("WholeBlob body is not a valid current Session: {error}");
                if detail.contains(AUDITED_ENDPOINT_INGRESS_REFUSAL) {
                    RuntimeStoreError::AuditedEndpointDivergence {
                        runtime_id: authority.session_id().to_string(),
                        detail,
                    }
                } else {
                    RuntimeStoreError::ReadFailed(detail)
                }
            })?;
        if decoded.row_sha256_token() != authority.blob_sha256() {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: authority.session_id().to_string(),
                detail: "WholeBlob body digest differs from store authority".to_string(),
            });
        }
        let session = Arc::new(decoded.into_session());
        if session.id() != authority.session_id() {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: authority.session_id().to_string(),
                detail: "WholeBlob body session differs from store authority".to_string(),
            });
        }
        Ok(Self {
            session,
            bytes,
            authority,
        })
    }

    /// Typed domain document decoded from these exact committed bytes.
    #[must_use]
    pub fn session(&self) -> &meerkat_core::Session {
        self.session.as_ref()
    }

    /// Shared typed domain document decoded from these exact committed bytes.
    #[must_use]
    pub fn session_arc(&self) -> Arc<meerkat_core::Session> {
        Arc::clone(&self.session)
    }

    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        self.bytes.as_ref()
    }

    #[must_use]
    pub fn bytes_arc(&self) -> Arc<Vec<u8>> {
        Arc::clone(&self.bytes)
    }

    #[must_use]
    pub fn authority(&self) -> &WholeBlobStoreAuthority {
        &self.authority
    }

    #[must_use]
    pub fn into_parts(
        self,
    ) -> (
        Arc<meerkat_core::Session>,
        Arc<Vec<u8>>,
        WholeBlobStoreAuthority,
    ) {
        (self.session, self.bytes, self.authority)
    }
}

/// The typed WholeBlob session a [`PreparedRuntimeSessionCommit`] commits,
/// retained across the commit so a host can project the committed state
/// without reading and decoding it back.
///
/// Obtain it with [`PreparedRuntimeSessionCommit::committing_whole_blob_session`]
/// before handing the request to the store. It shares the request's
/// single-assignment artifact cell, so once the store has encoded the
/// document every clone observes the exact bytes and row digest the store
/// committed. It is not authority by itself: only
/// [`Self::bind_committed`] turns it into a [`CommittedWholeBlobSnapshot`],
/// and only [`reuse_or_load_committed_whole_blob_snapshot`] decides whether
/// that snapshot is still current.
#[derive(Debug, Clone)]
pub struct CommittingWholeBlobSession {
    carrier: BoundSessionCommit,
    session: Arc<meerkat_core::Session>,
}

impl CommittingWholeBlobSession {
    /// Session the boundary commits.
    #[must_use]
    pub fn session_id(&self) -> &meerkat_core::types::SessionId {
        self.session.id()
    }

    /// Bind this session to the result the store returned for its boundary.
    ///
    /// Returns the committed snapshot only when all of these hold, and
    /// `None` otherwise (the caller then takes the authoritative read):
    ///
    /// - the result carries WholeBlob authority for this session;
    /// - the store has already materialized this carrier's document (the
    ///   shared artifact cell is filled);
    /// - that document's row digest is exactly the digest the store authority
    ///   binds.
    ///
    /// Digest equality means the committed bytes are this session's encoding,
    /// so the snapshot is the committed document without a decode or a
    /// rewrite-graph validation. This never encodes, decodes, or hashes.
    #[must_use]
    pub fn bind_committed(
        &self,
        result: &PreparedRuntimeSessionCommitResult,
    ) -> Option<CommittedWholeBlobSnapshot> {
        let authority = result.authority()?.whole_blob()?;
        if authority.session_id() != self.session.id() {
            return None;
        }
        let artifact = self.carrier.materialized_whole_blob_artifact()?;
        if artifact.row_sha256_token() != authority.blob_sha256() {
            return None;
        }
        Some(CommittedWholeBlobSnapshot {
            session: Arc::clone(&self.session),
            bytes: artifact.bytes_arc(),
            authority: authority.clone(),
        })
    }
}

/// Bounded transcript facts of one exact committed WholeBlob document: its
/// transcript revision (the content digest) and live message count.
///
/// These are the WholeBlob counterpart of the head revision and message count
/// a HeadCanonical authority carries. They are a pure function of the
/// document bytes, so a store may serve them for any authority whose row
/// digest equals the digest they were recorded for (see
/// [`RuntimeSessionAuthorityOps::recorded_whole_blob_transcript_facts`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WholeBlobCommittedTranscriptFacts {
    transcript_revision: String,
    message_count: u64,
}

impl WholeBlobCommittedTranscriptFacts {
    // The constructors' only users record facts in the SQLite store.
    #[cfg(feature = "sqlite-store")]
    pub(crate) fn new(transcript_revision: String, message_count: u64) -> Self {
        Self {
            transcript_revision,
            message_count,
        }
    }

    /// Facts of the document `session` encodes to. The digest comes from the
    /// session's retained midstate, so a live session pays only its delta.
    #[cfg(feature = "sqlite-store")]
    pub(crate) fn from_session(session: &meerkat_core::Session) -> Option<Self> {
        let transcript_revision = session.transcript_content_digest().ok()?;
        let message_count = u64::try_from(session.messages().len()).ok()?;
        Some(Self::new(transcript_revision, message_count))
    }

    /// Transcript content digest of the committed document.
    #[must_use]
    pub fn transcript_revision(&self) -> &str {
        &self.transcript_revision
    }

    /// Live message count of the committed document.
    #[must_use]
    pub const fn message_count(&self) -> u64 {
        self.message_count
    }
}

/// Reuse a snapshot bound at commit time while it is still the committed
/// state, or read the committed state authoritatively.
///
/// This is the guard for projecting a committed WholeBlob boundary without
/// re-reading it. `prepared` (normally from
/// [`CommittingWholeBlobSession::bind_committed`]) is returned only when a
/// fresh body-free [`RuntimeStore::load_whole_blob_store_authority`]
/// observation equals its authority exactly (same session, store revision
/// and row digest), which also means no newer commit has advanced the head.
/// Any other observation, or no prepared snapshot, falls back to
/// [`RuntimeStore::load_committed_whole_blob_snapshot`] and its full
/// verification.
pub async fn reuse_or_load_committed_whole_blob_snapshot<S>(
    store: &S,
    runtime_id: &LogicalRuntimeId,
    prepared: Option<CommittedWholeBlobSnapshot>,
) -> Result<Option<CommittedWholeBlobSnapshot>, RuntimeStoreError>
where
    S: RuntimeStore + ?Sized,
{
    if let Some(prepared) = prepared {
        let fresh = store.load_whole_blob_store_authority(runtime_id).await?;
        if fresh.as_ref() == Some(prepared.authority()) {
            return Ok(Some(prepared));
        }
    }
    store.load_committed_whole_blob_snapshot(runtime_id).await
}

/// Metadata-only observation of one committed WholeBlob row.
///
/// Built from the exact committed bytes and the store-issued identity they
/// were read with, like [`CommittedWholeBlobSnapshot`], but the envelope is
/// only partially decoded: transcript rows are skipped, never materialized,
/// validated, or replayed. The physical digest and session identity are still
/// verified against the store authority.
#[derive(Debug, Clone)]
pub struct CommittedWholeBlobMetadata {
    document: meerkat_core::SessionMetadataDocument,
    authority: WholeBlobStoreAuthority,
}

impl CommittedWholeBlobMetadata {
    pub(crate) fn from_committed_bytes(
        bytes: &[u8],
        authority: WholeBlobStoreAuthority,
    ) -> Result<Self, RuntimeStoreError> {
        let decoded =
            meerkat_core::Session::decode_whole_blob_metadata_document(bytes).map_err(|error| {
                RuntimeStoreError::ReadFailed(format!(
                    "WholeBlob body metadata is not a valid current Session envelope: {error}"
                ))
            })?;
        if decoded.row_sha256_token() != authority.blob_sha256() {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: authority.session_id().to_string(),
                detail: "WholeBlob body digest differs from store authority".to_string(),
            });
        }
        let document = decoded.into_document();
        if document.session_id() != authority.session_id() {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: authority.session_id().to_string(),
                detail: "WholeBlob body session differs from store authority".to_string(),
            });
        }
        Ok(Self {
            document,
            authority,
        })
    }

    /// Metadata-only document decoded from the exact committed bytes.
    #[must_use]
    pub fn document(&self) -> &meerkat_core::SessionMetadataDocument {
        &self.document
    }

    #[must_use]
    pub fn authority(&self) -> &WholeBlobStoreAuthority {
        &self.authority
    }

    #[must_use]
    pub fn into_document(self) -> meerkat_core::SessionMetadataDocument {
        self.document
    }
}

impl std::fmt::Display for RuntimeSessionPersistenceProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WholeBlobV1 => f.write_str("whole_blob_v1"),
            Self::HeadCanonicalV1 => f.write_str("head_canonical_v1"),
        }
    }
}

/// Store-issued identity of one committed HeadCanonical boundary.
///
/// The small head carries the exact row, rewrite, graph, component, and
/// metadata-prefix facts. Currentness is the store revision plus the exact
/// committed head token; no fact inside a materialized `Session` participates
/// in authority.
#[derive(Debug, Clone, PartialEq)]
pub struct HeadCanonicalStoreAuthority {
    authority_version: u16,
    session_id: meerkat_core::types::SessionId,
    store_revision: u64,
    boundary_head: meerkat_core::session_store::SessionHead,
    committed_head_token: String,
}

impl HeadCanonicalStoreAuthority {
    pub const VERSION: u16 = 1;

    /// Validate one fixed-size authority record and its exact canonical head.
    ///
    /// Construction validates representation and identity only; it does not
    /// certify that the record is current or authorize a transition. The value
    /// becomes authority only when an honest [`RuntimeStore`] returns it from
    /// the atomic observation or commit that proved the matching physical
    /// head and store revision.
    pub fn from_store_record(
        authority_version: u16,
        session_id: meerkat_core::types::SessionId,
        store_revision: u64,
        boundary_head: meerkat_core::session_store::SessionHead,
        committed_head_token: String,
    ) -> Result<Self, RuntimeStoreError> {
        let conflict = |detail: String| RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: session_id.to_string(),
            detail,
        };
        if authority_version != Self::VERSION
            || store_revision == 0
            || committed_head_token.is_empty()
        {
            return Err(conflict(
                "HeadCanonical authority requires the current version, nonzero store revision, \
                 and head token"
                    .to_string(),
            ));
        }
        if boundary_head.id != session_id {
            return Err(conflict(format!(
                "HeadCanonical boundary belongs to {}, not {session_id}",
                boundary_head.id
            )));
        }
        let row_prefix = boundary_head.message_row_prefix.as_ref().ok_or_else(|| {
            conflict("HeadCanonical boundary has no exact message-row prefix".to_string())
        })?;
        if row_prefix.row_count() != boundary_head.message_count {
            return Err(conflict(
                "HeadCanonical boundary message count and row prefix differ".to_string(),
            ));
        }
        if boundary_head.rewrite_prefix.occurrence_count() != boundary_head.rewrite_count {
            return Err(conflict(
                "HeadCanonical boundary rewrite count and prefix differ".to_string(),
            ));
        }
        let derived = meerkat_core::session_head_cas_token(&boundary_head)
            .map_err(|error| conflict(format!("HeadCanonical head token is invalid: {error}")))?;
        if derived != committed_head_token {
            return Err(conflict(
                "store-issued HeadCanonical token differs from the exact boundary head".to_string(),
            ));
        }
        Ok(Self {
            authority_version,
            session_id,
            store_revision,
            boundary_head,
            committed_head_token,
        })
    }

    #[cfg(feature = "sqlite-store")]
    pub(crate) fn issued(
        session_id: meerkat_core::types::SessionId,
        store_revision: u64,
        boundary_head: meerkat_core::session_store::SessionHead,
        committed_head_token: String,
    ) -> Result<Self, RuntimeStoreError> {
        Self::from_store_record(
            Self::VERSION,
            session_id,
            store_revision,
            boundary_head,
            committed_head_token,
        )
    }

    #[must_use]
    pub const fn authority_version(&self) -> u16 {
        self.authority_version
    }

    #[must_use]
    pub fn session_id(&self) -> &meerkat_core::types::SessionId {
        &self.session_id
    }

    #[must_use]
    pub const fn store_revision(&self) -> u64 {
        self.store_revision
    }

    #[must_use]
    pub fn boundary_head(&self) -> &meerkat_core::session_store::SessionHead {
        &self.boundary_head
    }

    #[must_use]
    pub fn committed_head_token(&self) -> &str {
        &self.committed_head_token
    }
}

/// Result of consuming one store-verified HeadCanonical activation proof.
///
/// The runtime backend owns the monotonic runtime revision. The physical
/// backend owns the verified head/token pair. This result records how the
/// runtime side aligned itself without inventing a second physical authority.
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum HeadCanonicalRuntimeAuthorityActivation {
    /// No runtime authority existed, so revision one was installed.
    Installed(HeadCanonicalStoreAuthority),
    /// The exact verified head/token was already installed.
    AlreadyAligned(HeadCanonicalStoreAuthority),
    /// A semantically identical pre-activation boundary was advanced to the
    /// verified representation-side successor.
    RepresentationAdvanced(HeadCanonicalStoreAuthority),
}

impl HeadCanonicalRuntimeAuthorityActivation {
    #[must_use]
    pub const fn authority(&self) -> &HeadCanonicalStoreAuthority {
        match self {
            Self::Installed(authority)
            | Self::AlreadyAligned(authority)
            | Self::RepresentationAdvanced(authority) => authority,
        }
    }
}

#[cfg(feature = "sqlite-store")]
fn head_canonical_activation_predecessor_matches(
    predecessor: &meerkat_core::session_store::SessionHead,
    successor: &meerkat_core::session_store::SessionHead,
) -> Result<bool, RuntimeStoreError> {
    let version_matches = predecessor
        .restored_session_version()
        .and_then(|version| {
            successor
                .restored_session_version()
                .map(|successor_version| version == successor_version)
        })
        .map_err(
            |error| RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: predecessor.id.to_string(),
                detail: format!("HeadCanonical activation envelope cannot be restored: {error}"),
            },
        )?;
    if predecessor.id != successor.id
        || !version_matches
        || predecessor.strand != successor.strand
        || predecessor.head_revision != successor.head_revision
        || predecessor.message_count != successor.message_count
        || predecessor.rewrite_count != successor.rewrite_count
        || predecessor.created_at != successor.created_at
        || predecessor.updated_at != successor.updated_at
        || predecessor.usage != successor.usage
    {
        return Ok(false);
    }
    if predecessor
        .message_row_prefix
        .as_ref()
        .is_some_and(|prefix| Some(prefix) != successor.message_row_prefix.as_ref())
        || predecessor
            .row_lineage_anchor
            .as_ref()
            .is_some_and(|anchor| Some(anchor) != successor.row_lineage_anchor.as_ref())
        || (predecessor.rewrite_prefix.occurrence_count() != 0
            && predecessor.rewrite_prefix != successor.rewrite_prefix)
        || predecessor
            .graph_prefix
            .as_ref()
            .is_some_and(|prefix| Some(prefix) != successor.graph_prefix.as_ref())
        || predecessor
            .realtime_event_prefix
            .as_ref()
            .is_some_and(|prefix| Some(prefix) != successor.realtime_event_prefix.as_ref())
    {
        return Ok(false);
    }
    match predecessor.metadata_identity() {
        Some(identity) => Ok(successor.metadata_identity() == Some(identity)
            && predecessor.metadata == successor.metadata),
        None => {
            let mut predecessor_metadata = predecessor.metadata.clone();
            predecessor_metadata.remove(meerkat_core::SESSION_TRANSCRIPT_HISTORY_STATE_KEY);
            predecessor_metadata
                .remove(meerkat_core::SESSION_TRANSCRIPT_REWRITE_PREFIX_AUTHORITY_KEY);
            predecessor_metadata.remove(meerkat_core::SESSION_REALTIME_TRANSCRIPT_STATE_KEY);
            successor
                .materialized_metadata()
                .map(|metadata| metadata == predecessor_metadata)
                .map_err(|error| RuntimeStoreError::SessionPersistenceAuthorityConflict {
                    runtime_id: predecessor.id.to_string(),
                    detail: format!(
                        "verified HeadCanonical activation metadata cannot be materialized: {error}"
                    ),
                })
        }
    }
}

/// Opaque intent written before a HeadCanonical physical-head CAS.
///
/// The carrier binds the exact committed parent, explicit run identity, and
/// exact successor head/token. It also captures the bounded catalog,
/// compaction, conversation-digest, and message-count projections from that
/// same live successor. Backends persist those facts with the fixed-size
/// authority; the physical SessionStore CAS realizes the already-bound head
/// separately.
///
/// `prepare` validates and records these facts for every backend, but the
/// only reader is the SQLite RuntimeStore adapter (`store/sqlite.rs`), whose
/// crate-private accessors below exist only with `sqlite-store`. Without it
/// the recorded fields have no in-crate reader, which is expected.
#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "sqlite-store"), allow(dead_code))]
pub struct PreparedHeadCanonicalProvisionalTail {
    committed: HeadCanonicalStoreAuthority,
    run_id: RunId,
    successor_head: meerkat_core::session_store::SessionHead,
    successor_head_token: String,
    candidate_message_count: usize,
    candidate_conversation_digest: String,
    catalog_entry: RuntimeSessionCatalogEntry,
    compaction_projection_intents: Vec<meerkat_core::CompactionProjectionIntent>,
}

impl PreparedHeadCanonicalProvisionalTail {
    pub fn prepare(
        committed: HeadCanonicalStoreAuthority,
        run_id: RunId,
        successor_head: &meerkat_core::session_store::SessionHead,
        successor_head_token: &str,
        candidate_session: &meerkat_core::Session,
    ) -> Result<Self, RuntimeStoreError> {
        let session_id = committed.session_id().clone();
        let conflict = |detail: String| RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: session_id.to_string(),
            detail,
        };
        if successor_head.id != session_id || successor_head_token.is_empty() {
            return Err(conflict(
                "HeadCanonical provisional intent names the wrong session or an empty successor"
                    .to_string(),
            ));
        }
        let derived = meerkat_core::session_head_cas_token(successor_head).map_err(|error| {
            conflict(format!(
                "HeadCanonical provisional successor is invalid: {error}"
            ))
        })?;
        if derived != successor_head_token
            || successor_head_token == committed.committed_head_token()
        {
            return Err(conflict(
                "HeadCanonical provisional successor token is not the exact distinct target head"
                    .to_string(),
            ));
        }
        if candidate_session.id() != &session_id
            || candidate_session.messages().len() as u64 != successor_head.message_count
            || candidate_session.persisted_envelope_version() != successor_head.version
            || candidate_session.created_at() != successor_head.created_at
            || candidate_session.updated_at() != successor_head.updated_at
            || candidate_session.total_usage() != successor_head.usage
            || !successor_head
                .matches_session_metadata(candidate_session)
                .map_err(|error| {
                    conflict(format!(
                        "HeadCanonical provisional candidate metadata is invalid: {error}"
                    ))
                })?
        {
            return Err(conflict(
                "HeadCanonical provisional successor does not describe the exact candidate Session"
                    .to_string(),
            ));
        }
        let candidate_conversation_digest =
            candidate_session
                .transcript_content_digest()
                .map_err(|error| {
                    conflict(format!(
                        "HeadCanonical provisional candidate transcript is invalid: {error}"
                    ))
                })?;
        if candidate_conversation_digest != successor_head.head_revision {
            return Err(conflict(
                "HeadCanonical provisional candidate digest differs from its successor head"
                    .to_string(),
            ));
        }
        let catalog_entry = RuntimeSessionCatalogEntry::from_session(
            candidate_session,
            RuntimeSessionPersistenceProfile::HeadCanonicalV1,
            None,
        )?;
        let compaction_projection_intents =
            validated_compaction_projection_intents(candidate_session)?;
        Ok(Self {
            committed,
            run_id,
            successor_head: successor_head.clone(),
            successor_head_token: successor_head_token.to_string(),
            candidate_message_count: candidate_session.messages().len(),
            candidate_conversation_digest,
            catalog_entry,
            compaction_projection_intents,
        })
    }
}

/// The SQLite RuntimeStore adapter's view of a prepared provisional tail.
#[cfg(feature = "sqlite-store")]
impl PreparedHeadCanonicalProvisionalTail {
    #[must_use]
    pub(crate) fn committed(&self) -> &HeadCanonicalStoreAuthority {
        &self.committed
    }

    #[must_use]
    pub(crate) fn run_id(&self) -> &RunId {
        &self.run_id
    }

    #[must_use]
    pub(crate) fn successor_head(&self) -> &meerkat_core::session_store::SessionHead {
        &self.successor_head
    }

    #[must_use]
    pub(crate) fn successor_head_token(&self) -> &str {
        &self.successor_head_token
    }

    #[must_use]
    pub(crate) const fn candidate_message_count(&self) -> usize {
        self.candidate_message_count
    }

    #[must_use]
    pub(crate) fn candidate_conversation_digest(&self) -> &str {
        &self.candidate_conversation_digest
    }

    #[must_use]
    pub(crate) fn catalog_entry(&self) -> &RuntimeSessionCatalogEntry {
        &self.catalog_entry
    }

    #[must_use]
    pub(crate) fn compaction_projection_intents(
        &self,
    ) -> &[meerkat_core::CompactionProjectionIntent] {
        &self.compaction_projection_intents
    }
}

/// Singular store-issued committed authority for a runtime session.
#[derive(Debug, Clone, PartialEq)]
pub enum RuntimeSessionAuthority {
    WholeBlob(WholeBlobStoreAuthority),
    HeadCanonical(HeadCanonicalStoreAuthority),
}

impl RuntimeSessionAuthority {
    #[must_use]
    pub const fn profile(&self) -> RuntimeSessionPersistenceProfile {
        match self {
            Self::WholeBlob(_) => RuntimeSessionPersistenceProfile::WholeBlobV1,
            Self::HeadCanonical(_) => RuntimeSessionPersistenceProfile::HeadCanonicalV1,
        }
    }

    #[must_use]
    pub fn session_id(&self) -> &meerkat_core::types::SessionId {
        match self {
            Self::WholeBlob(authority) => authority.session_id(),
            Self::HeadCanonical(authority) => authority.session_id(),
        }
    }

    #[must_use]
    pub fn whole_blob(&self) -> Option<&WholeBlobStoreAuthority> {
        match self {
            Self::WholeBlob(authority) => Some(authority),
            Self::HeadCanonical(_) => None,
        }
    }

    #[must_use]
    pub fn head_canonical(&self) -> Option<&HeadCanonicalStoreAuthority> {
        match self {
            Self::WholeBlob(_) => None,
            Self::HeadCanonical(authority) => Some(authority),
        }
    }

    /// Exact revision issued by the physical store that owns this authority.
    #[must_use]
    pub const fn store_revision(&self) -> u64 {
        match self {
            Self::WholeBlob(authority) => authority.store_revision(),
            Self::HeadCanonical(authority) => authority.store_revision(),
        }
    }
}

/// Body-free atomic observation used to authorize one session resume attempt.
///
/// The session authority, catalog projection, and raw machine-lifecycle row
/// are observed from one backend snapshot. The carrier deliberately preserves
/// absence and malformed or unsupported lifecycle rows instead of deriving a
/// lifecycle verdict in the store. Session materialization remains a separate
/// operation; callers that need a race-free body bracket that load with equal
/// before and after observations.
#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeSessionResumeObservation {
    runtime_id: LogicalRuntimeId,
    session_authority: Option<RuntimeSessionAuthority>,
    catalog_entry: Option<RuntimeSessionCatalogEntry>,
    lifecycle: MachineLifecycleObservation,
}

impl RuntimeSessionResumeObservation {
    /// Construct the exact body-free observation captured by a custom store
    /// while it holds one backend snapshot or lock.
    ///
    /// This constructor does not combine independent reads or mint authority.
    /// The caller must already own the atomic backend observation represented
    /// by these values. Session and catalog identities are checked here so a
    /// custom backend cannot accidentally pair rows from different sessions.
    pub fn from_store_snapshot(
        runtime_id: LogicalRuntimeId,
        session_authority: Option<RuntimeSessionAuthority>,
        catalog_entry: Option<RuntimeSessionCatalogEntry>,
        lifecycle: MachineLifecycleObservation,
    ) -> Result<Self, RuntimeStoreError> {
        let expected_session_id = runtime_id.session_id();
        if let Some(authority) = session_authority.as_ref()
            && Some(authority.session_id()) != expected_session_id.as_ref()
        {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "resume observation paired session authority from another runtime"
                    .to_string(),
            });
        }
        if let Some(entry) = catalog_entry.as_ref()
            && Some(entry.session_id()) != expected_session_id.as_ref()
        {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "resume observation paired catalog entry from another runtime".to_string(),
            });
        }
        Ok(Self {
            runtime_id,
            session_authority,
            catalog_entry,
            lifecycle,
        })
    }

    pub(crate) fn new(
        runtime_id: LogicalRuntimeId,
        session_authority: Option<RuntimeSessionAuthority>,
        catalog_entry: Option<RuntimeSessionCatalogEntry>,
        lifecycle: MachineLifecycleObservation,
    ) -> Self {
        Self {
            runtime_id,
            session_authority,
            catalog_entry,
            lifecycle,
        }
    }

    #[must_use]
    pub fn runtime_id(&self) -> &LogicalRuntimeId {
        &self.runtime_id
    }

    #[must_use]
    pub fn session_authority(&self) -> Option<&RuntimeSessionAuthority> {
        self.session_authority.as_ref()
    }

    #[must_use]
    pub fn session_store_revision(&self) -> Option<u64> {
        self.session_authority
            .as_ref()
            .map(RuntimeSessionAuthority::store_revision)
    }

    #[must_use]
    pub fn catalog_entry(&self) -> Option<&RuntimeSessionCatalogEntry> {
        self.catalog_entry.as_ref()
    }

    #[must_use]
    pub fn lifecycle(&self) -> &MachineLifecycleObservation {
        &self.lifecycle
    }

    /// Exact content version of the physical lifecycle row, when present.
    #[must_use]
    pub fn lifecycle_row_version(&self) -> Option<&MachineLifecycleObservationVersion> {
        self.lifecycle.version()
    }

    /// Machine-owned runtime generation, only when the lifecycle row decodes.
    #[must_use]
    pub fn runtime_generation(&self) -> Option<u64> {
        match &self.lifecycle {
            MachineLifecycleObservation::Decoded { record, .. } => {
                record.binding().runtime_generation()
            }
            MachineLifecycleObservation::Missing
            | MachineLifecycleObservation::Unsupported { .. }
            | MachineLifecycleObservation::Malformed { .. } => None,
        }
    }

    /// Machine-owned runtime epoch, only when the lifecycle row decodes.
    #[must_use]
    pub fn runtime_epoch_id(&self) -> Option<&str> {
        match &self.lifecycle {
            MachineLifecycleObservation::Decoded { record, .. } => {
                record.binding().runtime_epoch_id()
            }
            MachineLifecycleObservation::Missing
            | MachineLifecycleObservation::Unsupported { .. }
            | MachineLifecycleObservation::Malformed { .. } => None,
        }
    }
}

/// Store-owned source for one durable-tail recovery pass.
///
/// The public recovery API accepts only a session identity. A backend that
/// owns both runtime authority and canonical session rows constructs this
/// opaque carrier from one transactional snapshot after checking the exact
/// retained boundary head, current physical head, and both complete
/// materializations. Callers cannot substitute a hand-authored Session or
/// head row.
#[derive(Debug, Clone)]
pub struct PreparedDurableTailRecoverySource {
    runtime_authority: RuntimeSessionAuthority,
    provisional_authority: Option<HeadCanonicalProvisionalTailAuthority>,
    provisional_target_applied: bool,
    committed_session: Arc<meerkat_core::Session>,
    physical_head: meerkat_core::session_store::SessionHead,
    physical_head_cas_token: String,
    physical_session: Arc<meerkat_core::Session>,
    relation: DurableTailSourceRelation,
}

/// How a recovery source's physical head relates to its committed runtime
/// boundary, as the store proved it while loading the source.
///
/// Only the SQLite RuntimeStore adapter (`store/sqlite.rs`) loads a
/// durable-tail source, through source constructors that exist only with
/// `sqlite-store`; every other backend refuses the load. Without the
/// feature the recovery code that reads a relation still compiles, but no
/// relation is ever constructed, which is expected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "sqlite-store"), allow(dead_code))]
pub(crate) enum DurableTailSourceRelation {
    /// The physical transcript keeps the boundary's exact rows as a prefix.
    StrictContinuation,
    /// The physical head descends from the boundary through store-proven
    /// transcript rewrite occurrences. A rewrite replaced rows, so the
    /// boundary is no row prefix; the rows the run wrote after its final
    /// rewrite start at `live_tail_base`.
    RewriteDescendant { live_tail_base: usize },
    /// The physical head carries rewrite occurrences the store could not
    /// prove descend from the boundary.
    UnprovenRewrite,
}

impl PreparedDurableTailRecoverySource {
    #[cfg(feature = "sqlite-store")]
    pub(crate) fn new(
        runtime_authority: RuntimeSessionAuthority,
        provisional_authority: Option<HeadCanonicalProvisionalTailAuthority>,
        committed_materialization: meerkat_core::VerifiedSessionHeadMaterialization,
        physical_materialization: meerkat_core::VerifiedSessionHeadMaterialization,
    ) -> Result<Self, RuntimeStoreError> {
        Self::with_relation(
            runtime_authority,
            provisional_authority,
            committed_materialization,
            physical_materialization,
            DurableTailSourceRelation::StrictContinuation,
        )
    }

    /// A source whose physical head carries transcript rewrite occurrences
    /// its boundary does not. A rewrite replaced rows the boundary holds, so
    /// the boundary is no row prefix of the physical head: the strict
    /// row-prefix check is replaced by the store's descent proof, and the
    /// relation is taken from that proof alone
    /// ([`DurableTailSourceRelation::RewriteDescendant`] when it proves the
    /// descent, [`DurableTailSourceRelation::UnprovenRewrite`] otherwise).
    #[cfg(feature = "sqlite-store")]
    pub(crate) fn rewritten(
        runtime_authority: RuntimeSessionAuthority,
        provisional_authority: Option<HeadCanonicalProvisionalTailAuthority>,
        committed_materialization: meerkat_core::VerifiedSessionHeadMaterialization,
        descent: meerkat_store::sqlite_store::HeadCanonicalRewriteDescent,
    ) -> Result<Self, RuntimeStoreError> {
        let conflict = |detail: &str| RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: runtime_authority.session_id().to_string(),
            detail: detail.to_string(),
        };
        let (physical_materialization, verdict) = descent.into_parts();
        if physical_materialization.head().rewrite_count
            <= committed_materialization.head().rewrite_count
        {
            return Err(conflict(
                "a rewritten recovery source needs a physical head with more rewrite occurrences than its boundary",
            ));
        }
        let relation = match verdict {
            meerkat_store::sqlite_store::RewriteDescentVerdict::Proven { live_tail_base } => {
                DurableTailSourceRelation::RewriteDescendant {
                    live_tail_base: usize::try_from(live_tail_base).map_err(|_| {
                        conflict("rewrite descent live-tail base exceeds the host index range")
                    })?,
                }
            }
            meerkat_store::sqlite_store::RewriteDescentVerdict::Unproven { reason } => {
                tracing::warn!(
                    session_id = %runtime_authority.session_id(),
                    reason = %reason,
                    "a durable tail carries transcript rewrites the store cannot prove descend from the committed boundary; recovery holds it"
                );
                DurableTailSourceRelation::UnprovenRewrite
            }
        };
        Self::with_relation(
            runtime_authority,
            provisional_authority,
            committed_materialization,
            physical_materialization,
            relation,
        )
    }

    #[cfg(feature = "sqlite-store")]
    fn with_relation(
        runtime_authority: RuntimeSessionAuthority,
        provisional_authority: Option<HeadCanonicalProvisionalTailAuthority>,
        committed_materialization: meerkat_core::VerifiedSessionHeadMaterialization,
        physical_materialization: meerkat_core::VerifiedSessionHeadMaterialization,
        relation: DurableTailSourceRelation,
    ) -> Result<Self, RuntimeStoreError> {
        let committed_session = Arc::clone(committed_materialization.session());
        let physical_head = physical_materialization.head().clone();
        let physical_session = Arc::clone(physical_materialization.session());
        let runtime_id = runtime_authority.session_id().to_string();
        let conflict = |detail: String| RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: runtime_id.clone(),
            detail,
        };
        if runtime_authority.profile() != RuntimeSessionPersistenceProfile::HeadCanonicalV1 {
            return Err(conflict(
                "durable-tail source requires head-canonical session ownership".to_string(),
            ));
        }
        let committed_authority = runtime_authority
            .head_canonical()
            .ok_or_else(|| conflict("runtime authority is not HeadCanonical".to_string()))?;
        let boundary_head = committed_authority.boundary_head();
        if committed_materialization.head() != boundary_head {
            return Err(conflict(
                "verified committed materialization belongs to a different retained boundary head"
                    .to_string(),
            ));
        }
        let boundary_row_prefix = boundary_head.message_row_prefix.as_ref().ok_or_else(|| {
            conflict("runtime boundary has no exact message-row prefix authority".to_string())
        })?;
        if relation == DurableTailSourceRelation::StrictContinuation
            && physical_materialization
                .exact_row_prefix_at(boundary_head.message_count)
                .as_ref()
                != Some(boundary_row_prefix)
        {
            return Err(conflict(
                "physical recovery materialization does not retain the runtime boundary's exact row prefix"
                    .to_string(),
            ));
        }
        if committed_session.id() != runtime_authority.session_id()
            || physical_session.id() != runtime_authority.session_id()
            || &physical_head.id != runtime_authority.session_id()
        {
            return Err(conflict(
                "durable-tail source identities do not all match runtime authority".to_string(),
            ));
        }
        let committed_revision = committed_session
            .transcript_content_digest()
            .map_err(|error| conflict(format!("committed transcript is invalid: {error}")))?;
        let committed_metadata_matches = boundary_head
            .matches_session_metadata(&committed_session)
            .map_err(|error| {
                conflict(format!(
                    "committed recovery metadata identity is invalid: {error}"
                ))
            })?;
        let committed_version = boundary_head.restored_session_version().map_err(|error| {
            conflict(format!("committed recovery envelope is invalid: {error}"))
        })?;
        if committed_session.messages().len() as u64 != boundary_head.message_count
            || committed_revision != boundary_head.head_revision
            || committed_session.version() != committed_version
            || committed_session.created_at() != boundary_head.created_at
            || committed_session.updated_at() != boundary_head.updated_at
            || committed_session.total_usage() != boundary_head.usage
            || !committed_metadata_matches
        {
            return Err(conflict(format!(
                "committed recovery materialization differs from the exact retained boundary envelope \
                     (message_count={}, revision={}, version={}, created_at={}, updated_at={}, usage={}, metadata={})",
                committed_session.messages().len() as u64 == boundary_head.message_count,
                committed_revision == boundary_head.head_revision,
                committed_session.version() == committed_version,
                committed_session.created_at() == boundary_head.created_at,
                committed_session.updated_at() == boundary_head.updated_at,
                committed_session.total_usage() == boundary_head.usage,
                committed_metadata_matches,
            )));
        }
        let physical_revision = physical_session
            .transcript_content_digest()
            .map_err(|error| conflict(format!("physical transcript is invalid: {error}")))?;
        let physical_metadata_matches = physical_head
            .matches_session_metadata(&physical_session)
            .map_err(|error| {
            conflict(format!(
                "physical recovery metadata identity is invalid: {error}"
            ))
        })?;
        let physical_version = physical_head
            .restored_session_version()
            .map_err(|error| conflict(format!("physical recovery envelope is invalid: {error}")))?;
        if physical_session.messages().len() as u64 != physical_head.message_count
            || physical_revision != physical_head.head_revision
            || physical_session.version() != physical_version
            || physical_session.created_at() != physical_head.created_at
            || physical_session.updated_at() != physical_head.updated_at
            || physical_session.total_usage() != physical_head.usage
            || !physical_metadata_matches
        {
            return Err(conflict(
                "physical recovery materialization differs from the exact current canonical envelope"
                    .to_string(),
            ));
        }
        let Some(physical_row_prefix) = physical_head.message_row_prefix.as_ref() else {
            return Err(conflict(
                "physical recovery head has no exact message-row prefix authority".to_string(),
            ));
        };
        if physical_row_prefix.row_count() != physical_head.message_count {
            return Err(conflict(
                "physical recovery head message count and exact row prefix differ".to_string(),
            ));
        }
        let physical_head_cas_token = meerkat_core::session_head_cas_token(&physical_head)
            .map_err(|error| {
                conflict(format!("physical recovery head token is invalid: {error}"))
            })?;
        if committed_authority.committed_head_token()
            != meerkat_core::session_head_cas_token(boundary_head)
                .map_err(|error| conflict(format!("committed head token is invalid: {error}")))?
        {
            return Err(conflict(
                "committed runtime authority token differs from its retained boundary head"
                    .to_string(),
            ));
        }
        let provisional_target_applied = match (
            &provisional_authority,
            physical_head == *boundary_head,
        ) {
            (None, true) => false,
            (None, false) => {
                return Err(conflict(
                    "newer physical head has no store-issued provisional authority".to_string(),
                ));
            }
            (Some(provisional), aligned) => {
                let first_provisional_revision = committed_authority
                    .store_revision()
                    .checked_add(1)
                    .ok_or_else(|| {
                        conflict("HeadCanonical store revision exhausted".to_string())
                    })?;
                let target_applied = provisional.physical_head_token() == physical_head_cas_token;
                if provisional.authority_version() != HeadCanonicalProvisionalTailAuthority::VERSION
                    || provisional.session_id() != runtime_authority.session_id()
                    || provisional.base_store_revision() != committed_authority.store_revision()
                    || provisional.base_committed_head_token()
                        != committed_authority.committed_head_token()
                    || (aligned
                        && (physical_head_cas_token != committed_authority.committed_head_token()
                            || provisional.physical_store_revision() != first_provisional_revision))
                    || (!aligned
                        && !target_applied
                        && provisional.physical_store_revision() <= first_provisional_revision)
                {
                    return Err(conflict(
                        "provisional authority does not bind the exact committed parent and physical head"
                        .to_string(),
                    ));
                }
                target_applied
            }
        };
        Ok(Self {
            runtime_authority,
            provisional_authority,
            provisional_target_applied,
            committed_session,
            physical_head,
            physical_head_cas_token,
            physical_session,
            relation,
        })
    }

    pub(crate) const fn relation(&self) -> DurableTailSourceRelation {
        self.relation
    }

    pub(crate) fn runtime_authority(&self) -> &RuntimeSessionAuthority {
        &self.runtime_authority
    }

    pub(crate) fn committed_session(&self) -> &Arc<meerkat_core::Session> {
        &self.committed_session
    }

    pub(crate) fn provisional_authority(&self) -> Option<&HeadCanonicalProvisionalTailAuthority> {
        self.provisional_authority.as_ref()
    }

    pub(crate) const fn provisional_target_applied(&self) -> bool {
        self.provisional_target_applied
    }

    pub(crate) fn physical_head(&self) -> &meerkat_core::session_store::SessionHead {
        &self.physical_head
    }

    pub(crate) fn physical_head_cas_token(&self) -> &str {
        &self.physical_head_cas_token
    }

    pub(crate) fn physical_session(&self) -> &Arc<meerkat_core::Session> {
        &self.physical_session
    }
}

/// One exact durable receipt row admitted to recovery classification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedRecoveryReceiptSource {
    receipt: RunBoundaryReceipt,
    exact_row_token: String,
}

impl PreparedRecoveryReceiptSource {
    pub(crate) fn from_serialized_row(bytes: &[u8]) -> Result<Self, RuntimeStoreError> {
        let receipt = serde_json::from_slice(bytes).map_err(|error| {
            RuntimeStoreError::ReadFailed(format!("invalid durable recovery receipt row: {error}"))
        })?;
        Ok(Self {
            receipt,
            exact_row_token: format!("receipt-row-sha256:{:x}", Sha256::digest(bytes)),
        })
    }

    pub(crate) fn receipt(&self) -> &RunBoundaryReceipt {
        &self.receipt
    }

    pub(crate) fn exact_row_token(&self) -> &str {
        &self.exact_row_token
    }
}

/// Sealed one-time enrichment of a supported-floor digestless receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedRecoveryReceiptDigestEnrichment {
    original_receipt: RunBoundaryReceipt,
    original_exact_row_token: String,
    derived_conversation_digest: String,
}

impl PreparedRecoveryReceiptDigestEnrichment {
    pub(crate) fn new(
        source: &PreparedRecoveryReceiptSource,
        derived_conversation_digest: String,
    ) -> Result<Self, RuntimeStoreError> {
        if source.receipt.conversation_digest.is_some() || derived_conversation_digest.is_empty() {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: source.receipt.run_id.to_string(),
                detail: "receipt enrichment must replace exactly one missing digest".to_string(),
            });
        }
        Ok(Self {
            original_receipt: source.receipt.clone(),
            original_exact_row_token: source.exact_row_token.clone(),
            derived_conversation_digest,
        })
    }

    pub(crate) fn original_receipt(&self) -> &RunBoundaryReceipt {
        &self.original_receipt
    }

    pub(crate) fn original_exact_row_token(&self) -> &str {
        &self.original_exact_row_token
    }

    pub(crate) fn derived_conversation_digest(&self) -> &str {
        &self.derived_conversation_digest
    }

    pub(crate) fn enriched_receipt(&self) -> RunBoundaryReceipt {
        let mut receipt = self.original_receipt.clone();
        receipt.conversation_digest = Some(self.derived_conversation_digest.clone());
        receipt
    }
}

/// Whether a prepared boundary was newly written or proven from durable store
/// authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreparedRuntimeSessionCommitOutcome {
    /// This call installed the boundary.
    Applied,
    /// All durable authority and receipt witnesses already matched exactly.
    AlreadyAppliedExact,
    /// The exact released 0.8.10 receipt and every still-observable committed
    /// effect matched, and the v1 -> v2 migration marker authorized minting the
    /// first current request witness. The released schema did not retain prior
    /// CAS preconditions, so this is deliberately not reported as an exact
    /// retry of the original request.
    AlreadyAppliedReleasedEquivalent,
}

/// Exact convergence result for a machine-authorized recovery boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryCommitStatus {
    /// This invocation installed the recovery boundary.
    Committed,
    /// A prior invocation installed byte-exact evidence and receipt state.
    AlreadyCommittedExact,
}

/// Result of an atomic prepared session-boundary commit.
#[derive(Debug, Clone, PartialEq)]
pub struct PreparedRuntimeSessionCommitResult {
    profile: RuntimeSessionPersistenceProfile,
    outcome: PreparedRuntimeSessionCommitOutcome,
    recovery_status: Option<RecoveryCommitStatus>,
    authority: Option<RuntimeSessionAuthority>,
}

impl PreparedRuntimeSessionCommitResult {
    /// Construct the result of a boundary that committed session authority.
    #[must_use]
    pub fn committed(authority: RuntimeSessionAuthority) -> Self {
        let profile = authority.profile();
        Self {
            profile,
            outcome: PreparedRuntimeSessionCommitOutcome::Applied,
            recovery_status: None,
            authority: Some(authority),
        }
    }

    /// Construct the result of a receipt/input-only boundary.
    #[must_use]
    pub const fn receipt_only(profile: RuntimeSessionPersistenceProfile) -> Self {
        Self {
            profile,
            outcome: PreparedRuntimeSessionCommitOutcome::Applied,
            recovery_status: None,
            authority: None,
        }
    }

    /// Construct the exact result of an atomic recovery boundary.
    #[must_use]
    pub fn recovery(authority: RuntimeSessionAuthority, status: RecoveryCommitStatus) -> Self {
        let mut result = Self::committed(authority);
        result.recovery_status = Some(status);
        if status == RecoveryCommitStatus::AlreadyCommittedExact {
            result.outcome = PreparedRuntimeSessionCommitOutcome::AlreadyAppliedExact;
        }
        result
    }

    /// Reclassify a result after the store proved an exact durable retry.
    #[must_use]
    pub fn already_applied_exact(mut self) -> Self {
        self.outcome = PreparedRuntimeSessionCommitOutcome::AlreadyAppliedExact;
        self
    }

    /// Reclassify a result after one migration-authorized released-boundary
    /// adoption. Subsequent retries of the newly witnessed request are exact.
    #[must_use]
    pub fn already_applied_released_equivalent(mut self) -> Self {
        self.outcome = PreparedRuntimeSessionCommitOutcome::AlreadyAppliedReleasedEquivalent;
        self
    }

    /// Representation that became authoritative in the atomic boundary.
    #[must_use]
    pub const fn profile(&self) -> RuntimeSessionPersistenceProfile {
        self.profile
    }

    /// Whether this invocation installed the boundary, proved an exact retry,
    /// or adopted an effect-equivalent released boundary.
    #[must_use]
    pub const fn outcome(&self) -> PreparedRuntimeSessionCommitOutcome {
        self.outcome
    }

    /// Exact recovery convergence, when this was a recovery boundary.
    #[must_use]
    pub const fn recovery_status(&self) -> Option<RecoveryCommitStatus> {
        self.recovery_status
    }

    /// Legacy query for a downstream `SessionStore` body projection.
    ///
    /// RuntimeStore now owns the authoritative body and catalog projection for
    /// every persistence profile, so a successful prepared boundary never
    /// requires a second body mirror.
    #[deprecated(
        since = "0.8.32",
        note = "prepared runtime boundaries no longer require a downstream SessionStore body projection; this compatibility query always returns false"
    )]
    #[must_use]
    pub const fn downstream_projection_required(&self) -> bool {
        false
    }

    /// Exact session authority committed in this boundary, or `None` when the
    /// successful boundary carried receipt/input state only.
    #[must_use]
    pub fn authority(&self) -> Option<&RuntimeSessionAuthority> {
        self.authority.as_ref()
    }
}

#[cfg(test)]
mod prepared_boundary_result_compatibility_tests {
    use super::{PreparedRuntimeSessionCommitResult, RuntimeSessionPersistenceProfile};

    #[test]
    #[allow(deprecated)]
    fn downstream_projection_query_remains_source_compatible_and_false() {
        let result = PreparedRuntimeSessionCommitResult::receipt_only(
            RuntimeSessionPersistenceProfile::WholeBlobV1,
        );
        let query: fn(&PreparedRuntimeSessionCommitResult) -> bool =
            PreparedRuntimeSessionCommitResult::downstream_projection_required;

        assert!(!query(&result));
    }
}

/// Result of a prepared session-boundary commit performed under an external
/// durable authority fence.
#[derive(Debug, Clone, PartialEq)]
pub enum FencedPreparedRuntimeSessionCommitOutcome {
    /// The backend invoked the target commit while the fence was retained.
    Applied(PreparedRuntimeSessionCommitResult),
    /// The external authority was superseded. No target write was invoked.
    FenceConflict { reason: String },
    /// The external authority could not be checked without waiting. No target
    /// write was invoked and the caller should re-observe before retrying.
    FenceBackoff { reason: String },
}

/// Which constraint of the durable input idempotency index refused a write
/// (#1813). Both include the runtime id: another runtime reusing a key, or an
/// input id, never conflicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputIdempotencyIndexConstraint {
    /// `PRIMARY KEY (runtime_id, idempotency_key)`: another input of this
    /// runtime already holds the (qualified) key.
    RuntimeKey,
    /// `UNIQUE (runtime_id, input_id)`: this input id already maps another
    /// key in this runtime.
    RuntimeInputId,
}

impl std::fmt::Display for InputIdempotencyIndexConstraint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::RuntimeKey => "primary key (runtime_id, idempotency_key)",
            Self::RuntimeInputId => "unique (runtime_id, input_id)",
        })
    }
}

/// Errors from RuntimeStore operations.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum RuntimeStoreError {
    /// Write failed.
    #[error("Store write failed: {0}")]
    WriteFailed(String),
    /// Read failed.
    #[error("Store read failed: {0}")]
    ReadFailed(String),
    /// SQLite connection setup or transaction admission failed. These codes
    /// describe the backend failure, not permission to retry a domain write.
    #[error(
        "SQLite operation failed: {message}; primary_code={primary_code}; extended_code={extended_code}; path={path}; operation={operation}; caller={caller}"
    )]
    SqliteOperationFailed {
        primary_code: i32,
        extended_code: i32,
        path: String,
        operation: &'static str,
        caller: &'static std::panic::Location<'static>,
        message: String,
    },
    /// The store refused a write before the write began: nothing of the
    /// batch was written. `refusal` is the backend's own answer.
    ///
    /// A store answers this only where it knows it: the SQLite store, for an
    /// atomic write of input states whose transaction could not begin
    /// because the database stayed busy for the whole busy wait. A failure
    /// after the transaction began, an I/O error and an outcome that is not
    /// known are never answered this way. A caller that still holds the
    /// exact batch may write it again.
    #[error("Store write did not begin: {refusal}")]
    WriteNotBegun {
        /// What the backend answered.
        refusal: Box<RuntimeStoreError>,
    },
    /// The explicit session-store key does not match the serialized session.
    #[error("Session store key mismatch: expected {expected}, actual {actual}")]
    SessionKeyMismatch {
        expected: meerkat_core::types::SessionId,
        actual: meerkat_core::types::SessionId,
    },
    /// Not found.
    #[error("Not found: {0}")]
    NotFound(String),
    /// Operation is not supported by this store implementation.
    #[error("Unsupported store operation: {0}")]
    Unsupported(String),
    /// An external authority fence proved that the prepared target write was
    /// superseded. The target operation was not invoked.
    #[error("Runtime store write fence conflict: {reason}")]
    WriteFenceConflict { reason: String },
    /// An external authority fence could not be checked without waiting. The
    /// target operation was not invoked and the caller should re-observe.
    #[error("Runtime store write fence backoff: {reason}")]
    WriteFenceBackoff { reason: String },
    /// The non-waiting controller administration reservation met momentary
    /// contention before it began any transaction. Nothing was written; a
    /// caller with a deadline may try again from the start.
    #[error("Runtime store controller custody is busy: {detail}")]
    ControllerCustodyBusy { detail: String },
    /// Direct-member semantic authority is malformed before durable admission.
    #[error("Invalid direct-member incarnation: {reason}")]
    InvalidDirectMemberIncarnation { reason: String },
    /// A non-whole-blob store declared a profile but did not implement the
    /// prepared boundary method required to commit that representation.
    #[error("runtime store profile '{profile}' must override commit_prepared_session_boundary")]
    PreparedSessionBoundaryRequiresOverride {
        profile: RuntimeSessionPersistenceProfile,
    },
    /// Recovery needs a backend that can CAS both runtime authority and the
    /// independently observed physical session head in one transaction.
    #[error(
        "runtime store profile '{profile}' cannot atomically CAS the physical session head for prepared recovery"
    )]
    PreparedRecoveryRequiresAtomicPhysicalHeadCas {
        profile: RuntimeSessionPersistenceProfile,
    },
    /// A head-canonical store encountered durable whole-blob state that has
    /// not completed its explicit, observable profile-activation conversion.
    ///
    /// Ordinary boundary application must never perform this conversion
    /// implicitly: it can be O(document) and may take long enough to require
    /// deploy-facing progress reporting. Open the store through its explicit
    /// activation seam and retry only after that seam reports completion.
    #[error(
        "head-canonical profile activation is required for runtime '{runtime_id}' (state: {state})"
    )]
    HeadCanonicalActivationRequired {
        /// Logical runtime whose frozen predecessor is not activated.
        runtime_id: String,
        /// Durable activation state (`not_started`, `in_progress`, or a
        /// backend-specific refusal detail).
        state: String,
    },
    /// Persisted session authority conflicts with the configured profile,
    /// checkpoint, canonical head, frozen legacy BLOB, or mutation shape.
    #[error("session persistence authority conflict for runtime '{runtime_id}': {detail}")]
    SessionPersistenceAuthorityConflict { runtime_id: String, detail: String },
    /// A WholeBlob document's live transcript no longer preserves its
    /// graph-proved audited endpoint. On write this is the fail-closed writer
    /// guard (nothing was persisted); on read it is the committed document the
    /// current decoder refuses, which needs the sanctioned audited-endpoint
    /// repair. Rows are intact either way. Typed so hosts distinguish "session
    /// needs repair" from I/O failure.
    #[error("WholeBlob audited endpoint divergence for runtime '{runtime_id}': {detail}")]
    AuditedEndpointDivergence { runtime_id: String, detail: String },
    /// A detached producer attempted to persist an ops snapshot after the
    /// matching epoch was atomically retired by unregister.
    #[error("Ops lifecycle epoch {epoch_id} for runtime {runtime_id} is retired")]
    OpsLifecycleEpochRetired {
        runtime_id: String,
        epoch_id: meerkat_core::RuntimeEpochId,
    },
    /// An unregister-finalization commit may have become durable, but the
    /// backend could not authoritatively classify its outcome.
    ///
    /// Callers must retry the idempotent atomic finalization and must not
    /// publish a compensating lifecycle rollback for this error.
    #[error("Unregister finalization outcome is unknown: {0}")]
    UnregisterFinalizationOutcomeUnknown(String),
    /// Runtime snapshot CAS rejected a stale transcript rewrite.
    #[error("Transcript revision conflict: expected {expected}, actual {actual}")]
    TranscriptRevisionConflict { expected: String, actual: String },
    /// An atomic boundary commit carried a session snapshot that was already
    /// superseded by the durable append-only head. Callers must observe this
    /// as a failed commit rather than mistaking a no-op for publication.
    #[error("Session snapshot for runtime '{runtime_id}' was superseded by the durable head")]
    SessionSnapshotSuperseded { runtime_id: String },
    /// The requested exact input-state batch CAS has an invalid row/key shape.
    #[error("Invalid input-state batch compare-and-swap: {reason}")]
    InvalidInputStateBatchCas { reason: String },
    /// A write of input state met an existing mapping in the durable input
    /// idempotency index (#1813): SQLite refused the statement on one of the
    /// index's two constraints, named precisely in `constraint`. Nothing of
    /// the write was committed. This names the constraint only; whether it
    /// proves a competing writer is the caller's call (only an admission's
    /// post-transition commit treats it as a broken hosting invariant).
    #[error(
        "input {input_id} of runtime '{runtime_id}' conflicts on the input idempotency index \
         ({constraint})"
    )]
    InputIdempotencyIndexConflict {
        runtime_id: String,
        input_id: String,
        /// The qualified key the index stores, when the input carries one.
        idempotency_key: Option<String>,
        constraint: InputIdempotencyIndexConstraint,
    },
    /// The maintained idempotency-key index cannot prove a unique answer while
    /// a source input row's key identity is unindexable.
    ///
    /// This is durable corruption evidence, not an authoritative miss and not
    /// a transient read failure. Callers must fail closed until the named row
    /// is repaired or quarantined through an operator-authorized workflow.
    #[error(
        "input idempotency index for runtime '{runtime_id}' cannot prove key '{key}' while \
         input row '{evidence_input_id}' is unindexable: {reason}"
    )]
    InputIdempotencyIndexUncertain {
        runtime_id: String,
        key: String,
        evidence_input_id: String,
        reason: String,
    },
    /// A lifecycle record was observed exactly, but replacing it would risk
    /// lowering or fabricating durable runtime fencing authority.
    ///
    /// This is a permanent reconciliation result for the observed row, not a
    /// transport retry. Callers should project RepairBlocked while retaining
    /// the evidence digest for operator repair.
    #[error("Machine lifecycle repair is blocked: {detail}")]
    MachineLifecycleRepairBlocked {
        evidence_digest: Option<String>,
        detail: String,
    },
    /// The file's schema ledger records a version newer than this binary
    /// supports: a newer binary migrated the file and this one must refuse
    /// it (typed, health-visible refusal — never a crash loop).
    #[error(
        "schema for domain '{domain}' is from the future: file has version {found}, \
         this binary supports up to {supported}"
    )]
    SchemaFromTheFuture {
        domain: String,
        found: i64,
        supported: i64,
    },
    /// The exclusive maintenance fence is held for this database; storage is
    /// under offline maintenance.
    #[error("maintenance fence is held for '{path}'; storage is under offline maintenance")]
    MaintenanceFenceHeld { path: String },
    /// An input-state update carried an expected prior row version that no
    /// longer matches the stored row. The whole atomic boundary fails stale;
    /// nothing is written.
    #[error(
        "Input row version conflict for input '{input_id}': the stored row changed since it was observed"
    )]
    InputRowVersionConflict { input_id: String },
    /// A recovery delete named an input row the store keeps: a terminal row,
    /// or a row whose durability is not ephemeral. The predecessor digest
    /// matched, so this is not a stale write: the delete itself is refused,
    /// and nothing of its mutation set is written. A row and its idempotency
    /// key are removed only for unfinished ephemeral work.
    #[error("recovery delete of input '{input_id}' of runtime '{runtime_id}' refused: {refusal}")]
    RecoveryInputDeleteRefused {
        runtime_id: String,
        input_id: String,
        refusal: RecoveryInputDeleteRefusal,
    },
    /// The complete set of nonterminal input rows changed after recovery
    /// classified it. The whole recovery boundary fails stale; nothing is
    /// written.
    #[error(
        "Recovery input-set conflict for runtime '{runtime_id}': the nonterminal input set changed since it was observed"
    )]
    RecoveryInputSetConflict { runtime_id: String },
    /// A machine-lifecycle commit carried an expected prior row version that
    /// no longer matches the stored row. The whole atomic boundary fails
    /// stale; nothing is written.
    #[error(
        "Machine lifecycle version conflict for runtime '{runtime_id}': the stored row changed since it was observed"
    )]
    MachineLifecycleVersionConflict { runtime_id: String },
    /// Internal error.
    #[error("Internal error: {0}")]
    Internal(String),
    /// The store could not serve the read now (a host store that answered
    /// unavailable); nothing is known to be wrong with the stored state, and
    /// a later read may pass.
    #[error("Store unavailable: {0}")]
    Unavailable(String),
    /// The stored data cannot be read as it is: it does not decode, or it is
    /// inconsistent. A re-read answers the same until it is repaired.
    #[error("Store data is corrupt: {0}")]
    Corrupt(String),
    /// A host store refuses the call: scopes the call needs are poisoned or
    /// quarantined. A poisoned scope's batch failed, or its outcome stayed
    /// unknown, after the process's memory changed, so that memory may hold
    /// what the host does not: it refuses until the scope is recovered or
    /// the process opens the realm again. A host store adapter recovers the
    /// scope once its writer holds its fence again, at the next call through
    /// the store itself that needs the scope or when a generation of its
    /// runtime is opened ([`RuntimeStore::open_runtime_generation`]); a
    /// handle stamped with an earlier writer generation stays refused. A
    /// quarantined scope is one the store reports a conflict for
    /// (two batches hold one of its versions): it refuses until it is
    /// repaired in the store and the realm is reopened, and a reopen without
    /// the repair quarantines it again. Nothing was read or written. Every
    /// later call that needs one of these scopes answers the same until
    /// then, and a call that needs none of them is served: this is no outage
    /// a retry at once gets past.
    #[error("{}", ScopeRefusedDisplay(scopes))]
    ScopeRefused {
        /// The refused scopes the call needs, each with its cause: a
        /// poisoned scope's poison cause, or a quarantined scope's conflict
        /// and its repair.
        scopes: Vec<RefusedScope>,
    },
    /// A host store realm lost its fence (another writer holds it, or this
    /// writer broke the writer rules): every call refuses until the realm is
    /// reopened, and nothing was read or written.
    #[error("Store refused until the host store realm is reopened: the realm is poisoned: {cause}")]
    RealmRefused {
        /// Why the realm was poisoned.
        cause: String,
    },
    /// A host store write stopped settling its batch when the self-fence
    /// window of the fence token the batch carries closed: the host store
    /// sends no batch past that window, since that token's lease at the
    /// store may have ended by then. A batch that was sent may or may not
    /// have landed; one never sent did not.
    /// The scopes it touched are poisoned: a later call that needs one of
    /// them is refused ([`Self::ScopeRefused`]) until the scope is recovered
    /// or the realm is reopened, and the scope then shows the batch if it
    /// landed. The realm keeps its fence.
    #[error("Store write left unsettled when its fence window closed: {cause}")]
    UnsettledAtFenceWindow {
        /// The batch's account: its token, the attempts sent and the last
        /// answer.
        cause: String,
    },
    /// A host store write stopped settling its batch when its retry budget
    /// ran out, the writer's fence window open throughout: every attempt
    /// answered unknown or unavailable and no head read showed the batch.
    /// The batch may or may not have landed, as one stopped at its fence
    /// window ([`Self::UnsettledAtFenceWindow`]). The scopes it touched are
    /// poisoned: a later call that needs one of them is refused
    /// ([`Self::ScopeRefused`]) until the scope is recovered or the realm is
    /// reopened, and the scope then shows the batch if it landed. The realm
    /// keeps its fence.
    #[error("Store write left unsettled past its retry budget: {cause}")]
    UnsettledPastRetryBudget {
        /// The batch's account: the attempts sent and the last answer.
        cause: String,
    },
}

impl RuntimeStoreError {
    /// Whether the store refuses this call until its realm is reopened, or
    /// beyond ([`Self::ScopeRefused`], [`Self::RealmRefused`]), or until a
    /// poisoned scope the call needs is recovered. The refusal is never
    /// retried as an outage. A lost realm's lasts until the reopen. A
    /// quarantined scope's outlasts a reopen: it lasts until the scope is
    /// repaired in the store and the realm is reopened. A poisoned scope's
    /// can end before one: a host store adapter recovers the scope once its
    /// writer holds its fence again, at the next call through the store
    /// itself that needs it or when a writer generation of its runtime is
    /// opened ([`RuntimeStore::open_runtime_generation`]). Every handle of
    /// an earlier generation is refused as before, so what such a handle's
    /// holder remembered stays true of it. A caller that reads through the
    /// store itself and remembers a poisoned scope's refusal asks the store
    /// again before it answers from what it remembered: the next call may
    /// be served. [`Self::is_poisoned_scope_refusal`] tells that refusal
    /// from the ones no recovery lifts.
    #[must_use]
    pub fn is_refused_until_reopen(&self) -> bool {
        matches!(self, Self::ScopeRefused { .. } | Self::RealmRefused { .. })
    }

    /// Whether this is the refusal of poisoned scopes and of nothing else:
    /// [`Self::ScopeRefused`] whose every scope is poisoned. It is the one
    /// refusal that can end without a reopen. A host store adapter recovers
    /// a poisoned scope once its writer holds its fence again, at the next
    /// call through the store itself that needs the scope or when a writer
    /// generation of its runtime is opened
    /// ([`RuntimeStore::open_runtime_generation`]).
    ///
    /// `true` says that the store can serve the call again without a
    /// reopen, not that it will. A scope poisoned for a cause its adapter
    /// never recovers and a writer that does not get its fence back each
    /// leave the refusal standing until the reopen. Nor is it a promise to a
    /// handle stamped with a writer generation: once the scope is recovered
    /// that handle is refused as a handle of an earlier generation, and its
    /// holder opens a generation again.
    ///
    /// `false` for every refusal no recovery lifts: one that names a
    /// quarantined scope, whatever else it names, since that scope needs
    /// its repair in the store and the reopen; one that came through a
    /// handle of an earlier writer generation; and a lost realm's
    /// ([`Self::RealmRefused`]). `false` for every other error. A refusal
    /// that names no scope reads as its text does, as a poisoned scope's.
    #[must_use]
    pub fn is_poisoned_scope_refusal(&self) -> bool {
        match self {
            Self::ScopeRefused { scopes } => scopes
                .iter()
                .all(|scope| scope.state == RefusedScopeState::Poisoned),
            _ => false,
        }
    }
}

/// One host store scope a refused call needs
/// ([`RuntimeStoreError::ScopeRefused`]): a poisoned scope, refused until it
/// is recovered or the realm is reopened, a quarantined one (the store
/// reports a conflict for it), refused until it is repaired in the store and
/// the realm is reopened, or a scope that is served, named by a call that
/// came through a handle of an earlier writer generation of it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RefusedScope {
    /// The scope, as its family tag and key: `<tag>:<key>`. A runtime's
    /// scope is `rt:<runtime id>`.
    pub scope: String,
    /// Why the scope is refused: its poison cause, the conflict that
    /// quarantined it, with the repair, or the generation the handle holds
    /// and the one the scope is at.
    pub cause: String,
    /// What refuses the scope: what the refusal's text says lifts it.
    state: RefusedScopeState,
}

/// What refuses a [`RefusedScope`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefusedScopeState {
    /// The scope is poisoned.
    Poisoned,
    /// The store quarantined the scope.
    Quarantined,
    /// The scope is served, and the call named it through a handle stamped
    /// with an earlier writer generation of it.
    StaleHandle,
}

impl RefusedScope {
    /// The refusal of a poisoned scope.
    #[must_use]
    pub fn new(scope: impl Into<String>, cause: impl Into<String>) -> Self {
        Self {
            scope: scope.into(),
            cause: cause.into(),
            state: RefusedScopeState::Poisoned,
        }
    }

    /// The refusal of a quarantined scope.
    #[must_use]
    pub(crate) fn of_quarantined(scope: impl Into<String>, cause: impl Into<String>) -> Self {
        Self {
            scope: scope.into(),
            cause: cause.into(),
            state: RefusedScopeState::Quarantined,
        }
    }

    /// The refusal of a scope to a handle stamped with an earlier writer
    /// generation of it.
    #[must_use]
    pub(crate) fn of_stale_handle(scope: impl Into<String>, cause: impl Into<String>) -> Self {
        Self {
            scope: scope.into(),
            cause: cause.into(),
            state: RefusedScopeState::StaleHandle,
        }
    }

    /// The state the refusal's text names.
    fn state(&self) -> &'static str {
        match self.state {
            RefusedScopeState::Poisoned => "poisoned",
            RefusedScopeState::Quarantined => "quarantined",
            RefusedScopeState::StaleHandle => "written by a later writer generation",
        }
    }
}

impl std::fmt::Display for RefusedScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "host store scope {} is {}: {}",
            self.scope,
            self.state(),
            self.cause
        )
    }
}

/// A [`RuntimeStoreError::ScopeRefused`]: what lifts the refusal, then its
/// scopes. A poisoned scope's text names its recovery and the reopen, either
/// of which lifts it; a scope the store's adapter does not recover is lifted
/// by the reopen alone. A quarantined scope's needs its repair in the store
/// first, and a refusal that names one says that for all its scopes. A
/// refusal through a handle of an earlier writer generation names that: its
/// scope is served, and no recovery and no reopen gives the handle back.
struct ScopeRefusedDisplay<'a>(&'a [RefusedScope]);

impl std::fmt::Display for ScopeRefusedDisplay<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let quarantined = self
            .0
            .iter()
            .any(|scope| scope.state == RefusedScopeState::Quarantined);
        let stale_handle = !self.0.is_empty()
            && self
                .0
                .iter()
                .all(|scope| scope.state == RefusedScopeState::StaleHandle);
        if quarantined {
            f.write_str(
                "Store refused until the quarantined scopes are repaired in the store and the \
                 realm is reopened: ",
            )?;
        } else if stale_handle {
            f.write_str("Store refused through a handle of an earlier writer generation: ")?;
        } else {
            f.write_str(
                "Store refused until the scope is recovered or the host store realm is \
                 reopened: ",
            )?;
        }
        RefusedScopesDisplay(self.0).fmt(f)
    }
}

/// The scopes of a [`RuntimeStoreError::ScopeRefused`], each with its cause.
struct RefusedScopesDisplay<'a>(&'a [RefusedScope]);

impl std::fmt::Display for RefusedScopesDisplay<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            [] => f.write_str("a host store scope is poisoned"),
            [only] => only.fmt(f),
            several => {
                let poisoned = several
                    .iter()
                    .all(|scope| scope.state == RefusedScopeState::Poisoned);
                f.write_str("host store scopes ")?;
                for (index, scope) in several.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    f.write_str(&scope.scope)?;
                }
                f.write_str(if poisoned {
                    " are poisoned ("
                } else {
                    " are refused ("
                })?;
                for (index, scope) in several.iter().enumerate() {
                    if index > 0 {
                        f.write_str("; ")?;
                    }
                    if poisoned {
                        write!(f, "{}: {}", scope.scope, scope.cause)?;
                    } else {
                        write!(f, "{} is {}: {}", scope.scope, scope.state(), scope.cause)?;
                    }
                }
                f.write_str(")")
            }
        }
    }
}

/// A runtime a store-wide read could not answer for: the store refuses the
/// runtime's scope, poisoned until it is recovered or its realm is reopened,
/// or quarantined until the scope is repaired in the store and the realm is
/// reopened
/// ([`RuntimeStore::list_runtime_delivery_authorities_or_unavailable`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct UnavailableRuntime {
    /// The runtime.
    pub runtime_id: LogicalRuntimeId,
    /// The store's refusal of the runtime's scope.
    pub refusal: RefusedScope,
}

impl UnavailableRuntime {
    #[must_use]
    pub fn new(runtime_id: LogicalRuntimeId, refusal: RefusedScope) -> Self {
        Self {
            runtime_id,
            refusal,
        }
    }
}

/// A tool grant whose row the store refuses because it quarantined the
/// grant's scope ([`RuntimeStore::quarantined_tool_grants`]): its subject
/// and target are unknown, so it is in no subject's listing.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct QuarantinedToolGrant {
    /// The grant's id, or `None` while the store names the grant's scope by
    /// a hash of the id and no call named the grant.
    pub grant_id: Option<String>,
    /// The store's refusal of the grant's scope, naming the conflict and the
    /// repair.
    pub refusal: RefusedScope,
}

impl QuarantinedToolGrant {
    #[must_use]
    pub fn new(grant_id: Option<String>, refusal: RefusedScope) -> Self {
        Self { grant_id, refusal }
    }
}

/// The delivery authorities of a store, answered per runtime
/// ([`RuntimeStore::list_runtime_delivery_authorities_or_unavailable`]):
/// the record of every runtime the store answers for, every runtime it
/// cannot answer for now, and every refused runtime scope it cannot name by
/// runtime id. The first two are disjoint, and a runtime in none of them
/// holds no delivery authority.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RuntimeDeliveryAuthorityListing {
    /// Every runtime the store answers for that holds a delivery authority,
    /// with its record.
    pub records: Vec<(LogicalRuntimeId, RuntimeDeliveryAuthorityRecord)>,
    /// Every runtime the store refuses: until its poisoned scope is
    /// recovered or the realm is reopened, or until its
    /// quarantined scope is repaired and the realm reopened. Any of them may
    /// hold a delivery authority with pending rows: none is reported absent.
    pub unavailable: Vec<UnavailableRuntime>,
    /// Every refused runtime scope the store cannot name by runtime id
    /// ([`RuntimeStore::unnamed_refused_runtimes`]): each may hold a delivery
    /// authority with pending rows, named here by its scope.
    pub unnamed: Vec<RefusedScope>,
}

impl RuntimeDeliveryAuthorityListing {
    #[must_use]
    pub fn new(
        records: Vec<(LogicalRuntimeId, RuntimeDeliveryAuthorityRecord)>,
        unavailable: Vec<UnavailableRuntime>,
    ) -> Self {
        Self {
            records,
            unavailable,
            unnamed: Vec::new(),
        }
    }

    /// The listing with `unnamed`, the refused runtime scopes the store
    /// cannot name by runtime id.
    #[must_use]
    pub fn with_unnamed(mut self, unnamed: Vec<RefusedScope>) -> Self {
        self.unnamed = unnamed;
        self
    }
}

/// Classify whether `candidate` may become the durable direct-member semantic
/// high-water for one member session.
///
/// The record deliberately contains no runtime bearer token. Equal semantic
/// authority may be rebound after a runtime epoch replacement; only a newer
/// generation/fence pair for the same Mob member identity may supersede it.
pub(crate) fn direct_member_high_water_accepts(
    current: &meerkat_contracts::wire::supervisor_bridge::BridgeDirectMemberIncarnation,
    candidate: &meerkat_contracts::wire::supervisor_bridge::BridgeDirectMemberIncarnation,
) -> bool {
    current == candidate
        || (current.mob_id == candidate.mob_id
            && current.agent_identity == candidate.agent_identity
            && (candidate.generation, candidate.fence_token)
                > (current.generation, current.fence_token))
}

pub(crate) fn validate_direct_member_high_water_candidate(
    member_session_id: &str,
    candidate: &meerkat_contracts::wire::supervisor_bridge::BridgeDirectMemberIncarnation,
) -> Result<(), RuntimeStoreError> {
    if member_session_id.is_empty()
        || candidate.mob_id.is_empty()
        || candidate.agent_identity.is_empty()
        || candidate.fence_token == 0
    {
        return Err(RuntimeStoreError::InvalidDirectMemberIncarnation {
            reason: "member session, mob, and agent identities must be non-empty and fence token must be nonzero"
                .to_string(),
        });
    }
    Ok(())
}

/// Transactional updater for the runtime-owned OAuth login-flow payload snapshot.
pub type AuthOAuthFlowSnapshotUpdate<'a> =
    dyn FnMut(Option<&[u8]>) -> Result<Vec<u8>, RuntimeStoreError> + 'a;

/// Describes a serialized session snapshot for boundary and snapshot-only commits.
#[derive(Debug, Clone)]
pub struct SerializedSessionSnapshot {
    /// Immutable serialized session snapshot (opaque to RuntimeStore).
    ///
    /// The shared owner is part of the WholeBlob cost contract: a prepared
    /// boundary must carry the one materialized document through the atomic
    /// store verb without allocating and copying a second full buffer.
    pub session_snapshot: std::sync::Arc<Vec<u8>>,
}

fn recovery_class_name(
    class: crate::meerkat_machine::dsl::DurableTailRecoveryClass,
) -> &'static str {
    use crate::meerkat_machine::dsl::DurableTailRecoveryClass;
    match class {
        DurableTailRecoveryClass::CompletedCandidate => "completed_candidate",
        DurableTailRecoveryClass::InterruptedRepairableCandidate => {
            "interrupted_repairable_candidate"
        }
        DurableTailRecoveryClass::Ambiguous => "ambiguous",
        // A retired runtime commits a continuable tail as interrupted, so a
        // committed recovery can carry this class.
        DurableTailRecoveryClass::ContinuableCandidate => "continuable_candidate",
    }
}

#[cfg(any(feature = "sqlite-store", not(target_arch = "wasm32")))]
fn recovery_class_from_name(
    name: &str,
) -> Result<crate::meerkat_machine::dsl::DurableTailRecoveryClass, RuntimeStoreError> {
    use crate::meerkat_machine::dsl::DurableTailRecoveryClass;
    match name {
        "completed_candidate" => Ok(DurableTailRecoveryClass::CompletedCandidate),
        "interrupted_repairable_candidate" => {
            Ok(DurableTailRecoveryClass::InterruptedRepairableCandidate)
        }
        "ambiguous" => Ok(DurableTailRecoveryClass::Ambiguous),
        "continuable_candidate" => Ok(DurableTailRecoveryClass::ContinuableCandidate),
        other => Err(RuntimeStoreError::ReadFailed(format!(
            "unknown committed recovery class '{other}'"
        ))),
    }
}

fn recovery_disposition_name(
    disposition: crate::meerkat_machine::dsl::DurableTailRecoveryDisposition,
) -> &'static str {
    use crate::meerkat_machine::dsl::DurableTailRecoveryDisposition;
    match disposition {
        DurableTailRecoveryDisposition::RefuseRecovery => "refuse_recovery",
        DurableTailRecoveryDisposition::CommitCompleted => "commit_completed",
        DurableTailRecoveryDisposition::RepairAndCommitInterrupted => {
            "repair_and_commit_interrupted"
        }
        DurableTailRecoveryDisposition::CommitCompletedRetainInputs => {
            "commit_completed_retain_inputs"
        }
        DurableTailRecoveryDisposition::HoldIntact => "hold_intact",
        // Never committed: continuing a run writes nothing, so no committed
        // recovery names it and `recovery_disposition_from_name` refuses it.
        DurableTailRecoveryDisposition::ContinueRun => "continue_run",
        DurableTailRecoveryDisposition::OperatorRepairAndCommitInterrupted => {
            "operator_repair_and_commit_interrupted"
        }
    }
}

#[cfg(any(feature = "sqlite-store", not(target_arch = "wasm32")))]
fn recovery_disposition_from_name(
    name: &str,
) -> Result<crate::meerkat_machine::dsl::DurableTailRecoveryDisposition, RuntimeStoreError> {
    use crate::meerkat_machine::dsl::DurableTailRecoveryDisposition;
    match name {
        "refuse_recovery" => Ok(DurableTailRecoveryDisposition::RefuseRecovery),
        "commit_completed" => Ok(DurableTailRecoveryDisposition::CommitCompleted),
        "repair_and_commit_interrupted" => {
            Ok(DurableTailRecoveryDisposition::RepairAndCommitInterrupted)
        }
        "commit_completed_retain_inputs" => {
            Ok(DurableTailRecoveryDisposition::CommitCompletedRetainInputs)
        }
        "hold_intact" => Ok(DurableTailRecoveryDisposition::HoldIntact),
        "operator_repair_and_commit_interrupted" => {
            Ok(DurableTailRecoveryDisposition::OperatorRepairAndCommitInterrupted)
        }
        other => Err(RuntimeStoreError::ReadFailed(format!(
            "unknown committed recovery disposition '{other}'"
        ))),
    }
}

/// Whether a committed recovery of `class` may realize `disposition`, as the
/// generated authorization arms pair them. A retired runtime repairs a
/// continuable candidate as interrupted, and an operator repairs an ambiguous
/// one; nothing else commits those classes.
fn recovery_class_realizes_disposition(
    class: crate::meerkat_machine::dsl::DurableTailRecoveryClass,
    disposition: crate::meerkat_machine::dsl::DurableTailRecoveryDisposition,
) -> bool {
    use crate::meerkat_machine::dsl::{DurableTailRecoveryClass, DurableTailRecoveryDisposition};
    matches!(
        (class, disposition),
        (
            DurableTailRecoveryClass::CompletedCandidate,
            DurableTailRecoveryDisposition::CommitCompleted
                | DurableTailRecoveryDisposition::CommitCompletedRetainInputs
        ) | (
            DurableTailRecoveryClass::InterruptedRepairableCandidate
                | DurableTailRecoveryClass::ContinuableCandidate,
            DurableTailRecoveryDisposition::RepairAndCommitInterrupted
        ) | (
            DurableTailRecoveryClass::Ambiguous,
            DurableTailRecoveryDisposition::OperatorRepairAndCommitInterrupted
        )
    )
}

fn recovery_hash_part(hasher: &mut Sha256, label: &str, bytes: &[u8]) {
    hasher.update((label.len() as u64).to_be_bytes());
    hasher.update(label.as_bytes());
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

fn lifecycle_expected_version_token(
    lifecycle: &MachineLifecycleCommit,
) -> Result<String, RuntimeStoreError> {
    match lifecycle.expected_version() {
        Some(MachineLifecycleExpectedVersion::Missing) => Ok("missing".to_string()),
        Some(MachineLifecycleExpectedVersion::Version(version)) => {
            Ok(format!("version:{}", version.as_str()))
        }
        None => Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: "prepared-recovery".to_string(),
            detail: "recovery lifecycle commit is not fenced on an exact observed row".to_string(),
        }),
    }
}

fn recovery_sha256_token(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn is_canonical_sha256_token(token: &str) -> bool {
    let Some(hex) = token.strip_prefix("sha256:") else {
        return false;
    };
    hex.len() == 64
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Exact stored input row resolved through the durable idempotency-key index.
#[derive(Debug, Clone)]
pub struct ExactInputStateObservation {
    state: StoredInputState,
    exact_row_digest: String,
}

impl ExactInputStateObservation {
    /// Bind a decoded state to the exact bytes the store resolved.
    pub fn from_exact_stored_row(
        state: StoredInputState,
        exact_row_digest: String,
    ) -> Result<Self, RuntimeStoreError> {
        if !is_canonical_sha256_token(&exact_row_digest) {
            return Err(RuntimeStoreError::ReadFailed(format!(
                "input {} has a malformed exact-row digest",
                state.state.input_id
            )));
        }
        Ok(Self {
            state,
            exact_row_digest,
        })
    }

    /// Decoded stored input state.
    #[must_use]
    pub fn state(&self) -> &StoredInputState {
        &self.state
    }

    /// Exact digest of the backend row bytes observed with the lookup.
    #[must_use]
    pub fn exact_row_digest(&self) -> &str {
        &self.exact_row_digest
    }

    /// Consume the observation into decoded state and exact row digest.
    #[must_use]
    pub fn into_parts(self) -> (StoredInputState, String) {
        (self.state, self.exact_row_digest)
    }
}

/// Store-owned monotonic revision of one logical runtime's input-row set.
///
/// The value is opaque to recovery callers. A store mints it from its own
/// transactionally maintained generation and MUST advance that generation for
/// every insert, update, or delete of an input row for the runtime. Revision
/// zero is the canonical generation for a runtime that has never owned an
/// input row; it is still a real absence fence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RecoveryInputSetRevision(u64);

impl RecoveryInputSetRevision {
    /// Mint a revision from a store-owned monotonic generation.
    #[must_use]
    pub fn from_store_generation(generation: u64) -> Self {
        Self(generation)
    }

    /// Return the opaque generation for an exact store-side comparison.
    #[must_use]
    pub fn store_generation(self) -> u64 {
        self.0
    }
}

/// Exact, store-owned observation of every nonterminal input row that can
/// affect durable-tail recovery for one logical runtime.
///
/// Runtime-store implementations construct this value from an authoritative,
/// complete read of their persisted nonterminal-input set. Every row token
/// must be the canonical `sha256:<lowercase hex>` digest of the exact stored
/// row representation that the backend will compare in its atomic recovery
/// commit. An empty row vector is not an unproved absence: it produces a
/// domain-separated absence token scoped to `runtime_id`.
///
/// The exact set token is durable evidence of what was classified. A
/// recovery-capable backend MUST also compare [`Self::input_set_revision`]
/// against its current store-owned generation inside the transaction that
/// applies recovery. A row inserted, removed, terminalized, reopened, or
/// byte-modified after this observation must make that transaction fail with
/// [`RuntimeStoreError::RecoveryInputSetConflict`] without rescanning the set.
#[derive(Debug, Clone)]
pub struct PreparedRecoveryInputSnapshot {
    runtime_id: LogicalRuntimeId,
    input_set_revision: RecoveryInputSetRevision,
    rows: Vec<(StoredInputState, String)>,
    exact_set_token: String,
}

impl PreparedRecoveryInputSnapshot {
    /// Seal an authoritative complete set of exact nonterminal input rows.
    ///
    /// The constructor canonicalizes row order by [`InputId`], rejects
    /// duplicates, terminal rows, and non-canonical exact-row tokens, then
    /// hashes the runtime id, row count, and every `(input_id, row_token)`
    /// pair with length framing under `meerkat.recovery-input-set.v1`.
    ///
    /// This constructor validates representation, not completeness. The
    /// [`RuntimeStore`] implementation owns the obligation to select all and
    /// only persisted nonterminal rows for the supplied runtime and to observe
    /// `input_set_revision` in the same backend snapshot as those rows.
    pub fn from_exact_nonterminal_rows(
        runtime_id: LogicalRuntimeId,
        input_set_revision: RecoveryInputSetRevision,
        mut rows: Vec<(StoredInputState, String)>,
    ) -> Result<Self, RuntimeStoreError> {
        if runtime_id.0.is_empty() {
            return Err(RuntimeStoreError::ReadFailed(
                "recovery input snapshot has an empty logical runtime id".to_string(),
            ));
        }
        rows.sort_by(|(left, _), (right, _)| {
            left.state
                .input_id
                .to_string()
                .cmp(&right.state.input_id.to_string())
        });
        for (index, (state, row_token)) in rows.iter().enumerate() {
            if !input_state_is_recovery_nonterminal(state) {
                return Err(RuntimeStoreError::ReadFailed(format!(
                    "recovery input snapshot includes terminal input {}",
                    state.state.input_id
                )));
            }
            if !is_canonical_sha256_token(row_token) {
                return Err(RuntimeStoreError::ReadFailed(format!(
                    "recovery input snapshot row {} has a malformed exact-row token",
                    state.state.input_id
                )));
            }
            if index > 0 && rows[index - 1].0.state.input_id == state.state.input_id {
                return Err(RuntimeStoreError::ReadFailed(format!(
                    "recovery input snapshot repeats input {}",
                    state.state.input_id
                )));
            }
        }

        let mut hasher = Sha256::new();
        recovery_hash_part(&mut hasher, "domain", b"meerkat.recovery-input-set.v1");
        recovery_hash_part(&mut hasher, "runtime_id", runtime_id.0.as_bytes());
        recovery_hash_part(
            &mut hasher,
            "nonterminal_row_count",
            &(rows.len() as u64).to_be_bytes(),
        );
        for (state, row_token) in &rows {
            recovery_hash_part(
                &mut hasher,
                "input_id",
                state.state.input_id.to_string().as_bytes(),
            );
            recovery_hash_part(&mut hasher, "exact_row_token", row_token.as_bytes());
        }
        let exact_set_token = format!("sha256:{:x}", hasher.finalize());
        Ok(Self {
            runtime_id,
            input_set_revision,
            rows,
            exact_set_token,
        })
    }

    /// Logical runtime whose complete nonterminal set was observed.
    #[must_use]
    pub fn runtime_id(&self) -> &LogicalRuntimeId {
        &self.runtime_id
    }

    /// Store-owned input-set revision observed with the exact rows.
    #[must_use]
    pub fn input_set_revision(&self) -> RecoveryInputSetRevision {
        self.input_set_revision
    }

    /// Exact set/absence token sealed into prepared recovery evidence.
    #[must_use]
    pub fn exact_set_token(&self) -> &str {
        &self.exact_set_token
    }

    /// First apply only. Receipt inserts do not advance the input revision.
    /// Check the receipt absence required by every sealed requeue against the
    /// same locked predecessor that supplies its original run. Both lists
    /// are in canonical input-id order. A retained row has no update.
    fn verify_requeue_receipt_absence(
        &self,
        updates: &[(StoredInputState, Option<String>)],
        mut receipt_present: impl FnMut(&RunId) -> Result<bool, RuntimeStoreError>,
    ) -> Result<(), RuntimeStoreError> {
        let mut rows = self.rows.iter();
        let mut checked = HashSet::new();
        for (target, digest) in updates {
            if target.seed.phase != crate::input_state::InputLifecycleState::Queued {
                continue;
            }
            let conflict = || RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: self.runtime_id.to_string(),
                detail: format!(
                    "recovery requeue lost its exact receipt-free predecessor for input {}",
                    target.state.input_id
                ),
            };
            let (source, token) = rows
                .find(|(row, _)| row.state.input_id == target.state.input_id)
                .ok_or_else(conflict)?;
            let run = source.seed.last_run_id.as_ref().ok_or_else(conflict)?;
            if digest.as_ref() != Some(token) || (checked.insert(run) && receipt_present(run)?) {
                return Err(conflict());
            }
        }
        Ok(())
    }

    /// Consume the snapshot into canonical rows, store revision, and exact
    /// set/absence token.
    #[must_use]
    pub fn into_parts(
        self,
    ) -> (
        Vec<(StoredInputState, String)>,
        RecoveryInputSetRevision,
        String,
    ) {
        (self.rows, self.input_set_revision, self.exact_set_token)
    }
}

/// Why the store refuses a recovery delete of an input row
/// ([`RuntimeStoreError::RecoveryInputDeleteRefused`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RecoveryInputDeleteRefusal {
    /// The row's phase is terminal (consumed, superseded, coalesced or
    /// abandoned): it is the input's record, and its idempotency key keeps
    /// answering for it. A cold recovery never names such a row: it draws
    /// its deletes from the nonterminal set, by the same predicate.
    TerminalRow,
    /// The row's durability is not ephemeral: durable, derived, or not
    /// recorded.
    NotEphemeral,
}

impl std::fmt::Display for RecoveryInputDeleteRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::TerminalRow => "the row is terminal",
            Self::NotEphemeral => "the row's durability is not ephemeral",
        })
    }
}

/// The store's own rule for a recovery delete, applied to the row as it is
/// stored, after the predecessor digest matched: only an unfinished row of
/// ephemeral durability is deleted. Every store backend applies it before it
/// removes a row, so that a durable or terminal row is kept by the store
/// itself and not only because the one producer of the delete never names
/// one.
///
/// The two tests are the cold recovery's own. "Unfinished" is
/// `input_state_is_recovery_nonterminal`, the predicate that selects the
/// rows a recovery classifies (and its SQL twin for the stored index), and
/// "ephemeral" is the stored durability the generated classifier reads, which
/// answers discard for `Ephemeral` only. So a cold start is never refused
/// for a row its own classification discards: a refusal means a delete was
/// produced some other way.
pub fn refuse_recovery_delete_of_a_kept_input_row(
    runtime_id: &LogicalRuntimeId,
    current: &StoredInputState,
) -> Result<(), RuntimeStoreError> {
    let refusal = if !input_state_is_recovery_nonterminal(current) {
        RecoveryInputDeleteRefusal::TerminalRow
    } else if current.state.durability != Some(crate::input::InputDurability::Ephemeral) {
        RecoveryInputDeleteRefusal::NotEphemeral
    } else {
        return Ok(());
    };
    Err(RuntimeStoreError::RecoveryInputDeleteRefused {
        runtime_id: runtime_id.to_string(),
        input_id: current.state.input_id.to_string(),
        refusal,
    })
}

/// Exact predecessor authority for deleting one recovery-discarded input row.
///
/// Construction is crate-owned by the generated recovery path. Public store
/// implementations can inspect the values but callers cannot turn omission
/// from a target image into delete authority.
#[derive(Debug, Clone)]
pub struct PreparedRecoveryInputDelete {
    input_id: InputId,
    expected_row_digest: String,
}

impl PreparedRecoveryInputDelete {
    pub(crate) fn from_exact_observation(
        input_id: InputId,
        expected_row_digest: String,
    ) -> Result<Self, RuntimeStoreError> {
        if !is_canonical_sha256_token(&expected_row_digest) {
            return Err(RuntimeStoreError::InvalidInputStateBatchCas {
                reason: format!(
                    "recovery delete for input {input_id} has a malformed predecessor digest"
                ),
            });
        }
        Ok(Self {
            input_id,
            expected_row_digest,
        })
    }

    /// Input row removed by the machine-authorized recovery disposition.
    #[must_use]
    pub fn input_id(&self) -> &InputId {
        &self.input_id
    }

    /// Exact digest of the predecessor bytes the delete must match.
    #[must_use]
    pub fn expected_row_digest(&self) -> &str {
        &self.expected_row_digest
    }
}

/// One machine-authorized mutation in a cold-recovery input boundary.
#[derive(Debug, Clone)]
pub enum RecoveryInputStateMutation {
    /// Retained input row normalized to its recovered machine image.
    Upsert(InputStatePersistenceRecord),
    /// Ephemeral/discarded input row removed under exact predecessor authority.
    Delete(PreparedRecoveryInputDelete),
}

impl RecoveryInputStateMutation {
    /// Prepare an exact delete from the row digest returned by the recovery
    /// snapshot. Crate-owned because only the generated recovery classifier
    /// can authorize the discard disposition.
    pub(crate) fn delete(
        input_id: InputId,
        expected_row_digest: String,
    ) -> Result<Self, RuntimeStoreError> {
        PreparedRecoveryInputDelete::from_exact_observation(input_id, expected_row_digest)
            .map(Self::Delete)
    }
}

/// One recovery input mutation paired with the exact serialized target and
/// predecessor digest that authorize it.
///
/// `InputStatePersistenceRecord` intentionally does not implement equality:
/// equality here is defined by the exact durable bytes and CAS predecessor
/// sealed into the recovery witness.
#[derive(Debug, Clone)]
struct PreparedRecoveryInputUpdate {
    record: InputStatePersistenceRecord,
    input_id: InputId,
    expected_row_digest: String,
    target_bytes: Vec<u8>,
}

impl PartialEq for PreparedRecoveryInputUpdate {
    fn eq(&self, other: &Self) -> bool {
        self.input_id == other.input_id
            && self.expected_row_digest == other.expected_row_digest
            && self.target_bytes == other.target_bytes
    }
}

impl Eq for PreparedRecoveryInputUpdate {}

impl PreparedRecoveryInputUpdate {
    fn seal(record: InputStatePersistenceRecord) -> Result<Self, String> {
        let input_id = record.as_stored().state.input_id.clone();
        let expected_row_digest = record
            .expected_row_digest()
            .ok_or_else(|| {
                format!("recovery input {input_id} is not fenced on an exact predecessor row")
            })?
            .to_string();
        if !is_canonical_sha256_token(&expected_row_digest) {
            return Err(format!(
                "recovery input {input_id} has a malformed predecessor digest"
            ));
        }
        let target_bytes = serde_json::to_vec(record.as_stored()).map_err(|error| {
            format!("failed to encode exact recovery input target {input_id}: {error}")
        })?;
        Ok(Self {
            record,
            input_id,
            expected_row_digest,
            target_bytes,
        })
    }

    #[cfg(any(feature = "sqlite-store", not(target_arch = "wasm32")))]
    fn decode(
        input_id: InputId,
        expected_row_digest: String,
        target_bytes: Vec<u8>,
    ) -> Result<Self, String> {
        if !is_canonical_sha256_token(&expected_row_digest) {
            return Err(format!(
                "recovery input {input_id} has a malformed predecessor digest"
            ));
        }
        if target_bytes.is_empty() {
            return Err(format!(
                "recovery input {input_id} has an empty serialized target"
            ));
        }
        let bundle: StoredInputState = serde_json::from_slice(&target_bytes)
            .map_err(|error| format!("recovery input {input_id} target is invalid: {error}"))?;
        if bundle.state.input_id != input_id {
            return Err(format!(
                "recovery input target {} differs from sealed input {input_id}",
                bundle.state.input_id
            ));
        }
        let canonical_target_bytes = serde_json::to_vec(&bundle).map_err(|error| {
            format!("failed to canonicalize recovery input target {input_id}: {error}")
        })?;
        if canonical_target_bytes != target_bytes {
            return Err(format!(
                "recovery input {input_id} target is not in its canonical serialized form"
            ));
        }
        let record = InputStatePersistenceRecord::from_machine_snapshot(bundle)
            .map_err(|error| {
                format!("recovery input {input_id} target is not machine-authorized: {error}")
            })?
            .with_expected_row_digest(expected_row_digest.clone());
        Ok(Self {
            record,
            input_id,
            expected_row_digest,
            target_bytes,
        })
    }
}

#[derive(Debug)]
pub(crate) enum PreparedRecoveryInputStateMutation {
    Upsert {
        replacement: StoredInputState,
        expected_row_digest: String,
    },
    Delete {
        input_id: InputId,
        expected_row_digest: String,
    },
}

impl PreparedRecoveryInputStateMutation {
    pub(crate) fn input_id(&self) -> &InputId {
        match self {
            Self::Upsert { replacement, .. } => &replacement.state.input_id,
            Self::Delete { input_id, .. } => input_id,
        }
    }

    pub(crate) fn expected_row_digest(&self) -> &str {
        match self {
            Self::Upsert {
                expected_row_digest,
                ..
            }
            | Self::Delete {
                expected_row_digest,
                ..
            } => expected_row_digest,
        }
    }
}

/// Prepare an unbounded recovery input mutation set in canonical key order.
///
/// Recovery is scoped by the store-owned input-set revision rather than the
/// ordinary directed-terminal batch limit. Every target still carries an
/// exact predecessor-row digest, and duplicate identities are rejected.
pub(crate) fn prepare_recovery_input_state_mutations(
    mutations: &[RecoveryInputStateMutation],
) -> Result<Vec<PreparedRecoveryInputStateMutation>, RuntimeStoreError> {
    let mut prepared = mutations
        .iter()
        .cloned()
        .map(|mutation| match mutation {
            RecoveryInputStateMutation::Upsert(record) => {
                let update = PreparedRecoveryInputUpdate::seal(record)
                    .map_err(|reason| RuntimeStoreError::InvalidInputStateBatchCas { reason })?;
                Ok(PreparedRecoveryInputStateMutation::Upsert {
                    replacement: update.record.clone_stored(),
                    expected_row_digest: update.expected_row_digest,
                })
            }
            RecoveryInputStateMutation::Delete(delete) => {
                if !is_canonical_sha256_token(&delete.expected_row_digest) {
                    return Err(RuntimeStoreError::InvalidInputStateBatchCas {
                        reason: format!(
                            "recovery delete for input {} has a malformed predecessor digest",
                            delete.input_id
                        ),
                    });
                }
                Ok(PreparedRecoveryInputStateMutation::Delete {
                    input_id: delete.input_id,
                    expected_row_digest: delete.expected_row_digest,
                })
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    prepared.sort_by(|left, right| {
        left.input_id()
            .to_string()
            .cmp(&right.input_id().to_string())
    });
    if prepared
        .windows(2)
        .any(|pair| pair[0].input_id() == pair[1].input_id())
    {
        return Err(RuntimeStoreError::InvalidInputStateBatchCas {
            reason: "recovery input mutations must have unique input ids".to_string(),
        });
    }
    Ok(prepared)
}

fn validate_recovery_input_update_order(
    input_updates: &[PreparedRecoveryInputUpdate],
) -> Result<(), String> {
    if input_updates
        .windows(2)
        .any(|window| window[0].input_id.0 >= window[1].input_id.0)
    {
        return Err(
            "recovery input updates must have unique input ids in canonical order".to_string(),
        );
    }
    Ok(())
}

/// Exact store-issued authority transition sealed into one recovery witness.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PreparedRecoverySessionAuthority {
    WholeBlob {
        base_store_revision: u64,
        base_blob_sha256: String,
        provisional_candidate_blob_sha256: String,
        provisional_candidate_sequence: u64,
        recovered_blob_sha256: String,
    },
    HeadCanonical {
        committed_store_revision: u64,
        committed_head_token: String,
        physical_store_revision: u64,
        physical_head_token: String,
        recovered_head_token: String,
    },
}

/// Machine-authorized recovery evidence sealed to one exact recovered
/// document, receipt, lifecycle target, complete predecessor nonterminal
/// input-set/absence token, and canonically ordered input-update set.
///
/// Fields are private and construction is crate-only. Store implementations
/// may inspect the paired values but cannot mint a recovery classification or
/// replace any one proof independently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedRecoveryEvidence {
    session_id: meerkat_core::types::SessionId,
    candidate_id: String,
    candidate_run_id: RunId,
    class: crate::meerkat_machine::dsl::DurableTailRecoveryClass,
    disposition: crate::meerkat_machine::dsl::DurableTailRecoveryDisposition,
    session_authority: PreparedRecoverySessionAuthority,
    receipt_digest_enrichments: Vec<PreparedRecoveryReceiptDigestEnrichment>,
    predecessor_nonterminal_input_set_revision: RecoveryInputSetRevision,
    predecessor_nonterminal_input_set_token: String,
    input_updates: Vec<PreparedRecoveryInputUpdate>,
    lifecycle_target_token: String,
    lifecycle_target_bytes: Vec<u8>,
    exact_witness: String,
}

impl PreparedRecoveryEvidence {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn seal_head_canonical(
        recovered: &meerkat_core::Session,
        document: &BoundSessionCommit,
        session_id: meerkat_core::types::SessionId,
        candidate_id: String,
        candidate_run_id: RunId,
        class: crate::meerkat_machine::dsl::DurableTailRecoveryClass,
        disposition: crate::meerkat_machine::dsl::DurableTailRecoveryDisposition,
        committed_store_revision: u64,
        committed_head_token: String,
        physical_store_revision: u64,
        physical_head_token: String,
        recovered_head_token: String,
        receipt_digest_enrichments: Vec<PreparedRecoveryReceiptDigestEnrichment>,
        predecessor_nonterminal_input_set_revision: RecoveryInputSetRevision,
        predecessor_nonterminal_input_set_token: String,
        input_updates: Vec<InputStatePersistenceRecord>,
        receipt: &RunBoundaryReceipt,
        lifecycle: &MachineLifecycleCommit,
    ) -> Result<Self, RuntimeStoreError> {
        let conflict = |detail: String| RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: session_id.to_string(),
            detail,
        };
        if candidate_id.is_empty()
            || committed_store_revision == 0
            || physical_store_revision <= committed_store_revision
            || committed_head_token.is_empty()
            || physical_head_token.is_empty()
            || recovered_head_token.is_empty()
            || committed_head_token == physical_head_token
            || !is_canonical_sha256_token(&predecessor_nonterminal_input_set_token)
        {
            return Err(conflict(
                "prepared recovery contains an invalid store-issued authority transition"
                    .to_string(),
            ));
        }
        let valid_disposition = recovery_class_realizes_disposition(class, disposition);
        if !valid_disposition {
            return Err(conflict(format!(
                "recovery class {} cannot realize disposition {}",
                recovery_class_name(class),
                recovery_disposition_name(disposition)
            )));
        }

        if recovered.id() != &session_id {
            return Err(conflict(format!(
                "prepared recovery document belongs to {}, not {session_id}",
                recovered.id()
            )));
        }
        let head_boundary = document.head_canonical().ok_or_else(|| {
            conflict("prepared recovery has no sealed head-canonical mutation".to_string())
        })?;
        let successor_head = head_boundary.mutation().successor_head();
        let recovered_message_count = u64::try_from(recovered.messages().len()).map_err(|_| {
            conflict("recovered document message count exceeds u64 authority".to_string())
        })?;
        let conversation_digest = recovered.transcript_content_digest().map_err(|error| {
            conflict(format!(
                "failed to derive recovered conversation digest: {error}"
            ))
        })?;
        let metadata_matches =
            successor_head
                .matches_session_metadata(recovered)
                .map_err(|error| {
                    conflict(format!(
                        "failed to compare recovered document metadata authority: {error}"
                    ))
                })?;
        if &successor_head.id != recovered.id()
            || successor_head.version != recovered.persisted_envelope_version()
            || successor_head.head_revision != conversation_digest
            || successor_head.message_count != recovered_message_count
            || successor_head.created_at != recovered.created_at()
            || successor_head.updated_at != recovered.updated_at()
            || successor_head.usage != recovered.total_usage()
            || !metadata_matches
        {
            return Err(conflict(
                "prepared recovered head differs from the exact recovered document".to_string(),
            ));
        }
        let derived_recovered_head_token = meerkat_core::session_head_cas_token(successor_head)
            .map_err(|error| {
                conflict(format!(
                    "failed to derive recovered HeadCanonical token: {error}"
                ))
            })?;
        if derived_recovered_head_token != recovered_head_token {
            return Err(conflict(
                "prepared recovered head differs from the sealed successor token".to_string(),
            ));
        }
        if receipt.run_id != candidate_run_id || receipt.message_count != recovered.messages().len()
        {
            return Err(conflict(
                "recovery receipt does not bind the candidate run and exact message count"
                    .to_string(),
            ));
        }
        if receipt.conversation_digest.as_deref() != Some(conversation_digest.as_str()) {
            return Err(conflict(
                "recovery receipt does not bind the exact recovered conversation".to_string(),
            ));
        }
        let mut previous_enrichment_sequence = None;
        for enrichment in &receipt_digest_enrichments {
            let original = enrichment.original_receipt();
            if original.run_id != candidate_run_id
                || original.conversation_digest.is_some()
                || previous_enrichment_sequence
                    .is_some_and(|previous| original.sequence <= previous)
                || original.message_count > recovered.messages().len()
            {
                return Err(conflict(
                    "prepared recovery receipt enrichment has an invalid run, sequence, count, or pre-migration shape"
                        .to_string(),
                ));
            }
            let derived = recovered
                .transcript_prefix_digest(original.message_count)
                .map_err(|error| {
                    conflict(format!(
                        "failed to verify recovery receipt enrichment prefix: {error}"
                    ))
                })?;
            if derived != enrichment.derived_conversation_digest()
                || enrichment.original_exact_row_token().is_empty()
            {
                return Err(conflict(
                    "prepared recovery receipt enrichment differs from the exact recovered transcript prefix"
                        .to_string(),
                ));
            }
            previous_enrichment_sequence = Some(original.sequence);
        }

        let input_updates = input_updates
            .into_iter()
            .map(PreparedRecoveryInputUpdate::seal)
            .collect::<Result<Vec<_>, _>>()
            .map_err(&conflict)?;
        validate_recovery_input_update_order(&input_updates).map_err(&conflict)?;
        let lifecycle_target_bytes = lifecycle.store_record().encode()?;
        let lifecycle_target_token = recovery_sha256_token(&lifecycle_target_bytes);
        // The expected version is a first-apply fence, not outcome identity:
        // after a successful commit the exact lifecycle target has a new row
        // version. Require the fence to exist, but do not bake that transient
        // predecessor token into the durable retry witness.
        let _ = lifecycle_expected_version_token(lifecycle)?;
        let session_authority = PreparedRecoverySessionAuthority::HeadCanonical {
            committed_store_revision,
            committed_head_token,
            physical_store_revision,
            physical_head_token,
            recovered_head_token,
        };

        let mut evidence = Self {
            session_id,
            candidate_id,
            candidate_run_id,
            class,
            disposition,
            session_authority,
            receipt_digest_enrichments,
            predecessor_nonterminal_input_set_revision,
            predecessor_nonterminal_input_set_token,
            input_updates,
            lifecycle_target_token,
            lifecycle_target_bytes,
            exact_witness: String::new(),
        };
        evidence.exact_witness = evidence.compute_exact_witness(receipt).map_err(|error| {
            RuntimeStoreError::WriteFailed(format!(
                "failed to encode exact recovery witness: {error}"
            ))
        })?;
        evidence.verify_head_canonical_boundary(document, receipt)?;
        Ok(evidence)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn seal_whole_blob(
        recovered: &meerkat_core::Session,
        repaired_document: Option<&BoundSessionCommit>,
        session_id: meerkat_core::types::SessionId,
        candidate_id: String,
        candidate_run_id: RunId,
        class: crate::meerkat_machine::dsl::DurableTailRecoveryClass,
        disposition: crate::meerkat_machine::dsl::DurableTailRecoveryDisposition,
        base_store_revision: u64,
        base_blob_sha256: String,
        provisional_candidate_blob_sha256: String,
        provisional_candidate_sequence: u64,
        recovered_blob_sha256: String,
        receipt_digest_enrichments: Vec<PreparedRecoveryReceiptDigestEnrichment>,
        predecessor_nonterminal_input_set_revision: RecoveryInputSetRevision,
        predecessor_nonterminal_input_set_token: String,
        input_updates: Vec<InputStatePersistenceRecord>,
        receipt: &RunBoundaryReceipt,
        lifecycle: &MachineLifecycleCommit,
    ) -> Result<Self, RuntimeStoreError> {
        let conflict = |detail: String| RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: session_id.to_string(),
            detail,
        };
        if candidate_id.is_empty()
            || base_store_revision == 0
            || base_blob_sha256.is_empty()
            || provisional_candidate_blob_sha256.is_empty()
            || provisional_candidate_sequence == 0
            || recovered_blob_sha256.is_empty()
            || !is_canonical_sha256_token(&predecessor_nonterminal_input_set_token)
        {
            return Err(conflict(
                "prepared WholeBlob recovery contains an invalid store-issued authority transition"
                    .to_string(),
            ));
        }
        if recovered.id() != &session_id {
            return Err(conflict(format!(
                "prepared recovery document belongs to {}, not {session_id}",
                recovered.id()
            )));
        }
        let valid_disposition = recovery_class_realizes_disposition(class, disposition);
        if !valid_disposition {
            return Err(conflict(format!(
                "recovery class {} cannot realize disposition {}",
                recovery_class_name(class),
                recovery_disposition_name(disposition)
            )));
        }
        // The pairing above admits exactly the committing dispositions; each
        // either promotes the exact candidate or installs a repaired artifact.
        match disposition {
            crate::meerkat_machine::dsl::DurableTailRecoveryDisposition::CommitCompleted
            | crate::meerkat_machine::dsl::DurableTailRecoveryDisposition::CommitCompletedRetainInputs => {
                if recovered_blob_sha256 != provisional_candidate_blob_sha256
                    || repaired_document.is_some()
                {
                    return Err(conflict(
                        "completed WholeBlob recovery must promote the exact provisional candidate without a repaired artifact"
                            .to_string(),
                    ));
                }
            }
            crate::meerkat_machine::dsl::DurableTailRecoveryDisposition::RepairAndCommitInterrupted
            | crate::meerkat_machine::dsl::DurableTailRecoveryDisposition::OperatorRepairAndCommitInterrupted => {
                if recovered_blob_sha256 == provisional_candidate_blob_sha256 {
                    return Err(conflict(
                        "interrupted WholeBlob recovery must install a distinct repaired artifact"
                            .to_string(),
                    ));
                }
                let document = repaired_document.ok_or_else(|| {
                    conflict(
                        "interrupted WholeBlob recovery has no sealed repaired artifact"
                            .to_string(),
                    )
                })?;
                if document.head_canonical().is_some() {
                    return Err(conflict(
                        "WholeBlob recovery unexpectedly carries a HeadCanonical mutation"
                            .to_string(),
                    ));
                }
                let artifact = document.whole_blob_artifact().map_err(|error| {
                    conflict(format!(
                        "failed to materialize recovered WholeBlob artifact: {error}"
                    ))
                })?;
                if artifact.row_sha256_token() != recovered_blob_sha256 {
                    return Err(conflict(
                        "recovered WholeBlob bytes differ from the sealed successor digest"
                            .to_string(),
                    ));
                }
            }
            crate::meerkat_machine::dsl::DurableTailRecoveryDisposition::RefuseRecovery
            | crate::meerkat_machine::dsl::DurableTailRecoveryDisposition::HoldIntact
            | crate::meerkat_machine::dsl::DurableTailRecoveryDisposition::ContinueRun => {
                return Err(conflict(format!(
                    "WholeBlob recovery cannot seal the non-committing disposition {}",
                    recovery_disposition_name(disposition)
                )));
            }
        }
        if receipt.run_id != candidate_run_id || receipt.message_count != recovered.messages().len()
        {
            return Err(conflict(
                "recovery receipt does not bind the candidate run and exact message count"
                    .to_string(),
            ));
        }
        let conversation_digest = recovered.transcript_content_digest().map_err(|error| {
            conflict(format!(
                "failed to derive recovered conversation digest: {error}"
            ))
        })?;
        if receipt.conversation_digest.as_deref() != Some(conversation_digest.as_str()) {
            return Err(conflict(
                "recovery receipt does not bind the exact recovered conversation".to_string(),
            ));
        }
        let mut previous_enrichment_sequence = None;
        for enrichment in &receipt_digest_enrichments {
            let original = enrichment.original_receipt();
            if original.run_id != candidate_run_id
                || original.conversation_digest.is_some()
                || previous_enrichment_sequence
                    .is_some_and(|previous| original.sequence <= previous)
                || original.message_count > recovered.messages().len()
            {
                return Err(conflict(
                    "prepared recovery receipt enrichment has an invalid run, sequence, count, or pre-migration shape"
                        .to_string(),
                ));
            }
            let derived = recovered
                .transcript_prefix_digest(original.message_count)
                .map_err(|error| {
                    conflict(format!(
                        "failed to verify recovery receipt enrichment prefix: {error}"
                    ))
                })?;
            if derived != enrichment.derived_conversation_digest()
                || enrichment.original_exact_row_token().is_empty()
            {
                return Err(conflict(
                    "prepared recovery receipt enrichment differs from the exact recovered transcript prefix"
                        .to_string(),
                ));
            }
            previous_enrichment_sequence = Some(original.sequence);
        }
        let input_updates = input_updates
            .into_iter()
            .map(PreparedRecoveryInputUpdate::seal)
            .collect::<Result<Vec<_>, _>>()
            .map_err(&conflict)?;
        validate_recovery_input_update_order(&input_updates).map_err(&conflict)?;
        let lifecycle_target_bytes = lifecycle.store_record().encode()?;
        let lifecycle_target_token = recovery_sha256_token(&lifecycle_target_bytes);
        let _ = lifecycle_expected_version_token(lifecycle)?;
        let mut evidence = Self {
            session_id,
            candidate_id,
            candidate_run_id,
            class,
            disposition,
            session_authority: PreparedRecoverySessionAuthority::WholeBlob {
                base_store_revision,
                base_blob_sha256,
                provisional_candidate_blob_sha256,
                provisional_candidate_sequence,
                recovered_blob_sha256,
            },
            receipt_digest_enrichments,
            predecessor_nonterminal_input_set_revision,
            predecessor_nonterminal_input_set_token,
            input_updates,
            lifecycle_target_token,
            lifecycle_target_bytes,
            exact_witness: String::new(),
        };
        evidence.exact_witness = evidence.compute_exact_witness(receipt).map_err(|error| {
            RuntimeStoreError::WriteFailed(format!(
                "failed to encode exact recovery witness: {error}"
            ))
        })?;
        Ok(evidence)
    }

    fn compute_exact_witness(
        &self,
        receipt: &RunBoundaryReceipt,
    ) -> Result<String, serde_json::Error> {
        let receipt_json = serde_json::to_vec(receipt)?;
        let mut hasher = Sha256::new();
        recovery_hash_part(
            &mut hasher,
            "domain",
            b"meerkat.prepared-recovery-evidence.v6",
        );
        recovery_hash_part(
            &mut hasher,
            "session_id",
            self.session_id.to_string().as_bytes(),
        );
        recovery_hash_part(&mut hasher, "candidate_id", self.candidate_id.as_bytes());
        recovery_hash_part(
            &mut hasher,
            "candidate_run_id",
            self.candidate_run_id.to_string().as_bytes(),
        );
        recovery_hash_part(
            &mut hasher,
            "class",
            recovery_class_name(self.class).as_bytes(),
        );
        recovery_hash_part(
            &mut hasher,
            "disposition",
            recovery_disposition_name(self.disposition).as_bytes(),
        );
        match &self.session_authority {
            PreparedRecoverySessionAuthority::WholeBlob {
                base_store_revision,
                base_blob_sha256,
                provisional_candidate_blob_sha256,
                provisional_candidate_sequence,
                recovered_blob_sha256,
            } => {
                recovery_hash_part(&mut hasher, "profile", b"whole_blob_v1");
                recovery_hash_part(
                    &mut hasher,
                    "base_store_revision",
                    &base_store_revision.to_be_bytes(),
                );
                recovery_hash_part(&mut hasher, "base_blob_sha256", base_blob_sha256.as_bytes());
                recovery_hash_part(
                    &mut hasher,
                    "provisional_candidate_blob_sha256",
                    provisional_candidate_blob_sha256.as_bytes(),
                );
                recovery_hash_part(
                    &mut hasher,
                    "provisional_candidate_sequence",
                    &provisional_candidate_sequence.to_be_bytes(),
                );
                recovery_hash_part(
                    &mut hasher,
                    "recovered_blob_sha256",
                    recovered_blob_sha256.as_bytes(),
                );
            }
            PreparedRecoverySessionAuthority::HeadCanonical {
                committed_store_revision,
                committed_head_token,
                physical_store_revision,
                physical_head_token,
                recovered_head_token,
            } => {
                recovery_hash_part(&mut hasher, "profile", b"head_canonical_v1");
                recovery_hash_part(
                    &mut hasher,
                    "committed_store_revision",
                    &committed_store_revision.to_be_bytes(),
                );
                recovery_hash_part(
                    &mut hasher,
                    "committed_head_token",
                    committed_head_token.as_bytes(),
                );
                recovery_hash_part(
                    &mut hasher,
                    "physical_store_revision",
                    &physical_store_revision.to_be_bytes(),
                );
                recovery_hash_part(
                    &mut hasher,
                    "physical_head_token",
                    physical_head_token.as_bytes(),
                );
                recovery_hash_part(
                    &mut hasher,
                    "recovered_head_token",
                    recovered_head_token.as_bytes(),
                );
            }
        }
        recovery_hash_part(
            &mut hasher,
            "receipt_digest_enrichment_count",
            &(self.receipt_digest_enrichments.len() as u64).to_be_bytes(),
        );
        for enrichment in &self.receipt_digest_enrichments {
            let original_json = serde_json::to_vec(enrichment.original_receipt())?;
            recovery_hash_part(
                &mut hasher,
                "receipt_digest_enrichment_original",
                &original_json,
            );
            recovery_hash_part(
                &mut hasher,
                "receipt_digest_enrichment_original_token",
                enrichment.original_exact_row_token().as_bytes(),
            );
            recovery_hash_part(
                &mut hasher,
                "receipt_digest_enrichment_derived_digest",
                enrichment.derived_conversation_digest().as_bytes(),
            );
        }
        recovery_hash_part(
            &mut hasher,
            "predecessor_nonterminal_input_set_revision",
            &self
                .predecessor_nonterminal_input_set_revision
                .store_generation()
                .to_be_bytes(),
        );
        recovery_hash_part(
            &mut hasher,
            "predecessor_nonterminal_input_set_token",
            self.predecessor_nonterminal_input_set_token.as_bytes(),
        );
        recovery_hash_part(
            &mut hasher,
            "input_update_count",
            &(self.input_updates.len() as u64).to_be_bytes(),
        );
        for input_update in &self.input_updates {
            recovery_hash_part(
                &mut hasher,
                "input_update_id",
                input_update.input_id.to_string().as_bytes(),
            );
            recovery_hash_part(
                &mut hasher,
                "input_update_expected_row_digest",
                input_update.expected_row_digest.as_bytes(),
            );
            recovery_hash_part(
                &mut hasher,
                "input_update_target",
                &input_update.target_bytes,
            );
        }
        recovery_hash_part(&mut hasher, "receipt", &receipt_json);
        recovery_hash_part(
            &mut hasher,
            "lifecycle_target_token",
            self.lifecycle_target_token.as_bytes(),
        );
        recovery_hash_part(
            &mut hasher,
            "lifecycle_target",
            &self.lifecycle_target_bytes,
        );
        Ok(format!("sha256:{:x}", hasher.finalize()))
    }

    pub(crate) fn verify_head_canonical_boundary(
        &self,
        document: &BoundSessionCommit,
        receipt: &RunBoundaryReceipt,
    ) -> Result<(), RuntimeStoreError> {
        let conflict = |detail: String| RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: self.session_id.to_string(),
            detail,
        };
        let boundary = document.head_canonical().ok_or_else(|| {
            conflict("prepared recovery has no sealed head-canonical mutation".to_string())
        })?;
        let PreparedRecoverySessionAuthority::HeadCanonical {
            physical_head_token,
            recovered_head_token,
            ..
        } = &self.session_authority
        else {
            return Err(conflict(
                "WholeBlob recovery evidence cannot authorize a HeadCanonical mutation".to_string(),
            ));
        };
        let mutation = boundary.mutation();
        if mutation.session_id() != &self.session_id
            || mutation.predecessor_head_token() != Some(physical_head_token.as_str())
        {
            return Err(conflict(
                "prepared recovery head mutation differs from sealed source/successor authority"
                    .to_string(),
            ));
        }
        let successor = mutation.successor_head();
        let successor_token = meerkat_core::session_head_cas_token(successor).map_err(|error| {
            conflict(format!(
                "prepared recovery successor token is invalid: {error}"
            ))
        })?;
        let receipt_count = u64::try_from(receipt.message_count).map_err(|_| {
            conflict("recovery receipt message count does not fit head authority".to_string())
        })?;
        if successor_token != *recovered_head_token
            || successor.message_count != receipt_count
            || receipt.conversation_digest.as_deref() != Some(successor.head_revision.as_str())
        {
            return Err(conflict(
                "prepared recovery head does not bind the receipt's exact transcript".to_string(),
            ));
        }
        Ok(())
    }

    pub(crate) fn verify_input_updates(
        &self,
        input_updates: &[InputStatePersistenceRecord],
    ) -> Result<(), RuntimeStoreError> {
        let conflict = |detail: String| RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: self.session_id.to_string(),
            detail,
        };
        let input_updates = input_updates
            .iter()
            .cloned()
            .map(PreparedRecoveryInputUpdate::seal)
            .collect::<Result<Vec<_>, _>>()
            .map_err(&conflict)?;
        validate_recovery_input_update_order(&input_updates).map_err(&conflict)?;
        if input_updates != self.input_updates {
            return Err(conflict(
                "recovery input effects differ from sealed evidence".to_string(),
            ));
        }
        Ok(())
    }

    pub(crate) fn verify_request_effects(
        &self,
        receipt: &RunBoundaryReceipt,
        lifecycle: &MachineLifecycleCommit,
    ) -> Result<(), RuntimeStoreError> {
        let conflict = |detail: String| RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: self.session_id.to_string(),
            detail,
        };
        // The predecessor version remains a first-apply fence. The target
        // bytes, not that transient predecessor token, define retry identity.
        let _ = lifecycle_expected_version_token(lifecycle)?;
        let lifecycle_target_bytes = lifecycle.store_record().encode()?;
        let lifecycle_target_token = recovery_sha256_token(&lifecycle_target_bytes);
        if lifecycle_target_token != self.lifecycle_target_token
            || lifecycle_target_bytes != self.lifecycle_target_bytes
        {
            return Err(conflict(
                "recovery lifecycle target differs from sealed evidence".to_string(),
            ));
        }
        let exact_witness = self.compute_exact_witness(receipt).map_err(|error| {
            RuntimeStoreError::WriteFailed(format!(
                "failed to re-encode exact recovery witness: {error}"
            ))
        })?;
        if exact_witness != self.exact_witness {
            return Err(conflict(
                "recovery receipt or sealed effects differ from exact evidence".to_string(),
            ));
        }
        Ok(())
    }

    pub(crate) fn cloned_input_updates(&self) -> Vec<InputStatePersistenceRecord> {
        self.input_updates
            .iter()
            .map(|input_update| input_update.record.clone())
            .collect()
    }

    pub(crate) fn session_id(&self) -> &meerkat_core::types::SessionId {
        &self.session_id
    }

    pub(crate) fn candidate_id(&self) -> &str {
        &self.candidate_id
    }

    pub(crate) fn candidate_run_id(&self) -> &RunId {
        &self.candidate_run_id
    }

    pub(crate) fn disposition(
        &self,
    ) -> crate::meerkat_machine::dsl::DurableTailRecoveryDisposition {
        self.disposition
    }

    #[cfg(feature = "sqlite-store")]
    pub(crate) fn head_canonical_authority_transition(
        &self,
    ) -> Option<(u64, &str, u64, &str, &str)> {
        match &self.session_authority {
            PreparedRecoverySessionAuthority::HeadCanonical {
                committed_store_revision,
                committed_head_token,
                physical_store_revision,
                physical_head_token,
                recovered_head_token,
            } => Some((
                *committed_store_revision,
                committed_head_token,
                *physical_store_revision,
                physical_head_token,
                recovered_head_token,
            )),
            PreparedRecoverySessionAuthority::WholeBlob { .. } => None,
        }
    }

    pub(crate) fn whole_blob_authority_transition(&self) -> Option<(u64, &str, &str, u64, &str)> {
        match &self.session_authority {
            PreparedRecoverySessionAuthority::WholeBlob {
                base_store_revision,
                base_blob_sha256,
                provisional_candidate_blob_sha256,
                provisional_candidate_sequence,
                recovered_blob_sha256,
            } => Some((
                *base_store_revision,
                base_blob_sha256,
                provisional_candidate_blob_sha256,
                *provisional_candidate_sequence,
                recovered_blob_sha256,
            )),
            PreparedRecoverySessionAuthority::HeadCanonical { .. } => None,
        }
    }

    pub(crate) fn receipt_digest_enrichments(&self) -> &[PreparedRecoveryReceiptDigestEnrichment] {
        &self.receipt_digest_enrichments
    }

    pub(crate) fn predecessor_nonterminal_input_set_token(&self) -> &str {
        &self.predecessor_nonterminal_input_set_token
    }

    pub(crate) fn predecessor_nonterminal_input_set_revision(&self) -> RecoveryInputSetRevision {
        self.predecessor_nonterminal_input_set_revision
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg(any(feature = "sqlite-store", not(target_arch = "wasm32")))]
struct CommittedRecoveryReceiptDigestEnrichmentWire {
    original_receipt: RunBoundaryReceipt,
    original_exact_row_token: String,
    derived_conversation_digest: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg(any(feature = "sqlite-store", not(target_arch = "wasm32")))]
struct CommittedRecoveryInputUpdateWire {
    input_id: InputId,
    expected_row_digest: String,
    target_bytes: Vec<u8>,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "profile", rename_all = "snake_case", deny_unknown_fields)]
#[cfg(any(feature = "sqlite-store", not(target_arch = "wasm32")))]
enum CommittedRecoverySessionAuthorityWire {
    WholeBlobV1 {
        base_store_revision: u64,
        base_blob_sha256: String,
        provisional_candidate_blob_sha256: String,
        provisional_candidate_sequence: u64,
        recovered_blob_sha256: String,
    },
    HeadCanonicalV1 {
        committed_store_revision: u64,
        committed_head_token: String,
        physical_store_revision: u64,
        physical_head_token: String,
        recovered_head_token: String,
    },
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg(any(feature = "sqlite-store", not(target_arch = "wasm32")))]
struct CommittedRecoveryBoundaryWire {
    version: u16,
    session_id: meerkat_core::types::SessionId,
    candidate_id: String,
    candidate_run_id: RunId,
    class: String,
    disposition: String,
    session_authority: CommittedRecoverySessionAuthorityWire,
    receipt_digest_enrichments: Vec<CommittedRecoveryReceiptDigestEnrichmentWire>,
    predecessor_nonterminal_input_set_revision: u64,
    predecessor_nonterminal_input_set_token: String,
    input_updates: Vec<CommittedRecoveryInputUpdateWire>,
    lifecycle_target_token: String,
    lifecycle_target_bytes: Vec<u8>,
    exact_witness: String,
    receipt: RunBoundaryReceipt,
}

/// Durable exact-retry witness for one recovery candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommittedRecoveryBoundary {
    evidence: PreparedRecoveryEvidence,
    receipt: RunBoundaryReceipt,
}

impl CommittedRecoveryBoundary {
    #[cfg(any(feature = "sqlite-store", not(target_arch = "wasm32")))]
    const VERSION: u16 = 6;

    pub(crate) fn from_prepared(
        evidence: &PreparedRecoveryEvidence,
        receipt: &RunBoundaryReceipt,
    ) -> Self {
        Self {
            evidence: evidence.clone(),
            receipt: receipt.clone(),
        }
    }

    pub(crate) fn evidence(&self) -> &PreparedRecoveryEvidence {
        &self.evidence
    }

    pub(crate) fn receipt(&self) -> &RunBoundaryReceipt {
        &self.receipt
    }

    #[cfg(any(feature = "sqlite-store", not(target_arch = "wasm32")))]
    pub(crate) fn encode(&self) -> Result<Vec<u8>, RuntimeStoreError> {
        serde_json::to_vec(&CommittedRecoveryBoundaryWire {
            version: Self::VERSION,
            session_id: self.evidence.session_id.clone(),
            candidate_id: self.evidence.candidate_id.clone(),
            candidate_run_id: self.evidence.candidate_run_id.clone(),
            class: recovery_class_name(self.evidence.class).to_string(),
            disposition: recovery_disposition_name(self.evidence.disposition).to_string(),
            session_authority: match &self.evidence.session_authority {
                PreparedRecoverySessionAuthority::WholeBlob {
                    base_store_revision,
                    base_blob_sha256,
                    provisional_candidate_blob_sha256,
                    provisional_candidate_sequence,
                    recovered_blob_sha256,
                } => CommittedRecoverySessionAuthorityWire::WholeBlobV1 {
                    base_store_revision: *base_store_revision,
                    base_blob_sha256: base_blob_sha256.clone(),
                    provisional_candidate_blob_sha256: provisional_candidate_blob_sha256.clone(),
                    provisional_candidate_sequence: *provisional_candidate_sequence,
                    recovered_blob_sha256: recovered_blob_sha256.clone(),
                },
                PreparedRecoverySessionAuthority::HeadCanonical {
                    committed_store_revision,
                    committed_head_token,
                    physical_store_revision,
                    physical_head_token,
                    recovered_head_token,
                } => CommittedRecoverySessionAuthorityWire::HeadCanonicalV1 {
                    committed_store_revision: *committed_store_revision,
                    committed_head_token: committed_head_token.clone(),
                    physical_store_revision: *physical_store_revision,
                    physical_head_token: physical_head_token.clone(),
                    recovered_head_token: recovered_head_token.clone(),
                },
            },
            receipt_digest_enrichments: self
                .evidence
                .receipt_digest_enrichments
                .iter()
                .map(|enrichment| CommittedRecoveryReceiptDigestEnrichmentWire {
                    original_receipt: enrichment.original_receipt.clone(),
                    original_exact_row_token: enrichment.original_exact_row_token.clone(),
                    derived_conversation_digest: enrichment.derived_conversation_digest.clone(),
                })
                .collect(),
            predecessor_nonterminal_input_set_revision: self
                .evidence
                .predecessor_nonterminal_input_set_revision
                .store_generation(),
            predecessor_nonterminal_input_set_token: self
                .evidence
                .predecessor_nonterminal_input_set_token
                .clone(),
            input_updates: self
                .evidence
                .input_updates
                .iter()
                .map(|input_update| CommittedRecoveryInputUpdateWire {
                    input_id: input_update.input_id.clone(),
                    expected_row_digest: input_update.expected_row_digest.clone(),
                    target_bytes: input_update.target_bytes.clone(),
                })
                .collect(),
            lifecycle_target_token: self.evidence.lifecycle_target_token.clone(),
            lifecycle_target_bytes: self.evidence.lifecycle_target_bytes.clone(),
            exact_witness: self.evidence.exact_witness.clone(),
            receipt: self.receipt.clone(),
        })
        .map_err(|error| {
            RuntimeStoreError::WriteFailed(format!(
                "failed to encode committed recovery boundary: {error}"
            ))
        })
    }

    #[cfg(any(feature = "sqlite-store", not(target_arch = "wasm32")))]
    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, RuntimeStoreError> {
        let wire: CommittedRecoveryBoundaryWire =
            serde_json::from_slice(bytes).map_err(|error| {
                RuntimeStoreError::ReadFailed(format!(
                    "invalid committed recovery boundary: {error}"
                ))
            })?;
        if wire.version != Self::VERSION {
            return Err(RuntimeStoreError::ReadFailed(format!(
                "unsupported committed recovery boundary version {}",
                wire.version
            )));
        }
        let CommittedRecoveryBoundaryWire {
            version: _,
            session_id,
            candidate_id,
            candidate_run_id,
            class,
            disposition,
            session_authority: session_authority_wire,
            receipt_digest_enrichments: receipt_digest_enrichment_wires,
            predecessor_nonterminal_input_set_revision,
            predecessor_nonterminal_input_set_token,
            input_updates: input_update_wires,
            lifecycle_target_token,
            lifecycle_target_bytes,
            exact_witness,
            receipt,
        } = wire;
        let session_authority = match session_authority_wire {
            CommittedRecoverySessionAuthorityWire::WholeBlobV1 {
                base_store_revision,
                base_blob_sha256,
                provisional_candidate_blob_sha256,
                provisional_candidate_sequence,
                recovered_blob_sha256,
            } if base_store_revision != 0
                && !base_blob_sha256.is_empty()
                && !provisional_candidate_blob_sha256.is_empty()
                && provisional_candidate_sequence != 0
                && !recovered_blob_sha256.is_empty() =>
            {
                PreparedRecoverySessionAuthority::WholeBlob {
                    base_store_revision,
                    base_blob_sha256,
                    provisional_candidate_blob_sha256,
                    provisional_candidate_sequence,
                    recovered_blob_sha256,
                }
            }
            CommittedRecoverySessionAuthorityWire::HeadCanonicalV1 {
                committed_store_revision,
                committed_head_token,
                physical_store_revision,
                physical_head_token,
                recovered_head_token,
            } if committed_store_revision != 0
                && physical_store_revision > committed_store_revision
                && !committed_head_token.is_empty()
                && !physical_head_token.is_empty()
                && !recovered_head_token.is_empty()
                && committed_head_token != physical_head_token =>
            {
                PreparedRecoverySessionAuthority::HeadCanonical {
                    committed_store_revision,
                    committed_head_token,
                    physical_store_revision,
                    physical_head_token,
                    recovered_head_token,
                }
            }
            _ => {
                return Err(RuntimeStoreError::ReadFailed(
                    "committed recovery boundary contains an invalid store authority transition"
                        .to_string(),
                ));
            }
        };
        if candidate_id.is_empty()
            || !is_canonical_sha256_token(&predecessor_nonterminal_input_set_token)
            || lifecycle_target_bytes.is_empty()
            || !is_canonical_sha256_token(&lifecycle_target_token)
            || !is_canonical_sha256_token(&exact_witness)
        {
            return Err(RuntimeStoreError::ReadFailed(
                "committed recovery boundary contains an empty exact identity".to_string(),
            ));
        }
        if recovery_sha256_token(&lifecycle_target_bytes) != lifecycle_target_token {
            return Err(RuntimeStoreError::ReadFailed(
                "committed recovery lifecycle target token does not match its exact bytes"
                    .to_string(),
            ));
        }
        let lifecycle_target_snapshot =
            decode_machine_lifecycle_store_record(&lifecycle_target_bytes).map_err(|error| {
                RuntimeStoreError::ReadFailed(format!(
                    "committed recovery lifecycle target is invalid: {error}"
                ))
            })?;
        let canonical_lifecycle_target_bytes =
            MachineLifecycleStoreRecord::from_snapshot(&lifecycle_target_snapshot)
                .encode()
                .map_err(|error| {
                    RuntimeStoreError::ReadFailed(format!(
                        "failed to canonicalize committed recovery lifecycle target: {error}"
                    ))
                })?;
        if canonical_lifecycle_target_bytes != lifecycle_target_bytes {
            return Err(RuntimeStoreError::ReadFailed(
                "committed recovery lifecycle target is not in canonical serialized form"
                    .to_string(),
            ));
        }
        if receipt.run_id != candidate_run_id {
            return Err(RuntimeStoreError::ReadFailed(
                "committed recovery receipt run differs from candidate run".to_string(),
            ));
        }
        let mut previous_enrichment_sequence = None;
        let mut receipt_digest_enrichments =
            Vec::with_capacity(receipt_digest_enrichment_wires.len());
        for enrichment in receipt_digest_enrichment_wires {
            if enrichment.original_receipt.run_id != candidate_run_id
                || enrichment.original_receipt.conversation_digest.is_some()
                || previous_enrichment_sequence
                    .is_some_and(|previous| enrichment.original_receipt.sequence <= previous)
                || enrichment.original_exact_row_token.is_empty()
                || enrichment.derived_conversation_digest.is_empty()
            {
                return Err(RuntimeStoreError::ReadFailed(
                    "committed recovery receipt enrichment is malformed".to_string(),
                ));
            }
            previous_enrichment_sequence = Some(enrichment.original_receipt.sequence);
            receipt_digest_enrichments.push(PreparedRecoveryReceiptDigestEnrichment {
                original_receipt: enrichment.original_receipt,
                original_exact_row_token: enrichment.original_exact_row_token,
                derived_conversation_digest: enrichment.derived_conversation_digest,
            });
        }
        let input_updates = input_update_wires
            .into_iter()
            .map(|input_update| {
                PreparedRecoveryInputUpdate::decode(
                    input_update.input_id,
                    input_update.expected_row_digest,
                    input_update.target_bytes,
                )
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|detail| {
                RuntimeStoreError::ReadFailed(format!(
                    "committed recovery input update is malformed: {detail}"
                ))
            })?;
        validate_recovery_input_update_order(&input_updates).map_err(|detail| {
            RuntimeStoreError::ReadFailed(format!(
                "committed recovery input update order is malformed: {detail}"
            ))
        })?;
        let class = recovery_class_from_name(&class)?;
        let disposition = recovery_disposition_from_name(&disposition)?;
        let mut evidence = PreparedRecoveryEvidence {
            session_id,
            candidate_id,
            candidate_run_id,
            class,
            disposition,
            session_authority,
            receipt_digest_enrichments,
            predecessor_nonterminal_input_set_revision:
                RecoveryInputSetRevision::from_store_generation(
                    predecessor_nonterminal_input_set_revision,
                ),
            predecessor_nonterminal_input_set_token,
            input_updates,
            lifecycle_target_token,
            lifecycle_target_bytes,
            exact_witness: String::new(),
        };
        let derived_exact_witness = evidence.compute_exact_witness(&receipt).map_err(|error| {
            RuntimeStoreError::ReadFailed(format!(
                "failed to verify committed recovery exact witness: {error}"
            ))
        })?;
        if derived_exact_witness != exact_witness {
            return Err(RuntimeStoreError::ReadFailed(
                "committed recovery exact witness does not match its serialized effects"
                    .to_string(),
            ));
        }
        evidence.exact_witness = exact_witness;
        Ok(Self { evidence, receipt })
    }
}

/// Kind of atomic boundary carried by [`PreparedRuntimeSessionCommit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreparedRuntimeSessionCommitKind {
    /// Session-control snapshot without a run receipt.
    SnapshotOnly,
    /// Successfully applied run boundary.
    Success,
    /// Direct service-turn terminal with machine lifecycle authority.
    ServiceTurnTerminal,
    /// Failed-but-applied run boundary with machine lifecycle authority.
    MachineTerminal,
    /// Machine-authorized durable-tail recovery with exact physical-head CAS.
    Recovery,
}

/// Backend-neutral commit payload built by the shared commit preparation.
///
/// The HeadCanonical promotions and the recovery evidence are consumed only
/// by the SQLite RuntimeStore adapter (`store/sqlite.rs`); the in-memory
/// store refuses those variants without reading them. Those fields carry a
/// narrow `allow(dead_code)` for builds without `sqlite-store`, because
/// gating them would also gate the preparation inputs that fill them.
#[derive(Debug, Clone)]
pub(crate) enum PreparedRuntimeSessionCommitPayload {
    SnapshotOnly {
        session: BoundSessionCommit,
    },
    Success {
        session: Option<BoundSessionCommit>,
        receipt: RunBoundaryReceipt,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: Option<meerkat_core::types::SessionId>,
    },
    RunCheckpoint {
        receipt: RunBoundaryReceipt,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    },
    PromoteWholeBlobSuccess {
        promotion: PreparedWholeBlobProvisionalPromotion,
        receipt: RunBoundaryReceipt,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    },
    PromoteHeadCanonicalSuccess {
        #[cfg_attr(not(feature = "sqlite-store"), allow(dead_code))]
        promotion: PreparedHeadCanonicalProvisionalPromotion,
        receipt: RunBoundaryReceipt,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    },
    ServiceTurnTerminal {
        session: BoundSessionCommit,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        session_store_key: meerkat_core::types::SessionId,
    },
    PromoteWholeBlobServiceTurnTerminal {
        promotion: PreparedWholeBlobProvisionalPromotion,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        session_store_key: meerkat_core::types::SessionId,
    },
    PromoteHeadCanonicalServiceTurnTerminal {
        #[cfg_attr(not(feature = "sqlite-store"), allow(dead_code))]
        promotion: PreparedHeadCanonicalProvisionalPromotion,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        session_store_key: meerkat_core::types::SessionId,
    },
    MachineTerminal {
        session: BoundSessionCommit,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    },
    PromoteWholeBlobMachineTerminal {
        promotion: PreparedWholeBlobProvisionalPromotion,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    },
    PromoteHeadCanonicalMachineTerminal {
        #[cfg_attr(not(feature = "sqlite-store"), allow(dead_code))]
        promotion: PreparedHeadCanonicalProvisionalPromotion,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    },
    Recovery {
        session: BoundSessionCommit,
        #[cfg_attr(not(feature = "sqlite-store"), allow(dead_code))]
        evidence: PreparedRecoveryEvidence,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    },
    PromoteWholeBlobRecovery {
        promotion: PreparedWholeBlobRecoveryPromotion,
        evidence: PreparedRecoveryEvidence,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    },
}

/// Opaque, valid-by-construction request for one runtime-owned session
/// boundary.
///
/// The constructors prevent receipt, lifecycle, and session-key values from
/// being combined into a boundary shape that no
/// [`RuntimeStore`] verb can commit. The sealed session remains typed and lazy
/// until the selected persistence profile consumes it.
#[derive(Debug, Clone)]
pub struct PreparedRuntimeSessionCommit {
    payload: PreparedRuntimeSessionCommitPayload,
}

impl PreparedRuntimeSessionCommit {
    fn validate_whole_blob_promotion_binding(
        promotion: &PreparedWholeBlobProvisionalPromotion,
        receipt: &RunBoundaryReceipt,
        session_store_key: &meerkat_core::types::SessionId,
    ) -> Result<(), RuntimeStoreError> {
        if promotion.authority().run_id() != &receipt.run_id {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: promotion.authority().session_id().to_string(),
                detail: "WholeBlob promotion receipt run differs from provisional authority"
                    .to_string(),
            });
        }
        if receipt.conversation_digest.as_deref() != Some(promotion.conversation_digest.as_str())
            || u64::try_from(receipt.message_count).ok() != Some(promotion.message_count)
        {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: promotion.authority().session_id().to_string(),
                detail: "WholeBlob final receipt differs from checkpoint candidate count/digest"
                    .to_string(),
            });
        }
        if promotion.authority().session_id() != session_store_key {
            return Err(RuntimeStoreError::SessionKeyMismatch {
                expected: promotion.authority().session_id().clone(),
                actual: session_store_key.clone(),
            });
        }
        Ok(())
    }

    fn validate_head_canonical_promotion_binding(
        promotion: &PreparedHeadCanonicalProvisionalPromotion,
        receipt: &RunBoundaryReceipt,
        session_store_key: &meerkat_core::types::SessionId,
    ) -> Result<(), RuntimeStoreError> {
        if promotion.authority().run_id() != &receipt.run_id {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: promotion.authority().session_id().to_string(),
                detail: "HeadCanonical promotion receipt run differs from provisional authority"
                    .to_string(),
            });
        }
        if promotion.authority().session_id() != session_store_key {
            return Err(RuntimeStoreError::SessionKeyMismatch {
                expected: promotion.authority().session_id().clone(),
                actual: session_store_key.clone(),
            });
        }
        if receipt.conversation_digest.as_deref()
            != Some(promotion.checkpoint().conversation_digest())
            || u64::try_from(receipt.message_count).ok()
                != Some(promotion.checkpoint().message_count())
        {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: promotion.authority().session_id().to_string(),
                detail:
                    "HeadCanonical promotion terminal receipt differs from checkpoint digest/count"
                        .to_string(),
            });
        }
        Ok(())
    }

    /// Prepare a session-control snapshot without a run receipt.
    #[must_use]
    pub fn snapshot_only(session: BoundSessionCommit) -> Self {
        Self {
            payload: PreparedRuntimeSessionCommitPayload::SnapshotOnly { session },
        }
    }

    /// Prepare a successful run boundary.
    #[must_use]
    pub fn success(
        session: Option<BoundSessionCommit>,
        receipt: RunBoundaryReceipt,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: Option<meerkat_core::types::SessionId>,
    ) -> Self {
        Self {
            payload: PreparedRuntimeSessionCommitPayload::Success {
                session,
                receipt,
                input_updates,
                session_store_key,
            },
        }
    }

    /// Prepare a mid-run checkpoint receipt of the running run, committed
    /// receipt-only: the context receipt of a request-only steer the running
    /// turn took at a model boundary, the owner-contribution receipt of a
    /// context delivered into the turn (a live delegation's continuation of
    /// the user's sentence), or the consumption receipt of a durable join the
    /// run retained.
    ///
    /// The run's round commits keep its provisional tail standing from its
    /// first tool round until its terminal boundary promotes it, so a
    /// WholeBlob store commits this receipt beside a tail of the receipt's own
    /// run, never beside another run's tail. A receipt-only [`Self::success`]
    /// commits beside no WholeBlob tail: it would end a run without promoting
    /// the candidate. The receipt must have the machine's checkpoint shape
    /// (`RunApplyBoundary::RunCheckpoint`, no transcript count, no digest), so
    /// it claims nothing of the session the tail holds.
    ///
    /// Crate-private: only the runtime driver, which commits the receipts the
    /// generated machine mints for the running run, states that a receipt is
    /// a mid-run checkpoint. A store holder outside the crate cannot mint one
    /// for a run and commit it beside that run's tail.
    pub(crate) fn run_checkpoint(
        receipt: RunBoundaryReceipt,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Result<Self, RuntimeStoreError> {
        if receipt.boundary
            != meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunCheckpoint
            || receipt.conversation_digest.is_some()
            || receipt.message_count != 0
        {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: session_store_key.to_string(),
                detail: "a mid-run checkpoint receipt must be a run checkpoint that counts no \
                         transcript rows"
                    .to_string(),
            });
        }
        Ok(Self {
            payload: PreparedRuntimeSessionCommitPayload::RunCheckpoint {
                receipt,
                input_updates,
                session_store_key,
            },
        })
    }

    /// Prepare a successful final boundary that promotes an already-written
    /// WholeBlob candidate without carrying or materializing its Session body.
    pub fn promote_whole_blob_success(
        promotion: PreparedWholeBlobProvisionalPromotion,
        receipt: RunBoundaryReceipt,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Result<Self, RuntimeStoreError> {
        Self::validate_whole_blob_promotion_binding(&promotion, &receipt, &session_store_key)?;
        Ok(Self {
            payload: PreparedRuntimeSessionCommitPayload::PromoteWholeBlobSuccess {
                promotion,
                receipt,
                input_updates,
                session_store_key,
            },
        })
    }

    /// Prepare a successful final boundary that promotes an already-applied
    /// HeadCanonical physical checkpoint without reapplying its rows.
    pub fn promote_head_canonical_success(
        promotion: PreparedHeadCanonicalProvisionalPromotion,
        receipt: RunBoundaryReceipt,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Result<Self, RuntimeStoreError> {
        Self::validate_head_canonical_promotion_binding(&promotion, &receipt, &session_store_key)?;
        Ok(Self {
            payload: PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalSuccess {
                promotion,
                receipt,
                input_updates,
                session_store_key,
            },
        })
    }

    /// Prepare a failed-but-applied run boundary.
    #[must_use]
    pub fn machine_terminal(
        session: BoundSessionCommit,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Self {
        Self {
            payload: PreparedRuntimeSessionCommitPayload::MachineTerminal {
                session,
                receipt,
                machine_lifecycle,
                input_updates,
                session_store_key,
            },
        }
    }

    /// Prepare a failed-but-applied final boundary that promotes the exact
    /// store-owned WholeBlob candidate.
    pub fn promote_whole_blob_machine_terminal(
        promotion: PreparedWholeBlobProvisionalPromotion,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Result<Self, RuntimeStoreError> {
        Self::validate_whole_blob_promotion_binding(&promotion, &receipt, &session_store_key)?;
        Ok(Self {
            payload: PreparedRuntimeSessionCommitPayload::PromoteWholeBlobMachineTerminal {
                promotion,
                receipt,
                machine_lifecycle,
                input_updates,
                session_store_key,
            },
        })
    }

    /// Prepare a failed-but-applied boundary that promotes the exact applied
    /// HeadCanonical provisional checkpoint.
    pub fn promote_head_canonical_machine_terminal(
        promotion: PreparedHeadCanonicalProvisionalPromotion,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Result<Self, RuntimeStoreError> {
        Self::validate_head_canonical_promotion_binding(&promotion, &receipt, &session_store_key)?;
        Ok(Self {
            payload: PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalMachineTerminal {
                promotion,
                receipt,
                machine_lifecycle,
                input_updates,
                session_store_key,
            },
        })
    }

    /// Prepare a direct service-turn terminal boundary.
    #[must_use]
    pub fn service_turn_terminal(
        session: BoundSessionCommit,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Self {
        Self {
            payload: PreparedRuntimeSessionCommitPayload::ServiceTurnTerminal {
                session,
                receipt,
                machine_lifecycle,
                session_store_key,
            },
        }
    }

    /// Prepare a direct service-turn terminal boundary that promotes the exact
    /// store-owned WholeBlob candidate.
    pub fn promote_whole_blob_service_turn_terminal(
        promotion: PreparedWholeBlobProvisionalPromotion,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Result<Self, RuntimeStoreError> {
        Self::validate_whole_blob_promotion_binding(&promotion, &receipt, &session_store_key)?;
        Ok(Self {
            payload: PreparedRuntimeSessionCommitPayload::PromoteWholeBlobServiceTurnTerminal {
                promotion,
                receipt,
                machine_lifecycle,
                session_store_key,
            },
        })
    }

    /// Prepare a service-turn terminal boundary that promotes the exact
    /// applied HeadCanonical provisional checkpoint.
    pub fn promote_head_canonical_service_turn_terminal(
        promotion: PreparedHeadCanonicalProvisionalPromotion,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Result<Self, RuntimeStoreError> {
        Self::validate_head_canonical_promotion_binding(&promotion, &receipt, &session_store_key)?;
        Ok(Self {
            payload: PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalServiceTurnTerminal {
                promotion,
                receipt,
                machine_lifecycle,
                session_store_key,
            },
        })
    }

    /// Prepare the only boundary allowed to realize machine-authorized
    /// durable-tail recovery.
    ///
    /// Crate-only because the recovery classifier and generated machine must
    /// seal [`PreparedRecoveryEvidence`]; a caller cannot select a recovery
    /// disposition or physical-head proof.
    pub(crate) fn machine_terminal_recovery(
        session: BoundSessionCommit,
        evidence: PreparedRecoveryEvidence,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Result<Self, RuntimeStoreError> {
        if &session_store_key != evidence.session_id() {
            return Err(RuntimeStoreError::SessionKeyMismatch {
                expected: evidence.session_id().clone(),
                actual: session_store_key,
            });
        }
        if &receipt.run_id != evidence.candidate_run_id() {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: evidence.session_id().to_string(),
                detail: "recovery receipt run differs from sealed candidate run".to_string(),
            });
        }
        evidence.verify_head_canonical_boundary(&session, &receipt)?;
        evidence.verify_request_effects(&receipt, &machine_lifecycle)?;
        let input_updates = evidence.cloned_input_updates();
        Ok(Self {
            payload: PreparedRuntimeSessionCommitPayload::Recovery {
                session,
                evidence,
                receipt,
                machine_lifecycle,
                input_updates,
                session_store_key,
            },
        })
    }

    /// Prepare a WholeBlob recovery without routing the recovered document
    /// through the ordinary whole-document boundary.
    ///
    /// Completed candidates become metadata-only promotions. Interrupted
    /// candidates retain the one already-materialized repaired artifact.
    pub(crate) fn machine_terminal_whole_blob_recovery(
        repaired_document: Option<BoundSessionCommit>,
        evidence: PreparedRecoveryEvidence,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Result<Self, RuntimeStoreError> {
        if &session_store_key != evidence.session_id() {
            return Err(RuntimeStoreError::SessionKeyMismatch {
                expected: evidence.session_id().clone(),
                actual: session_store_key,
            });
        }
        if &receipt.run_id != evidence.candidate_run_id() {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: evidence.session_id().to_string(),
                detail: "recovery receipt run differs from sealed candidate run".to_string(),
            });
        }
        evidence.verify_request_effects(&receipt, &machine_lifecycle)?;
        let input_updates = evidence.cloned_input_updates();
        evidence.verify_input_updates(&input_updates)?;
        let promotion =
            PreparedWholeBlobRecoveryPromotion::prepare(repaired_document.as_ref(), &evidence)?;
        Ok(Self {
            payload: PreparedRuntimeSessionCommitPayload::PromoteWholeBlobRecovery {
                promotion,
                evidence,
                receipt,
                machine_lifecycle,
                input_updates,
                session_store_key,
            },
        })
    }

    /// Boundary shape selected by the constructor.
    #[must_use]
    pub fn kind(&self) -> PreparedRuntimeSessionCommitKind {
        match &self.payload {
            PreparedRuntimeSessionCommitPayload::SnapshotOnly { .. } => {
                PreparedRuntimeSessionCommitKind::SnapshotOnly
            }
            PreparedRuntimeSessionCommitPayload::Success { .. }
            | PreparedRuntimeSessionCommitPayload::RunCheckpoint { .. }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobSuccess { .. }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalSuccess { .. } => {
                PreparedRuntimeSessionCommitKind::Success
            }
            PreparedRuntimeSessionCommitPayload::ServiceTurnTerminal { .. }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobServiceTurnTerminal { .. }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalServiceTurnTerminal {
                ..
            } => PreparedRuntimeSessionCommitKind::ServiceTurnTerminal,
            PreparedRuntimeSessionCommitPayload::MachineTerminal { .. }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobMachineTerminal { .. }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalMachineTerminal { .. } => {
                PreparedRuntimeSessionCommitKind::MachineTerminal
            }
            PreparedRuntimeSessionCommitPayload::Recovery { .. }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobRecovery { .. } => {
                PreparedRuntimeSessionCommitKind::Recovery
            }
        }
    }

    /// Prepared session document, when this boundary carries one.
    #[must_use]
    pub fn session(&self) -> Option<&BoundSessionCommit> {
        match &self.payload {
            PreparedRuntimeSessionCommitPayload::SnapshotOnly { session, .. }
            | PreparedRuntimeSessionCommitPayload::ServiceTurnTerminal { session, .. }
            | PreparedRuntimeSessionCommitPayload::MachineTerminal { session, .. }
            | PreparedRuntimeSessionCommitPayload::Recovery { session, .. } => Some(session),
            PreparedRuntimeSessionCommitPayload::Success { session, .. } => session.as_ref(),
            PreparedRuntimeSessionCommitPayload::RunCheckpoint { .. } => None,
            PreparedRuntimeSessionCommitPayload::PromoteWholeBlobSuccess { .. }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobServiceTurnTerminal { .. }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobMachineTerminal { .. }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalSuccess { .. }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalServiceTurnTerminal {
                ..
            }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalMachineTerminal { .. } => {
                None
            }
            PreparedRuntimeSessionCommitPayload::PromoteWholeBlobRecovery { .. } => None,
        }
    }

    /// The typed WholeBlob session this boundary commits, retained for
    /// [`CommittingWholeBlobSession::bind_committed`].
    ///
    /// `None` for boundaries that carry no typed WholeBlob document:
    /// receipt-only boundaries, head-canonical deltas, untyped compatibility
    /// bytes, and provisional promotions (whose document the store wrote
    /// earlier). Those projections must read the committed state.
    #[must_use]
    pub fn committing_whole_blob_session(&self) -> Option<CommittingWholeBlobSession> {
        let carrier = self.session()?;
        let session = carrier.session_arc_cloned()?;
        Some(CommittingWholeBlobSession {
            carrier: carrier.clone(),
            session,
        })
    }

    /// Boundary receipt, absent only for snapshot-only commits.
    #[must_use]
    pub fn receipt(&self) -> Option<&RunBoundaryReceipt> {
        match &self.payload {
            PreparedRuntimeSessionCommitPayload::SnapshotOnly { .. } => None,
            PreparedRuntimeSessionCommitPayload::Success { receipt, .. }
            | PreparedRuntimeSessionCommitPayload::RunCheckpoint { receipt, .. }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobSuccess { receipt, .. }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalSuccess {
                receipt, ..
            }
            | PreparedRuntimeSessionCommitPayload::ServiceTurnTerminal { receipt, .. }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobServiceTurnTerminal {
                receipt,
                ..
            }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalServiceTurnTerminal {
                receipt,
                ..
            }
            | PreparedRuntimeSessionCommitPayload::MachineTerminal { receipt, .. }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobMachineTerminal {
                receipt,
                ..
            }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalMachineTerminal {
                receipt,
                ..
            }
            | PreparedRuntimeSessionCommitPayload::Recovery { receipt, .. }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobRecovery { receipt, .. } => {
                Some(receipt)
            }
        }
    }

    /// Input-state mutations committed with a run boundary.
    #[must_use]
    pub fn input_updates(&self) -> Option<&[InputStatePersistenceRecord]> {
        match &self.payload {
            PreparedRuntimeSessionCommitPayload::SnapshotOnly { .. } => None,
            PreparedRuntimeSessionCommitPayload::ServiceTurnTerminal { .. }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobServiceTurnTerminal { .. }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalServiceTurnTerminal {
                ..
            } => Some(&[]),
            PreparedRuntimeSessionCommitPayload::Success { input_updates, .. }
            | PreparedRuntimeSessionCommitPayload::RunCheckpoint { input_updates, .. }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobSuccess {
                input_updates, ..
            }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalSuccess {
                input_updates,
                ..
            }
            | PreparedRuntimeSessionCommitPayload::MachineTerminal { input_updates, .. }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobMachineTerminal {
                input_updates,
                ..
            }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalMachineTerminal {
                input_updates,
                ..
            }
            | PreparedRuntimeSessionCommitPayload::Recovery { input_updates, .. }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobRecovery {
                input_updates, ..
            } => Some(input_updates),
        }
    }

    /// Explicit SessionStore identity carried by a run boundary.
    #[must_use]
    pub fn session_store_key(&self) -> Option<&meerkat_core::types::SessionId> {
        match &self.payload {
            PreparedRuntimeSessionCommitPayload::SnapshotOnly { .. } => None,
            PreparedRuntimeSessionCommitPayload::Success {
                session_store_key, ..
            } => session_store_key.as_ref(),
            PreparedRuntimeSessionCommitPayload::RunCheckpoint {
                session_store_key, ..
            }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobSuccess {
                session_store_key,
                ..
            }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalSuccess {
                session_store_key,
                ..
            }
            | PreparedRuntimeSessionCommitPayload::ServiceTurnTerminal {
                session_store_key, ..
            }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobServiceTurnTerminal {
                session_store_key,
                ..
            }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalServiceTurnTerminal {
                session_store_key,
                ..
            }
            | PreparedRuntimeSessionCommitPayload::MachineTerminal {
                session_store_key, ..
            }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobMachineTerminal {
                session_store_key,
                ..
            }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalMachineTerminal {
                session_store_key,
                ..
            }
            | PreparedRuntimeSessionCommitPayload::Recovery {
                session_store_key, ..
            }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobRecovery {
                session_store_key,
                ..
            } => Some(session_store_key),
        }
    }

    /// Machine lifecycle authority, present only for a machine-terminal commit.
    #[must_use]
    pub fn machine_lifecycle(&self) -> Option<&MachineLifecycleCommit> {
        match &self.payload {
            PreparedRuntimeSessionCommitPayload::ServiceTurnTerminal {
                machine_lifecycle, ..
            }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobServiceTurnTerminal {
                machine_lifecycle,
                ..
            }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalServiceTurnTerminal {
                machine_lifecycle,
                ..
            }
            | PreparedRuntimeSessionCommitPayload::MachineTerminal {
                machine_lifecycle, ..
            }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobMachineTerminal {
                machine_lifecycle,
                ..
            }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalMachineTerminal {
                machine_lifecycle,
                ..
            }
            | PreparedRuntimeSessionCommitPayload::Recovery {
                machine_lifecycle, ..
            }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobRecovery {
                machine_lifecycle,
                ..
            } => Some(machine_lifecycle),
            PreparedRuntimeSessionCommitPayload::SnapshotOnly { .. }
            | PreparedRuntimeSessionCommitPayload::Success { .. }
            | PreparedRuntimeSessionCommitPayload::RunCheckpoint { .. }
            | PreparedRuntimeSessionCommitPayload::PromoteWholeBlobSuccess { .. }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalSuccess { .. } => None,
        }
    }

    pub(crate) fn into_payload(self) -> PreparedRuntimeSessionCommitPayload {
        self.payload
    }
}

/// Backend-only execution carrier for an ordinary or explicitly fenced
/// prepared session boundary.
///
/// The public prepared request never contains an optional fence. RuntimeStore
/// constructs this carrier only after selecting the ordinary or fenced verb,
/// so no caller can smuggle external authority through the ordinary commit
/// path.
#[doc(hidden)]
pub struct PreparedRuntimeSessionCommitExecution {
    request: PreparedRuntimeSessionCommit,
    write_fence: Option<std::sync::Arc<dyn RuntimeStoreWriteFence>>,
}

impl std::fmt::Debug for PreparedRuntimeSessionCommitExecution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedRuntimeSessionCommitExecution")
            .field("kind", &self.request.kind())
            .field("write_fenced", &self.write_fence.is_some())
            .finish_non_exhaustive()
    }
}

impl PreparedRuntimeSessionCommitExecution {
    fn ordinary(request: PreparedRuntimeSessionCommit) -> Self {
        Self {
            request,
            write_fence: None,
        }
    }

    fn fenced(
        request: PreparedRuntimeSessionCommit,
        write_fence: std::sync::Arc<dyn RuntimeStoreWriteFence>,
    ) -> Result<Self, RuntimeStoreError> {
        if request.kind() != PreparedRuntimeSessionCommitKind::SnapshotOnly {
            return Err(RuntimeStoreError::Unsupported(format!(
                "external write fencing is unsupported for prepared {:?} session boundaries",
                request.kind()
            )));
        }
        Ok(Self {
            request,
            write_fence: Some(write_fence),
        })
    }

    pub(crate) fn into_payload_and_write_fence(
        self,
    ) -> (
        PreparedRuntimeSessionCommitPayload,
        Option<std::sync::Arc<dyn RuntimeStoreWriteFence>>,
    ) {
        (self.request.into_payload(), self.write_fence)
    }
}

/// Store-internal exact pairing produced only from a sealed typed WholeBlob
/// boundary. Backends consume the typed Session for guards and compaction
/// intents while writing the already-materialized shared bytes and authority.
/// This prevents a prepared boundary from reparsing its own JSON.
#[derive(Debug, Clone)]
pub(crate) struct PreparedWholeBlobSnapshot {
    session: std::sync::Arc<meerkat_core::Session>,
    serialized: SerializedSessionSnapshot,
    blob_sha256: String,
}

impl PreparedWholeBlobSnapshot {
    #[must_use]
    pub(crate) fn session(&self) -> &meerkat_core::Session {
        self.session.as_ref()
    }

    #[must_use]
    pub(crate) fn blob_sha256(&self) -> &str {
        &self.blob_sha256
    }

    #[must_use]
    pub(crate) fn into_parts(
        self,
    ) -> (
        std::sync::Arc<meerkat_core::Session>,
        SerializedSessionSnapshot,
        String,
    ) {
        (self.session, self.serialized, self.blob_sha256)
    }
}

fn prepared_whole_blob_snapshot(
    session: &BoundSessionCommit,
) -> Result<PreparedWholeBlobSnapshot, RuntimeStoreError> {
    let typed_session = session.session_arc_cloned().ok_or_else(|| {
        RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: "<untyped-whole-blob-boundary>".to_string(),
            detail: "prepared WholeBlob boundary requires a sealed typed Session".to_string(),
        }
    })?;
    let artifact = session.whole_blob_artifact().map_err(|error| {
        RuntimeStoreError::WriteFailed(format!(
            "failed to materialize whole-blob session boundary: {error}"
        ))
    })?;
    Ok(PreparedWholeBlobSnapshot {
        session: typed_session,
        serialized: whole_blob_serialized_snapshot(artifact.bytes_arc()),
        blob_sha256: artifact.row_sha256_token().to_string(),
    })
}

fn parsed_whole_blob_snapshot(
    serialized: SerializedSessionSnapshot,
) -> Result<PreparedWholeBlobSnapshot, RuntimeStoreError> {
    let session = std::sync::Arc::new(
        meerkat_core::Session::from_persisted_bytes(serialized.session_snapshot.as_ref()).map_err(
            |error| {
                RuntimeStoreError::WriteFailed(format!(
                    "whole-blob snapshot is not a valid Session payload: {error}"
                ))
            },
        )?,
    );
    let blob_sha256 = format!(
        "row-sha256:{:x}",
        sha2::Sha256::digest(serialized.session_snapshot.as_ref())
    );
    Ok(PreparedWholeBlobSnapshot {
        session,
        serialized,
        blob_sha256,
    })
}

fn whole_blob_serialized_snapshot(
    session_snapshot: std::sync::Arc<Vec<u8>>,
) -> SerializedSessionSnapshot {
    SerializedSessionSnapshot { session_snapshot }
}

/// Opaque generated runtime-delivery authority persisted by a
/// [`RuntimeStore`].
///
/// Stores compare the mechanical revision and retain the bytes exactly. They
/// do not interpret delivery lifecycle, sequence assignment, or cursor
/// semantics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeDeliveryAuthorityRecord {
    revision: u64,
    state_json: Vec<u8>,
}

impl RuntimeDeliveryAuthorityRecord {
    #[doc(hidden)]
    pub fn from_parts(revision: u64, state_json: Vec<u8>) -> Self {
        Self {
            revision,
            state_json,
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn state_json(&self) -> &[u8] {
        &self.state_json
    }
}

/// Opaque runtime-inbox row committed alongside generated delivery authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeDeliveryStoreRecord {
    delivery_id: String,
    sequence: u64,
    submission_json: Vec<u8>,
}

impl RuntimeDeliveryStoreRecord {
    #[doc(hidden)]
    pub fn from_parts(
        delivery_id: impl Into<String>,
        sequence: u64,
        submission_json: Vec<u8>,
    ) -> Self {
        Self {
            delivery_id: delivery_id.into(),
            sequence,
            submission_json,
        }
    }

    pub fn delivery_id(&self) -> &str {
        &self.delivery_id
    }

    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    pub fn submission_json(&self) -> &[u8] {
        &self.submission_json
    }
}

/// Mechanical compare-and-swap result for runtime-delivery authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeDeliveryAuthorityCasOutcome {
    Applied(RuntimeDeliveryAuthorityRecord),
    Conflict(Option<RuntimeDeliveryAuthorityRecord>),
}

/// The first binding of one continuation key: which delivery a
/// `(stable owner, key)` pair committed first, and where.
///
/// Stores keep at most one binding per `(owner, key)` and write it in the
/// same atomic boundary as the inbox row it names, so every later submit and
/// status read for the pair resolves to the original delivery even after the
/// owner's incarnation changed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ContinuationKeyBinding {
    /// Canonical stable-owner key (for example a mob member's mob and
    /// identity, or a session id). Opaque to the store.
    pub owner: String,
    /// The host-owned continuation key.
    pub key: String,
    /// The runtime delivery address the first commit used.
    pub address: LogicalRuntimeId,
    /// The delivery id of the first commit.
    pub delivery_id: String,
    /// Digest of the whole first submission.
    pub submission_digest: String,
    pub committed_at_ms: u64,
}

/// Admission index state of one continuation delivery, keyed by
/// `(delivery address, delivery id)`.
///
/// Reserve-first: the index names the session and input id before the input
/// is admitted (`Reserved`), and becomes `Applied` once that session's input
/// ledger holds the admission. Every change goes through
/// [`ContinuationAdmissionTransition::next`], the one legality rule every
/// store applies inside its own write transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContinuationAdmission {
    /// The input may or may not have reached the session; recovery asks the
    /// session's input ledger for the admission key.
    Reserved {
        session_id: meerkat_core::types::SessionId,
        input_id: InputId,
    },
    /// The session's input ledger holds the admission.
    Applied {
        session_id: meerkat_core::types::SessionId,
        input_id: InputId,
    },
}

impl ContinuationAdmission {
    pub fn session_id(&self) -> &meerkat_core::types::SessionId {
        match self {
            Self::Reserved { session_id, .. } | Self::Applied { session_id, .. } => session_id,
        }
    }

    pub fn input_id(&self) -> &InputId {
        match self {
            Self::Reserved { input_id, .. } | Self::Applied { input_id, .. } => input_id,
        }
    }
}

/// A requested change of one continuation admission index entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContinuationAdmissionTransition {
    /// No entry yet: reserve `session_id` under `input_id`.
    Reserve {
        session_id: meerkat_core::types::SessionId,
        input_id: InputId,
    },
    /// The reservation in `from` never reached that session's input ledger:
    /// move it to `session_id`. Only a `Reserved` entry in `from` moves, so
    /// the superseded session can no longer be recorded as the admission.
    Repoint {
        from: meerkat_core::types::SessionId,
        session_id: meerkat_core::types::SessionId,
        input_id: InputId,
    },
    /// The reserved session's input ledger holds the admission as `input_id`
    /// (a deduplicated admission names the earlier input).
    Apply {
        session_id: meerkat_core::types::SessionId,
        input_id: InputId,
    },
    /// The reservation of `session_id` under `input_id` admitted nothing and
    /// never will: its delivery address retired, and that session's input
    /// ledger holds no admission under the key, read under the session's
    /// custody or by the drain that made the reservation. Remove it, so the
    /// delivery reads as never admitted. Only that exact reservation is
    /// removed; an applied entry, another session's or another input's
    /// reservation, and no entry are refused.
    Release {
        session_id: meerkat_core::types::SessionId,
        input_id: InputId,
    },
}

/// The admission index entry after a legal
/// [`ContinuationAdmissionTransition`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContinuationAdmissionEntry {
    /// The entry holds this state.
    Holds(ContinuationAdmission),
    /// The entry is removed: a released reservation.
    Released,
}

impl ContinuationAdmissionTransition {
    /// The entry after this transition, or `None` when it is rejected from
    /// `current`. Re-applying the transition that produced `current` is a
    /// no-op that answers `current`. A release is not repeatable: no entry
    /// is no reservation.
    pub fn next(
        &self,
        current: Option<&ContinuationAdmission>,
    ) -> Option<ContinuationAdmissionEntry> {
        if let Self::Release {
            session_id,
            input_id,
        } = self
        {
            return match current {
                Some(ContinuationAdmission::Reserved {
                    session_id: reserved,
                    input_id: reserved_input,
                }) if reserved == session_id && reserved_input == input_id => {
                    Some(ContinuationAdmissionEntry::Released)
                }
                _ => None,
            };
        }
        self.next_held(current)
            .map(ContinuationAdmissionEntry::Holds)
    }

    /// The entry a reserve, repoint or apply leaves, or `None` when it is
    /// rejected from `current`.
    fn next_held(&self, current: Option<&ContinuationAdmission>) -> Option<ContinuationAdmission> {
        match (self, current) {
            (
                Self::Reserve {
                    session_id,
                    input_id,
                },
                None,
            ) => Some(ContinuationAdmission::Reserved {
                session_id: session_id.clone(),
                input_id: input_id.clone(),
            }),
            (
                Self::Reserve {
                    session_id,
                    input_id,
                },
                Some(reserved @ ContinuationAdmission::Reserved { .. }),
            ) if reserved.session_id() == session_id && reserved.input_id() == input_id => {
                Some(reserved.clone())
            }
            (
                Self::Repoint {
                    from,
                    session_id,
                    input_id,
                },
                Some(ContinuationAdmission::Reserved {
                    session_id: reserved,
                    ..
                }),
            ) if reserved == from => Some(ContinuationAdmission::Reserved {
                session_id: session_id.clone(),
                input_id: input_id.clone(),
            }),
            (
                Self::Apply {
                    session_id,
                    input_id,
                },
                Some(ContinuationAdmission::Reserved {
                    session_id: reserved,
                    ..
                }),
            ) if reserved == session_id => Some(ContinuationAdmission::Applied {
                session_id: session_id.clone(),
                input_id: input_id.clone(),
            }),
            (
                Self::Apply {
                    session_id,
                    input_id,
                },
                Some(applied @ ContinuationAdmission::Applied { .. }),
            ) if applied.session_id() == session_id && applied.input_id() == input_id => {
                Some(applied.clone())
            }
            _ => None,
        }
    }
}

/// Outcome of a [`ContinuationAdmissionTransition`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContinuationAdmissionOutcome {
    /// The entry now holds this state.
    Transitioned(ContinuationAdmission),
    /// The reservation was removed
    /// ([`ContinuationAdmissionTransition::Release`]).
    Released,
    /// The transition is not legal from `current`; nothing was written.
    Rejected {
        current: Option<ContinuationAdmission>,
    },
}

/// Outcome of a delivery commit that also binds a continuation key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyedRuntimeDeliveryCasOutcome {
    /// Authority, row and binding committed together.
    Applied(RuntimeDeliveryAuthorityRecord),
    /// The authority revision moved; nothing was written.
    Conflict(Option<RuntimeDeliveryAuthorityRecord>),
    /// The `(owner, key)` pair is already bound; nothing was written.
    KeyAlreadyBound(ContinuationKeyBinding),
}

fn validated_compaction_projection_intents(
    session: &meerkat_core::Session,
) -> Result<Vec<meerkat_core::CompactionProjectionIntent>, RuntimeStoreError> {
    session
        .validated_compaction_projection_intents()
        .map_err(|error| RuntimeStoreError::WriteFailed(error.to_string()))
}

/// Clear one finalized compaction intent from the ordinary session document.
///
/// Physical currentness remains store-owned; mutating this domain payload
/// neither consumes nor mints persistence authority.
pub(crate) fn complete_compaction_projection_intent(
    session: &mut meerkat_core::Session,
    projection: &meerkat_core::CompactionProjectionId,
) -> Result<(), RuntimeStoreError> {
    session
        .complete_compaction_projection_intent(projection)
        .map_err(|error| RuntimeStoreError::WriteFailed(error.to_string()))?;
    Ok(())
}

/// Runtime binding facts selected by generated MeerkatMachine authority.
///
/// RuntimeStore implementations persist and read these facts as part of a
/// machine lifecycle snapshot. The commit token that writes these facts stays
/// crate-private so compatibility callers cannot mint replacement lifecycle
/// truth.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MachineLifecycleBindingFacts {
    agent_runtime_id: Option<String>,
    fence_token: Option<u64>,
    runtime_generation: Option<u64>,
    runtime_epoch_id: Option<String>,
}

/// Durable identity receipt for the last completed supervisor revoke.
///
/// This is not a live supervisor binding and carries no route address. It is
/// only the identity/key/epoch witness needed to authorize an exact duplicate
/// revoke response after a cold restart; the current authenticated request
/// supplies its current route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevokedSupervisorReceipt {
    peer_id: String,
    signing_public_key: String,
    epoch: u64,
}

/// Durable current supervisor binding used to authenticate terminal retry
/// traffic after a cold runtime restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupervisorBindingReceipt {
    name: String,
    peer_id: String,
    address: String,
    signing_public_key: String,
    epoch: u64,
}

/// Durable in-flight supervisor revocation receipt.
///
/// This is the closed-world hand-off between generated machine authority and
/// the concrete router mutation.  It deliberately retains the complete prior
/// route so a cold runtime can authenticate an exact retry and re-materialize
/// the generated remove obligation without resurrecting a live binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupervisorRevocationPendingReceipt {
    name: String,
    peer_id: String,
    address: String,
    signing_public_key: String,
    epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupervisorRotationPersistencePhase {
    PreviousRevokePending,
    NextPublishPending,
    Completed,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupervisorRotationRejection {
    OperationConflict,
    NotBound,
    SenderMismatch,
    TargetEpochNotAdvanced,
    InvalidTarget,
    UnsupportedProtocolVersion,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupervisorRotationReceipt {
    operation_id: meerkat_contracts::wire::supervisor_bridge::SupervisorRotationOperationId,
    phase: SupervisorRotationPersistencePhase,
    rejection: Option<SupervisorRotationRejection>,
    previous: SupervisorBindingReceipt,
    next: SupervisorBindingReceipt,
}

impl SupervisorRotationReceipt {
    pub(crate) fn new(
        operation_id: meerkat_contracts::wire::supervisor_bridge::SupervisorRotationOperationId,
        phase: SupervisorRotationPersistencePhase,
        rejection: Option<SupervisorRotationRejection>,
        previous: SupervisorBindingReceipt,
        next: SupervisorBindingReceipt,
    ) -> Self {
        Self {
            operation_id,
            phase,
            rejection,
            previous,
            next,
        }
    }

    pub fn operation_id(
        &self,
    ) -> meerkat_contracts::wire::supervisor_bridge::SupervisorRotationOperationId {
        self.operation_id
    }

    pub fn phase(&self) -> SupervisorRotationPersistencePhase {
        self.phase
    }

    pub fn rejection(&self) -> Option<SupervisorRotationRejection> {
        self.rejection
    }

    pub fn previous(&self) -> &SupervisorBindingReceipt {
        &self.previous
    }

    pub fn next(&self) -> &SupervisorBindingReceipt {
        &self.next
    }
}

impl SupervisorBindingReceipt {
    pub(crate) fn new(
        name: String,
        peer_id: String,
        address: String,
        signing_public_key: String,
        epoch: u64,
    ) -> Self {
        Self {
            name,
            peer_id,
            address,
            signing_public_key,
            epoch,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn peer_id(&self) -> &str {
        &self.peer_id
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn signing_public_key(&self) -> &str {
        &self.signing_public_key
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }
}

impl RevokedSupervisorReceipt {
    pub(crate) fn new(peer_id: String, signing_public_key: String, epoch: u64) -> Self {
        Self {
            peer_id,
            signing_public_key,
            epoch,
        }
    }

    pub fn peer_id(&self) -> &str {
        &self.peer_id
    }

    pub fn signing_public_key(&self) -> &str {
        &self.signing_public_key
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }
}

impl SupervisorRevocationPendingReceipt {
    pub(crate) fn new(
        name: String,
        peer_id: String,
        address: String,
        signing_public_key: String,
        epoch: u64,
    ) -> Self {
        Self {
            name,
            peer_id,
            address,
            signing_public_key,
            epoch,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn peer_id(&self) -> &str {
        &self.peer_id
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn signing_public_key(&self) -> &str {
        &self.signing_public_key
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }
}

/// Closed durable supervisor authority state. Each variant owns one complete
/// recovery shape; terminal rotation receipts retain their exact operation and
/// participant descriptors for idempotent submission and later observation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SupervisorAuthoritySnapshot {
    #[default]
    UnboundNoReceipt,
    Bound(SupervisorBindingReceipt),
    RevocationPending(SupervisorRevocationPendingReceipt),
    RotationOperation(SupervisorRotationReceipt),
    RevokedReceipt(RevokedSupervisorReceipt),
    WithRotationHistory {
        current: Box<SupervisorAuthoritySnapshot>,
        terminal_receipts: std::collections::BTreeMap<
            meerkat_contracts::wire::supervisor_bridge::SupervisorRotationOperationId,
            SupervisorRotationReceipt,
        >,
    },
}

impl MachineLifecycleBindingFacts {
    pub(crate) fn new(
        agent_runtime_id: Option<String>,
        fence_token: Option<u64>,
        runtime_generation: Option<u64>,
        runtime_epoch_id: Option<String>,
    ) -> Self {
        Self {
            agent_runtime_id,
            fence_token,
            runtime_generation,
            runtime_epoch_id,
        }
    }

    pub fn agent_runtime_id(&self) -> Option<&str> {
        self.agent_runtime_id.as_deref()
    }

    pub fn fence_token(&self) -> Option<u64> {
        self.fence_token
    }

    pub fn runtime_generation(&self) -> Option<u64> {
        self.runtime_generation
    }

    pub fn runtime_epoch_id(&self) -> Option<&str> {
        self.runtime_epoch_id.as_deref()
    }
}

/// Exact content version of one observed machine-lifecycle row.
///
/// The version is the domain-prefixed SHA-256 digest of the raw stored bytes,
/// not a decoded projection. It therefore remains a valid target-local CAS
/// witness for unsupported and malformed rows as well as current records.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MachineLifecycleObservationVersion(String);

impl MachineLifecycleObservationVersion {
    /// Derive the exact target-local compare token for opaque stored bytes.
    ///
    /// Custom [`RuntimeStore`] implementations use the same constructor for
    /// both observations and successful CAS receipts; no decoded lifecycle
    /// shape is allowed to stand in for the physical row version.
    pub fn from_raw_record(bytes: &[u8]) -> Self {
        Self(format!("sha256:{:x}", Sha256::digest(bytes)))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Independently observed run-binding atoms.
///
/// A torn row may contain exactly one side of this pair. The store preserves
/// that shape; the generated reconciler, not the decoder, decides whether it
/// can be normalized.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineLifecyclePreRunPhase {
    Idle,
    Attached,
    Retired,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MachineLifecycleRunFacts {
    current_run_id: Option<RunId>,
    pre_run_phase: Option<MachineLifecyclePreRunPhase>,
}

impl MachineLifecycleRunFacts {
    pub(crate) fn new(
        current_run_id: Option<RunId>,
        pre_run_phase: Option<MachineLifecyclePreRunPhase>,
    ) -> Self {
        Self {
            current_run_id,
            pre_run_phase,
        }
    }

    #[must_use]
    pub fn current_run_id(&self) -> Option<&RunId> {
        self.current_run_id.as_ref()
    }

    #[must_use]
    pub fn pre_run_phase(&self) -> Option<MachineLifecyclePreRunPhase> {
        self.pre_run_phase
    }
}

/// Decoded runtime-lifecycle observation.
///
/// The lifecycle phase, four binding atoms, and two run atoms remain
/// independently optional. This type deliberately represents partial tuples
/// such as `current_run_id = Some` with `pre_run_phase = None` instead of
/// rejecting them as an impossible transition shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedMachineLifecycleObservation {
    record_version: u16,
    runtime_state: Option<RuntimeState>,
    binding: MachineLifecycleBindingFacts,
    run: MachineLifecycleRunFacts,
    supervisor_authority: SupervisorAuthoritySnapshot,
    unregister_progress: Option<MachineUnregisterProgressSnapshot>,
    live_bridge_recovery: crate::live_execution::LiveBridgeRecoveryImage,
    placement_witness: Option<MachineLifecycleBindingFacts>,
}

impl DecodedMachineLifecycleObservation {
    #[must_use]
    pub fn record_version(&self) -> u16 {
        self.record_version
    }

    #[must_use]
    pub fn runtime_state(&self) -> Option<RuntimeState> {
        self.runtime_state
    }

    #[must_use]
    pub fn binding(&self) -> &MachineLifecycleBindingFacts {
        &self.binding
    }

    #[must_use]
    pub fn run(&self) -> &MachineLifecycleRunFacts {
        &self.run
    }

    #[must_use]
    pub fn supervisor_authority(&self) -> &SupervisorAuthoritySnapshot {
        &self.supervisor_authority
    }

    #[must_use]
    pub fn unregister_progress(&self) -> Option<&MachineUnregisterProgressSnapshot> {
        self.unregister_progress.as_ref()
    }

    pub(crate) fn live_bridge_recovery(&self) -> &crate::live_execution::LiveBridgeRecoveryImage {
        &self.live_bridge_recovery
    }

    /// The complete runtime placement a predecessor settlement keeps in the
    /// row between its internal registration and its sweep commit (record
    /// version 7); `None` for every other row. The lifecycle classifier
    /// never reads it.
    #[must_use]
    pub fn placement_witness(&self) -> Option<&MachineLifecycleBindingFacts> {
        self.placement_witness.as_ref()
    }
}

/// Lossless classification of one physical machine-lifecycle row.
///
/// Transport failures remain [`RuntimeStoreError`] values. Every successfully
/// read row is classified without collapsing unsupported or corrupt bytes into
/// absence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineLifecycleObservation {
    Missing,
    Decoded {
        record: DecodedMachineLifecycleObservation,
        version: MachineLifecycleObservationVersion,
    },
    Unsupported {
        record_version: u64,
        evidence_digest: String,
        version: MachineLifecycleObservationVersion,
    },
    Malformed {
        record_version: Option<u64>,
        evidence_digest: String,
        version: MachineLifecycleObservationVersion,
        detail: String,
    },
}

impl MachineLifecycleObservation {
    /// Losslessly classify one successfully read physical lifecycle row.
    ///
    /// This is the canonical adapter seam for custom stores. Transport
    /// failure stays an outer [`RuntimeStoreError`]; every byte sequence read
    /// successfully becomes Decoded, Unsupported, or Malformed here.
    #[must_use]
    pub fn from_raw_record(bytes: &[u8]) -> Self {
        classify_machine_lifecycle_record(bytes)
    }

    #[must_use]
    pub fn version(&self) -> Option<&MachineLifecycleObservationVersion> {
        match self {
            Self::Missing => None,
            Self::Decoded { version, .. }
            | Self::Unsupported { version, .. }
            | Self::Malformed { version, .. } => Some(version),
        }
    }

    #[must_use]
    pub fn evidence_digest(&self) -> Option<&str> {
        match self {
            Self::Unsupported {
                evidence_digest, ..
            }
            | Self::Malformed {
                evidence_digest, ..
            } => Some(evidence_digest),
            Self::Missing | Self::Decoded { .. } => None,
        }
    }
}

/// Target-local precondition for lifecycle normalization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineLifecycleExpectedVersion {
    Missing,
    Version(MachineLifecycleObservationVersion),
}

impl MachineLifecycleObservation {
    /// Exact target-local precondition represented by this observation.
    ///
    /// Missing is a first-class compare value. Every present row, including
    /// unsupported and malformed bytes, is compared by its raw-content
    /// version rather than by a decoded projection.
    #[must_use]
    pub fn expected_version(&self) -> MachineLifecycleExpectedVersion {
        self.version()
            .map_or(MachineLifecycleExpectedVersion::Missing, |version| {
                MachineLifecycleExpectedVersion::Version(version.clone())
            })
    }
}

/// Result of executing one synchronous target write under an external fence.
///
/// The fence is deliberately runtime-generic. A caller may back it with a
/// lease, process-incarnation lock, or another authority source without the
/// runtime store depending on that owner's domain types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeStoreWriteFenceOutcome {
    /// The fence was current and invoked the supplied operation exactly once.
    Applied,
    /// Durable authority was superseded. The operation was not invoked.
    Conflict { reason: String },
    /// Authority could not be checked temporarily. The operation was not
    /// invoked and the caller should retry after re-observation.
    Backoff { reason: String },
}

/// Synchronous authority guard for a RuntimeStore target write.
///
/// Implementations MUST retain their authority serialization guard for the
/// full duration of `operation`, invoke it exactly once only when authority is
/// current, and never invoke it for Conflict or Backoff. The operation is
/// synchronous by design so built-in stores can call it inside their own lock
/// or transaction immediately before the target write. Time-bounded authority
/// must be evaluated using the authority store's own clock while that guard is
/// held, never a caller-supplied observation timestamp. Once a successful
/// operation returns, the fence must return Applied without a new fallible
/// boundary. The caller defensively treats a successful target operation as
/// Applied even if a fence implementation then returns a contradictory result.
/// Implementations must not re-enter the same RuntimeStore from this callback.
///
/// `execute_if_current` never waits beyond its own I/O: an authority that is
/// busy answers Backoff at once. A caller may therefore call it while holding
/// an async lock other tasks need, provided it retries a Backoff the way the
/// built-in callers do: release the lock, pause, re-observe and try again,
/// within a bound.
///
/// [`Self::execute_if_current_blocking`] is the bounded-wait entry, for a
/// caller that is already on a blocking thread, such as the SQLite runtime
/// store inside its blocking tasks. There an implementation may wait, for a
/// bounded time, for an authority guard that `execute_if_current` would
/// answer Backoff for at once. An async caller never calls it.
pub trait RuntimeStoreWriteFence: Send + Sync {
    fn execute_if_current(
        &self,
        operation: Box<dyn FnOnce() -> Result<(), RuntimeStoreError> + '_>,
    ) -> Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError>;

    /// [`Self::execute_if_current`] for a caller on a blocking thread: the
    /// same contract, except that the implementation may block the thread
    /// for a bounded time waiting for its authority guard before it answers
    /// Backoff. The default waits no longer than `execute_if_current`.
    fn execute_if_current_blocking(
        &self,
        operation: Box<dyn FnOnce() -> Result<(), RuntimeStoreError> + '_>,
    ) -> Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError> {
        self.execute_if_current(operation)
    }

    /// How long a caller that holds an async lock retries this fence while
    /// it answers [`RuntimeStoreWriteFenceOutcome::Backoff`], releasing the
    /// lock between attempts, before it reports the Backoff. The default is
    /// two seconds. A fence whose authority guard waits for a host store
    /// commit answers the host's declared longest commit
    /// ([`meerkat_core::host_store::FenceTiming::max_commit_latency`]).
    fn backoff_retry_bound(&self) -> std::time::Duration {
        FENCE_BACKOFF_RETRY_BOUND
    }
}

/// One subject cut under the backend's actual tool-grant writer fence.
/// The store carries only opaque grant bytes, as in `list_tool_grants`.
pub struct FencedToolGrants {
    pub rows: std::collections::BTreeMap<String, Vec<(String, Vec<u8>)>>,
    pub guard: Box<dyn Send>,
}

/// Which entry of a [`RuntimeStoreWriteFence`] a fenced write goes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FenceEntry {
    /// [`RuntimeStoreWriteFence::execute_if_current`]: no wait for the
    /// authority's guard.
    Immediate,
    /// [`RuntimeStoreWriteFence::execute_if_current_blocking`]: a bounded
    /// wait, on a blocking thread only.
    Blocking,
}

pub(crate) fn execute_runtime_store_write_fence(
    write_fence: &dyn RuntimeStoreWriteFence,
    operation: impl FnOnce() -> Result<(), RuntimeStoreError>,
) -> Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError> {
    execute_write_fence_through(write_fence, FenceEntry::Immediate, operation)
}

/// [`execute_runtime_store_write_fence`] through the fence's bounded-wait
/// entry. It can block the calling thread for the fence's bound, so only a
/// caller on a blocking thread calls it: the SQLite store, inside its
/// blocking tasks.
#[cfg_attr(not(feature = "sqlite-store"), allow(dead_code))]
pub(crate) fn execute_runtime_store_write_fence_blocking(
    write_fence: &dyn RuntimeStoreWriteFence,
    operation: impl FnOnce() -> Result<(), RuntimeStoreError>,
) -> Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError> {
    execute_write_fence_through(write_fence, FenceEntry::Blocking, operation)
}

fn execute_write_fence_through(
    write_fence: &dyn RuntimeStoreWriteFence,
    entry: FenceEntry,
    operation: impl FnOnce() -> Result<(), RuntimeStoreError>,
) -> Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError> {
    let invoked = std::cell::Cell::new(false);
    let operation_result = std::cell::RefCell::new(None);
    let checked_operation = || {
        invoked.set(true);
        let result = operation();
        *operation_result.borrow_mut() = Some(result.clone());
        result
    };
    let fence_result = match entry {
        FenceEntry::Immediate => write_fence.execute_if_current(Box::new(checked_operation)),
        FenceEntry::Blocking => {
            write_fence.execute_if_current_blocking(Box::new(checked_operation))
        }
    };
    let operation_result = operation_result.borrow_mut().take();
    if invoked.get() {
        return match operation_result {
            Some(Ok(())) => {
                // The target publication is canonical. A fence implementation
                // that introduces a later error or contradictory disposition
                // must not turn an already-committed write into a false
                // rejection at the caller.
                Ok(RuntimeStoreWriteFenceOutcome::Applied)
            }
            Some(Err(error)) => Err(error),
            None => Err(RuntimeStoreError::Internal(
                "runtime write fence invoked the target operation without preserving its result"
                    .to_string(),
            )),
        };
    }
    if operation_result.is_some() {
        return Err(RuntimeStoreError::Internal(
            "runtime write fence preserved an operation result without invoking the operation"
                .to_string(),
        ));
    }
    match fence_result? {
        RuntimeStoreWriteFenceOutcome::Conflict { reason } => {
            Ok(RuntimeStoreWriteFenceOutcome::Conflict { reason })
        }
        RuntimeStoreWriteFenceOutcome::Backoff { reason } => {
            Ok(RuntimeStoreWriteFenceOutcome::Backoff { reason })
        }
        RuntimeStoreWriteFenceOutcome::Applied => Err(RuntimeStoreError::Internal(
            "runtime write fence returned Applied without invoking the target operation"
                .to_string(),
        )),
    }
}

/// Execute one already-prepared physical target write under an optional
/// external authority fence.
///
/// Backends call this only while holding their own row lock or transaction.
/// The closure must contain the target publication itself (for SQLite, the
/// transaction commit), not merely staging work that can later be rolled back
/// or committed outside the external guard.
pub(crate) fn execute_optional_runtime_store_target_write<T>(
    write_fence: Option<&dyn RuntimeStoreWriteFence>,
    operation: impl FnOnce() -> Result<T, RuntimeStoreError>,
) -> Result<T, RuntimeStoreError> {
    execute_optional_target_write_through(write_fence, FenceEntry::Immediate, operation)
}

/// [`execute_optional_runtime_store_target_write`] through the fence's
/// bounded-wait entry: on a blocking thread only, as
/// [`execute_runtime_store_write_fence_blocking`].
#[cfg_attr(not(feature = "sqlite-store"), allow(dead_code))]
pub(crate) fn execute_optional_runtime_store_target_write_blocking<T>(
    write_fence: Option<&dyn RuntimeStoreWriteFence>,
    operation: impl FnOnce() -> Result<T, RuntimeStoreError>,
) -> Result<T, RuntimeStoreError> {
    execute_optional_target_write_through(write_fence, FenceEntry::Blocking, operation)
}

fn execute_optional_target_write_through<T>(
    write_fence: Option<&dyn RuntimeStoreWriteFence>,
    entry: FenceEntry,
    operation: impl FnOnce() -> Result<T, RuntimeStoreError>,
) -> Result<T, RuntimeStoreError> {
    let Some(write_fence) = write_fence else {
        return operation();
    };
    let result = std::cell::RefCell::new(None);
    let outcome = execute_write_fence_through(write_fence, entry, || {
        let value = operation()?;
        *result.borrow_mut() = Some(value);
        Ok(())
    })?;
    match outcome {
        RuntimeStoreWriteFenceOutcome::Applied => result.into_inner().ok_or_else(|| {
            RuntimeStoreError::Internal(
                "runtime write fence applied without returning the target result".to_string(),
            )
        }),
        RuntimeStoreWriteFenceOutcome::Conflict { reason } => {
            Err(RuntimeStoreError::WriteFenceConflict { reason })
        }
        RuntimeStoreWriteFenceOutcome::Backoff { reason } => {
            Err(RuntimeStoreError::WriteFenceBackoff { reason })
        }
    }
}

/// How long a fenced write whose caller holds an async lock retries a fence
/// that answers [`RuntimeStoreWriteFenceOutcome::Backoff`], unless the fence
/// declares another bound ([`RuntimeStoreWriteFence::backoff_retry_bound`]).
///
/// Such a caller cannot wait inside the fence: the wait would block its
/// thread while it holds a lock other tasks need. Between attempts it
/// releases the lock and pauses, and each attempt re-observes what it
/// writes. Past this bound it reports the Backoff, as it did at once before.
/// The SQLite identity fence answers Backoff while a convergence-status
/// commit holds the mob database's write lock across its fsync; a bound of a
/// few such commits lets an actuation through instead of losing to the next
/// status write every time.
pub(crate) const FENCE_BACKOFF_RETRY_BOUND: std::time::Duration = std::time::Duration::from_secs(2);

/// The first pause between two fence attempts; each pause doubles, up to
/// [`FENCE_BACKOFF_MAX_PAUSE`].
const FENCE_BACKOFF_FIRST_PAUSE: std::time::Duration = std::time::Duration::from_millis(5);
const FENCE_BACKOFF_MAX_PAUSE: std::time::Duration = std::time::Duration::from_millis(50);

/// The retry policy of a fenced write whose caller holds an async lock.
/// Each attempt takes the caller's lock, re-observes what it writes and
/// runs one fence attempt. After an attempt the fence answered with
/// Backoff, the caller releases the lock and calls [`Self::pause`].
#[derive(Debug)]
pub(crate) struct FenceBackoffRetry {
    /// How long the retries last: the fence's declared bound.
    bound: std::time::Duration,
    /// Set at the first pause, so a write the fence admits at once reads no
    /// clock.
    deadline: Option<crate::tokio::time::Instant>,
    pause: std::time::Duration,
}

impl FenceBackoffRetry {
    /// The retry policy for writes through `fence`, bounded by
    /// [`RuntimeStoreWriteFence::backoff_retry_bound`] (the default bound
    /// when there is no fence, which never answers Backoff).
    pub(crate) fn for_fence(fence: Option<&dyn RuntimeStoreWriteFence>) -> Self {
        Self {
            bound: fence.map_or(FENCE_BACKOFF_RETRY_BOUND, |fence| {
                fence.backoff_retry_bound()
            }),
            deadline: None,
            pause: std::time::Duration::ZERO,
        }
    }

    /// Wait before the next attempt and return `true`, or return `false`
    /// once the bound has passed: the caller then reports the Backoff.
    pub(crate) async fn pause(&mut self) -> bool {
        let now = crate::tokio::time::Instant::now();
        let deadline = *self.deadline.get_or_insert_with(|| now + self.bound);
        if now >= deadline {
            return false;
        }
        self.pause = if self.pause.is_zero() {
            FENCE_BACKOFF_FIRST_PAUSE
        } else {
            (self.pause * 2).min(FENCE_BACKOFF_MAX_PAUSE)
        };
        crate::tokio::time::sleep(self.pause.min(deadline - now)).await;
        true
    }
}

/// Result of a target-local lifecycle CAS performed under an external fence.
///
/// Applied and AlreadyExact carry the exact decoded row used to construct the
/// fresh process-local registration. Callers never receive or construct a
/// MachineLifecycleCommit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FencedMachineLifecycleCasOutcome {
    Applied {
        record: DecodedMachineLifecycleObservation,
        version: MachineLifecycleObservationVersion,
    },
    AlreadyExact {
        record: DecodedMachineLifecycleObservation,
        version: MachineLifecycleObservationVersion,
    },
    Conflict {
        current: MachineLifecycleObservation,
    },
    FenceConflict {
        reason: String,
    },
    FenceBackoff {
        reason: String,
    },
}

/// Result of a target-local lifecycle compare-and-swap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineLifecycleCasOutcome {
    Applied {
        version: MachineLifecycleObservationVersion,
    },
    Conflict {
        current: MachineLifecycleObservation,
    },
}

/// Durable read-back shape for machine-owned lifecycle state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineLifecycleSnapshot {
    runtime_state: RuntimeState,
    binding: MachineLifecycleBindingFacts,
    run: MachineLifecycleRunFacts,
    supervisor_authority: SupervisorAuthoritySnapshot,
    unregister_progress: Option<MachineUnregisterProgressSnapshot>,
    live_bridge_recovery: crate::live_execution::LiveBridgeRecoveryImage,
    placement_witness: Option<MachineLifecycleBindingFacts>,
}

/// Durable generated unregister-saga progress needed to resume an interrupted
/// Draining epoch without reconstructing missing producer outcomes in shell
/// code.
///
/// A host reads it from the session runtime's lifecycle row while its
/// unregister is in progress ([`RuntimeStore::observe_machine_lifecycle`],
/// then [`DecodedMachineLifecycleObservation::unregister_progress`]):
/// [`Self::requeue_max_age_ms`] and [`Self::keeps_recovered_inputs`] name the
/// disposition that applies, the one the unregister began with. The caller
/// that started or joined the unregister reads it from its own answer
/// instead, without polling and also once the unregister completed
/// ([`crate::RuntimeSessionUnregisterObserver::queued_inputs`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineUnregisterProgressSnapshot {
    runtime_loop_drain_pending: bool,
    comms_drain_exit_pending: bool,
    completion_waiter_drain_pending: bool,
    runtime_loop_forced_abort: bool,
    comms_drain_forced_abort: bool,
    /// The max age, in milliseconds, of the queued inputs this unregister
    /// keeps for the next start; `None` when it stops them.
    requeue_max_age_ms: Option<u64>,
    /// Whether this unregister keeps every input its registration recovered
    /// exactly as the store holds it (the rollback of a materialization that
    /// never served), except the inputs bound to a run marked resumable
    /// whose stop was asked, which end as stopped. Never set with a requeue
    /// max age.
    keeps_recovered_inputs: bool,
}

impl MachineUnregisterProgressSnapshot {
    pub(crate) fn new(
        runtime_loop_drain_pending: bool,
        comms_drain_exit_pending: bool,
        completion_waiter_drain_pending: bool,
        runtime_loop_forced_abort: bool,
        comms_drain_forced_abort: bool,
    ) -> Self {
        Self {
            runtime_loop_drain_pending,
            comms_drain_exit_pending,
            completion_waiter_drain_pending,
            runtime_loop_forced_abort,
            comms_drain_forced_abort,
            requeue_max_age_ms: None,
            keeps_recovered_inputs: false,
        }
    }

    /// This progress with the unregister's requeue max age: `Some` when it
    /// began with the requeue disposition.
    #[must_use]
    pub(crate) fn with_requeue_max_age_ms(mut self, requeue_max_age_ms: Option<u64>) -> Self {
        self.requeue_max_age_ms = requeue_max_age_ms;
        self
    }

    /// The max age, in whole milliseconds, of the queued inputs the
    /// unregister keeps for the next start: `Some` when the machine recorded
    /// requeue for it, `None` for a stop or a keep. This is the disposition
    /// that applies: a call that joined the unregister already in progress
    /// kept the one it began with, whatever that call passed.
    pub fn requeue_max_age_ms(&self) -> Option<u64> {
        self.requeue_max_age_ms
    }

    /// This progress keeping, or not, every input its registration
    /// recovered, except the inputs bound to a run marked resumable whose
    /// stop was asked: `true` when the unregister began with the keep
    /// disposition.
    #[must_use]
    pub(crate) fn with_keeps_recovered_inputs(mut self, keeps_recovered_inputs: bool) -> Self {
        self.keeps_recovered_inputs = keeps_recovered_inputs;
        self
    }

    /// Whether the machine recorded keep for the unregister: every input its
    /// registration recovered stays exactly as the store holds it, except the
    /// inputs bound to a run marked resumable whose stop was asked, which end
    /// as stopped. Like [`Self::requeue_max_age_ms`], the disposition that
    /// applies, never a joining call's.
    pub fn keeps_recovered_inputs(&self) -> bool {
        self.keeps_recovered_inputs
    }

    /// Whether the unregister keeps inputs for the next start: a requeue or
    /// a keep.
    fn keeps_inputs(&self) -> bool {
        self.requeue_max_age_ms.is_some() || self.keeps_recovered_inputs
    }

    pub(crate) fn runtime_loop_drain_pending(&self) -> bool {
        self.runtime_loop_drain_pending
    }

    pub(crate) fn comms_drain_exit_pending(&self) -> bool {
        self.comms_drain_exit_pending
    }

    pub(crate) fn completion_waiter_drain_pending(&self) -> bool {
        self.completion_waiter_drain_pending
    }

    pub(crate) fn runtime_loop_forced_abort(&self) -> bool {
        self.runtime_loop_forced_abort
    }

    pub(crate) fn comms_drain_forced_abort(&self) -> bool {
        self.comms_drain_forced_abort
    }
}

impl MachineLifecycleSnapshot {
    pub(crate) fn new(
        runtime_state: RuntimeState,
        binding: MachineLifecycleBindingFacts,
        supervisor_authority: SupervisorAuthoritySnapshot,
    ) -> Self {
        Self::new_with_unregister_progress(runtime_state, binding, supervisor_authority, None)
    }

    pub(crate) fn new_with_unregister_progress(
        runtime_state: RuntimeState,
        binding: MachineLifecycleBindingFacts,
        supervisor_authority: SupervisorAuthoritySnapshot,
        unregister_progress: Option<MachineUnregisterProgressSnapshot>,
    ) -> Self {
        Self::new_with_run_and_unregister_progress(
            runtime_state,
            binding,
            MachineLifecycleRunFacts::default(),
            supervisor_authority,
            unregister_progress,
        )
    }

    pub(crate) fn new_with_run_and_unregister_progress(
        runtime_state: RuntimeState,
        binding: MachineLifecycleBindingFacts,
        run: MachineLifecycleRunFacts,
        supervisor_authority: SupervisorAuthoritySnapshot,
        unregister_progress: Option<MachineUnregisterProgressSnapshot>,
    ) -> Self {
        Self::new_with_run_unregister_progress_and_live_bridge(
            runtime_state,
            binding,
            run,
            supervisor_authority,
            unregister_progress,
            crate::live_execution::LiveBridgeRecoveryImage::default(),
        )
    }

    pub(crate) fn new_with_run_unregister_progress_and_live_bridge(
        runtime_state: RuntimeState,
        binding: MachineLifecycleBindingFacts,
        run: MachineLifecycleRunFacts,
        supervisor_authority: SupervisorAuthoritySnapshot,
        unregister_progress: Option<MachineUnregisterProgressSnapshot>,
        live_bridge_recovery: crate::live_execution::LiveBridgeRecoveryImage,
    ) -> Self {
        Self {
            runtime_state,
            binding,
            run,
            supervisor_authority,
            unregister_progress,
            live_bridge_recovery,
            placement_witness: None,
        }
    }

    /// This snapshot carrying `placement_witness`, the complete runtime
    /// placement a predecessor settlement keeps in the row between its
    /// internal registration and its sweep commit.
    #[must_use]
    pub(crate) fn with_placement_witness(
        mut self,
        placement_witness: Option<MachineLifecycleBindingFacts>,
    ) -> Self {
        self.placement_witness = placement_witness;
        self
    }

    /// Runtime state selected by the owning MeerkatMachine transition.
    pub fn runtime_state(&self) -> RuntimeState {
        self.runtime_state
    }

    /// Runtime binding facts selected by the owning MeerkatMachine transition.
    pub fn binding(&self) -> &MachineLifecycleBindingFacts {
        &self.binding
    }

    /// Independently persisted run-binding atoms.
    pub fn run(&self) -> &MachineLifecycleRunFacts {
        &self.run
    }

    pub fn supervisor_authority(&self) -> &SupervisorAuthoritySnapshot {
        &self.supervisor_authority
    }

    pub fn unregister_progress(&self) -> Option<&MachineUnregisterProgressSnapshot> {
        self.unregister_progress.as_ref()
    }

    pub(crate) fn live_bridge_recovery(&self) -> &crate::live_execution::LiveBridgeRecoveryImage {
        &self.live_bridge_recovery
    }

    /// The placement witness this snapshot carries, if any.
    pub fn placement_witness(&self) -> Option<&MachineLifecycleBindingFacts> {
        self.placement_witness.as_ref()
    }
}

#[allow(
    clippy::option_option,
    reason = "serde distinguishes missing from explicit null"
)]
fn deserialize_present_nullable<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    <Option<T> as serde::Deserialize>::deserialize(deserializer).map(Some)
}

#[allow(
    clippy::option_option,
    reason = "serde distinguishes missing from explicit null"
)]
fn require_present_nullable<T>(
    value: Option<Option<T>>,
    field: &str,
) -> Result<Option<T>, RuntimeStoreError> {
    value.ok_or_else(|| {
        RuntimeStoreError::ReadFailed(format!(
            "machine lifecycle field {field} is required (explicit null is allowed)"
        ))
    })
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MachineLifecycleBindingFactsStoreWire {
    #[allow(
        clippy::option_option,
        reason = "serde distinguishes missing from explicit null"
    )]
    #[serde(default, deserialize_with = "deserialize_present_nullable")]
    agent_runtime_id: Option<Option<String>>,
    #[allow(
        clippy::option_option,
        reason = "serde distinguishes missing from explicit null"
    )]
    #[serde(default, deserialize_with = "deserialize_present_nullable")]
    fence_token: Option<Option<u64>>,
    #[allow(
        clippy::option_option,
        reason = "serde distinguishes missing from explicit null"
    )]
    #[serde(default, deserialize_with = "deserialize_present_nullable")]
    runtime_generation: Option<Option<u64>>,
    #[allow(
        clippy::option_option,
        reason = "serde distinguishes missing from explicit null"
    )]
    #[serde(default, deserialize_with = "deserialize_present_nullable")]
    runtime_epoch_id: Option<Option<String>>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MachineLifecycleBindingFactsStoreWireV1 {
    agent_runtime_id: Option<String>,
    fence_token: Option<u64>,
    runtime_generation: Option<u64>,
    runtime_epoch_id: Option<String>,
}

impl From<&MachineLifecycleBindingFacts> for MachineLifecycleBindingFactsStoreWire {
    fn from(binding: &MachineLifecycleBindingFacts) -> Self {
        Self {
            agent_runtime_id: Some(binding.agent_runtime_id().map(ToOwned::to_owned)),
            fence_token: Some(binding.fence_token()),
            runtime_generation: Some(binding.runtime_generation()),
            runtime_epoch_id: Some(binding.runtime_epoch_id().map(ToOwned::to_owned)),
        }
    }
}

impl TryFrom<MachineLifecycleBindingFactsStoreWire> for MachineLifecycleBindingFacts {
    type Error = RuntimeStoreError;

    fn try_from(binding: MachineLifecycleBindingFactsStoreWire) -> Result<Self, Self::Error> {
        Ok(Self::new(
            require_present_nullable(binding.agent_runtime_id, "binding.agent_runtime_id")?,
            require_present_nullable(binding.fence_token, "binding.fence_token")?,
            require_present_nullable(binding.runtime_generation, "binding.runtime_generation")?,
            require_present_nullable(binding.runtime_epoch_id, "binding.runtime_epoch_id")?,
        ))
    }
}

impl From<MachineLifecycleBindingFactsStoreWireV1> for MachineLifecycleBindingFacts {
    fn from(binding: MachineLifecycleBindingFactsStoreWireV1) -> Self {
        Self::new(
            binding.agent_runtime_id,
            binding.fence_token,
            binding.runtime_generation,
            binding.runtime_epoch_id,
        )
    }
}

#[derive(serde::Serialize)]
#[serde(deny_unknown_fields)]
struct MachineLifecycleSnapshotStoreWire {
    record_version: u16,
    runtime_state: RuntimeState,
    binding: MachineLifecycleBindingFactsStoreWire,
    current_run_id: Option<RunId>,
    pre_run_phase: Option<MachineLifecyclePreRunPhase>,
    supervisor_authority: SupervisorAuthoritySnapshotStoreWire,
    unregister_progress: Option<MachineUnregisterProgressSnapshotStoreWire>,
    live_bridge_recovery: crate::live_execution::LiveBridgeRecoveryImage,
    /// Present only on a version 7 record.
    #[serde(skip_serializing_if = "Option::is_none")]
    placement_witness: Option<MachineLifecycleBindingFactsStoreWire>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MachineLifecycleObservationStoreWireV5 {
    record_version: u16,
    #[allow(
        clippy::option_option,
        reason = "serde distinguishes a missing phase from an explicitly absent observed phase"
    )]
    #[serde(default, deserialize_with = "deserialize_present_nullable")]
    runtime_state: Option<Option<RuntimeState>>,
    binding: MachineLifecycleBindingFactsStoreWire,
    #[allow(
        clippy::option_option,
        reason = "serde distinguishes a missing run id from an explicitly absent run id"
    )]
    #[serde(default, deserialize_with = "deserialize_present_nullable")]
    current_run_id: Option<Option<RunId>>,
    #[allow(
        clippy::option_option,
        reason = "serde distinguishes a missing pre-run phase from an explicitly absent phase"
    )]
    #[serde(default, deserialize_with = "deserialize_present_nullable")]
    pre_run_phase: Option<Option<MachineLifecyclePreRunPhase>>,
    supervisor_authority: SupervisorAuthoritySnapshotStoreWire,
    #[allow(
        clippy::option_option,
        reason = "serde distinguishes a missing v5 field from explicit null progress"
    )]
    #[serde(default, deserialize_with = "deserialize_present_nullable")]
    unregister_progress: Option<Option<MachineUnregisterProgressSnapshotStoreWire>>,
    live_bridge_recovery: crate::live_execution::LiveBridgeRecoveryImage,
    /// Required on a version 7 record, refused on every other.
    #[serde(default)]
    placement_witness: Option<MachineLifecycleBindingFactsStoreWire>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MachineLifecycleObservationStoreWireV4 {
    record_version: u16,
    #[allow(
        clippy::option_option,
        reason = "serde distinguishes a missing phase from an explicitly absent observed phase"
    )]
    #[serde(default, deserialize_with = "deserialize_present_nullable")]
    runtime_state: Option<Option<RuntimeState>>,
    binding: MachineLifecycleBindingFactsStoreWire,
    #[allow(
        clippy::option_option,
        reason = "serde distinguishes a missing run id from an explicitly absent run id"
    )]
    #[serde(default, deserialize_with = "deserialize_present_nullable")]
    current_run_id: Option<Option<RunId>>,
    #[allow(
        clippy::option_option,
        reason = "serde distinguishes a missing pre-run phase from an explicitly absent phase"
    )]
    #[serde(default, deserialize_with = "deserialize_present_nullable")]
    pre_run_phase: Option<Option<MachineLifecyclePreRunPhase>>,
    supervisor_authority: SupervisorAuthoritySnapshotStoreWire,
    #[allow(
        clippy::option_option,
        reason = "serde distinguishes a missing v4 field from explicit null progress"
    )]
    #[serde(default, deserialize_with = "deserialize_present_nullable")]
    unregister_progress: Option<Option<MachineUnregisterProgressSnapshotStoreWire>>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MachineLifecycleSnapshotStoreWireV3 {
    record_version: u16,
    runtime_state: RuntimeState,
    binding: MachineLifecycleBindingFactsStoreWire,
    supervisor_authority: SupervisorAuthoritySnapshotStoreWire,
    #[allow(
        clippy::option_option,
        reason = "serde distinguishes a missing v3 field from explicit null progress"
    )]
    #[serde(default, deserialize_with = "deserialize_present_nullable")]
    unregister_progress: Option<Option<MachineUnregisterProgressSnapshotStoreWire>>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MachineLifecycleSnapshotStoreWireV2 {
    record_version: u16,
    runtime_state: RuntimeState,
    binding: MachineLifecycleBindingFactsStoreWire,
    supervisor_authority: SupervisorAuthoritySnapshotStoreWire,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MachineUnregisterProgressSnapshotStoreWire {
    runtime_loop_drain_pending: bool,
    comms_drain_exit_pending: bool,
    completion_waiter_drain_pending: bool,
    runtime_loop_forced_abort: bool,
    comms_drain_forced_abort: bool,
    /// Present only when the unregister keeps inputs (a requeue or a keep),
    /// so a stopping unregister's progress is the version 5 shape byte for
    /// byte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    queued_inputs: Option<UnregisterQueuedInputsStoreWire>,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct UnregisterQueuedInputsStoreWire {
    disposition: UnregisterQueuedInputsDispositionStoreWire,
    max_age_ms: u64,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum UnregisterQueuedInputsDispositionStoreWire {
    Requeue,
    /// Every input the registration recovered is kept as the store holds
    /// it; `max_age_ms` is zero.
    Keep,
}

impl From<&MachineUnregisterProgressSnapshot> for MachineUnregisterProgressSnapshotStoreWire {
    fn from(snapshot: &MachineUnregisterProgressSnapshot) -> Self {
        Self {
            runtime_loop_drain_pending: snapshot.runtime_loop_drain_pending(),
            comms_drain_exit_pending: snapshot.comms_drain_exit_pending(),
            completion_waiter_drain_pending: snapshot.completion_waiter_drain_pending(),
            runtime_loop_forced_abort: snapshot.runtime_loop_forced_abort(),
            comms_drain_forced_abort: snapshot.comms_drain_forced_abort(),
            queued_inputs: match (
                snapshot.requeue_max_age_ms(),
                snapshot.keeps_recovered_inputs(),
            ) {
                (Some(max_age_ms), _) => Some(UnregisterQueuedInputsStoreWire {
                    disposition: UnregisterQueuedInputsDispositionStoreWire::Requeue,
                    max_age_ms,
                }),
                (None, true) => Some(UnregisterQueuedInputsStoreWire {
                    disposition: UnregisterQueuedInputsDispositionStoreWire::Keep,
                    max_age_ms: 0,
                }),
                (None, false) => None,
            },
        }
    }
}

impl From<MachineUnregisterProgressSnapshotStoreWire> for MachineUnregisterProgressSnapshot {
    fn from(snapshot: MachineUnregisterProgressSnapshotStoreWire) -> Self {
        Self::new(
            snapshot.runtime_loop_drain_pending,
            snapshot.comms_drain_exit_pending,
            snapshot.completion_waiter_drain_pending,
            snapshot.runtime_loop_forced_abort,
            snapshot.comms_drain_forced_abort,
        )
        .with_requeue_max_age_ms(snapshot.queued_inputs.as_ref().and_then(|queued_inputs| {
            match queued_inputs.disposition {
                UnregisterQueuedInputsDispositionStoreWire::Requeue => {
                    Some(queued_inputs.max_age_ms)
                }
                UnregisterQueuedInputsDispositionStoreWire::Keep => None,
            }
        }))
        .with_keeps_recovered_inputs(
            snapshot
                .queued_inputs
                .as_ref()
                .is_some_and(|queued_inputs| {
                    matches!(
                        queued_inputs.disposition,
                        UnregisterQueuedInputsDispositionStoreWire::Keep
                    ) && queued_inputs.max_age_ms == 0
                }),
        )
    }
}

/// Exact pre-supervisor-authority lifecycle shape. Version 1 is decoded only
/// through this migration carrier so a missing authority on a current record
/// cannot be confused with legacy data.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MachineLifecycleSnapshotStoreWireV1 {
    record_version: u16,
    runtime_state: RuntimeState,
    binding: MachineLifecycleBindingFactsStoreWireV1,
}

#[derive(serde::Deserialize)]
struct MachineLifecycleSnapshotStoreVersionProbe {
    record_version: u16,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum SupervisorAuthoritySnapshotStoreWire {
    #[default]
    UnboundNoReceipt,
    Bound {
        binding: SupervisorBindingReceiptStoreWire,
    },
    RevocationPending {
        pending: SupervisorRevocationPendingReceiptStoreWire,
    },
    RotationOperation {
        rotation: SupervisorRotationReceiptStoreWire,
    },
    RevokedReceipt {
        receipt: RevokedSupervisorReceiptStoreWire,
    },
    WithRotationHistory {
        current: Box<SupervisorAuthoritySnapshotStoreWire>,
        terminal_receipts: Vec<SupervisorRotationReceiptStoreWire>,
    },
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SupervisorBindingReceiptStoreWire {
    name: String,
    peer_id: String,
    address: String,
    signing_public_key: String,
    epoch: u64,
}

impl From<&SupervisorBindingReceipt> for SupervisorBindingReceiptStoreWire {
    fn from(receipt: &SupervisorBindingReceipt) -> Self {
        Self {
            name: receipt.name().to_owned(),
            peer_id: receipt.peer_id().to_owned(),
            address: receipt.address().to_owned(),
            signing_public_key: receipt.signing_public_key().to_owned(),
            epoch: receipt.epoch(),
        }
    }
}

impl From<SupervisorBindingReceiptStoreWire> for SupervisorBindingReceipt {
    fn from(receipt: SupervisorBindingReceiptStoreWire) -> Self {
        Self::new(
            receipt.name,
            receipt.peer_id,
            receipt.address,
            receipt.signing_public_key,
            receipt.epoch,
        )
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RevokedSupervisorReceiptStoreWire {
    peer_id: String,
    signing_public_key: String,
    epoch: u64,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SupervisorRevocationPendingReceiptStoreWire {
    name: String,
    peer_id: String,
    address: String,
    signing_public_key: String,
    epoch: u64,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SupervisorRotationReceiptStoreWire {
    operation_id: meerkat_contracts::wire::supervisor_bridge::SupervisorRotationOperationId,
    phase: SupervisorRotationPersistencePhase,
    #[allow(
        clippy::option_option,
        reason = "serde distinguishes missing from explicit null"
    )]
    #[serde(default, deserialize_with = "deserialize_present_nullable")]
    rejection: Option<Option<SupervisorRotationRejection>>,
    previous: SupervisorBindingReceiptStoreWire,
    next: SupervisorBindingReceiptStoreWire,
}

impl From<&SupervisorRotationReceipt> for SupervisorRotationReceiptStoreWire {
    fn from(receipt: &SupervisorRotationReceipt) -> Self {
        Self {
            operation_id: receipt.operation_id(),
            phase: receipt.phase(),
            rejection: Some(receipt.rejection()),
            previous: receipt.previous().into(),
            next: receipt.next().into(),
        }
    }
}

impl TryFrom<SupervisorRotationReceiptStoreWire> for SupervisorRotationReceipt {
    type Error = RuntimeStoreError;

    fn try_from(receipt: SupervisorRotationReceiptStoreWire) -> Result<Self, Self::Error> {
        Ok(Self::new(
            receipt.operation_id,
            receipt.phase,
            require_present_nullable(receipt.rejection, "supervisor_authority.rotation.rejection")?,
            receipt.previous.into(),
            receipt.next.into(),
        ))
    }
}

impl From<&SupervisorRevocationPendingReceipt> for SupervisorRevocationPendingReceiptStoreWire {
    fn from(receipt: &SupervisorRevocationPendingReceipt) -> Self {
        Self {
            name: receipt.name().to_owned(),
            peer_id: receipt.peer_id().to_owned(),
            address: receipt.address().to_owned(),
            signing_public_key: receipt.signing_public_key().to_owned(),
            epoch: receipt.epoch(),
        }
    }
}

impl From<SupervisorRevocationPendingReceiptStoreWire> for SupervisorRevocationPendingReceipt {
    fn from(receipt: SupervisorRevocationPendingReceiptStoreWire) -> Self {
        Self::new(
            receipt.name,
            receipt.peer_id,
            receipt.address,
            receipt.signing_public_key,
            receipt.epoch,
        )
    }
}

impl From<&RevokedSupervisorReceipt> for RevokedSupervisorReceiptStoreWire {
    fn from(receipt: &RevokedSupervisorReceipt) -> Self {
        Self {
            peer_id: receipt.peer_id().to_owned(),
            signing_public_key: receipt.signing_public_key().to_owned(),
            epoch: receipt.epoch(),
        }
    }
}

impl From<RevokedSupervisorReceiptStoreWire> for RevokedSupervisorReceipt {
    fn from(receipt: RevokedSupervisorReceiptStoreWire) -> Self {
        Self::new(receipt.peer_id, receipt.signing_public_key, receipt.epoch)
    }
}

impl From<&SupervisorAuthoritySnapshot> for SupervisorAuthoritySnapshotStoreWire {
    fn from(snapshot: &SupervisorAuthoritySnapshot) -> Self {
        match snapshot {
            SupervisorAuthoritySnapshot::UnboundNoReceipt => Self::UnboundNoReceipt,
            SupervisorAuthoritySnapshot::Bound(binding) => Self::Bound {
                binding: binding.into(),
            },
            SupervisorAuthoritySnapshot::RevocationPending(pending) => Self::RevocationPending {
                pending: pending.into(),
            },
            SupervisorAuthoritySnapshot::RotationOperation(rotation) => Self::RotationOperation {
                rotation: rotation.into(),
            },
            SupervisorAuthoritySnapshot::RevokedReceipt(receipt) => Self::RevokedReceipt {
                receipt: receipt.into(),
            },
            SupervisorAuthoritySnapshot::WithRotationHistory {
                current,
                terminal_receipts,
            } => Self::WithRotationHistory {
                current: Box::new(current.as_ref().into()),
                terminal_receipts: terminal_receipts.values().map(Into::into).collect(),
            },
        }
    }
}

fn supervisor_authority_read_error(
    context: &str,
    detail: impl std::fmt::Display,
) -> RuntimeStoreError {
    RuntimeStoreError::ReadFailed(format!("{context}: {detail}"))
}

fn validate_supervisor_descriptor(
    name: &str,
    peer_id: &str,
    address: &str,
    signing_public_key: &str,
    context: &str,
) -> Result<(), RuntimeStoreError> {
    let pubkey = crate::comms_drain::decode_supervisor_signing_public_key(signing_public_key)
        .map_err(|error| supervisor_authority_read_error(context, error))?;
    let spec = meerkat_contracts::wire::supervisor_bridge::BridgePeerSpec {
        name: name.to_owned(),
        peer_id: peer_id.to_owned(),
        address: address.to_owned(),
        pubkey,
    };
    meerkat_core::comms::TrustedPeerDescriptor::try_from(&spec)
        .map(|_| ())
        .map_err(|error| supervisor_authority_read_error(context, error))
}

fn validate_supervisor_binding_receipt(
    receipt: &SupervisorBindingReceipt,
    context: &str,
) -> Result<(), RuntimeStoreError> {
    validate_supervisor_descriptor(
        receipt.name(),
        receipt.peer_id(),
        receipt.address(),
        receipt.signing_public_key(),
        context,
    )
}

fn validate_revoked_supervisor_receipt(
    receipt: &RevokedSupervisorReceipt,
    context: &str,
) -> Result<(), RuntimeStoreError> {
    let pubkey =
        crate::comms_drain::decode_supervisor_signing_public_key(receipt.signing_public_key())
            .map_err(|error| supervisor_authority_read_error(context, error))?;
    if pubkey.iter().all(|byte| *byte == 0) {
        return Err(supervisor_authority_read_error(
            context,
            "supervisor signing public key must be non-zero",
        ));
    }
    let peer_id = meerkat_core::comms::PeerId::parse(receipt.peer_id())
        .map_err(|error| supervisor_authority_read_error(context, error))?;
    let derived = meerkat_core::comms::PeerId::from_ed25519_pubkey(&pubkey);
    if peer_id != derived {
        return Err(supervisor_authority_read_error(
            context,
            format!("peer id {peer_id} does not match signing-key-derived id {derived}"),
        ));
    }
    Ok(())
}

fn validate_supervisor_rotation_receipt(
    receipt: &SupervisorRotationReceipt,
    terminal_history: bool,
) -> Result<(), RuntimeStoreError> {
    let operation_id = receipt.operation_id();
    if operation_id.as_uuid().is_nil() {
        return Err(supervisor_authority_read_error(
            "supervisor rotation operation",
            "operation id must not be the nil UUID",
        ));
    }
    validate_supervisor_binding_receipt(
        receipt.previous(),
        &format!("supervisor rotation {operation_id} previous authority is invalid"),
    )?;

    let rejection_matches = matches!(
        (receipt.phase(), receipt.rejection()),
        (
            SupervisorRotationPersistencePhase::PreviousRevokePending
                | SupervisorRotationPersistencePhase::NextPublishPending
                | SupervisorRotationPersistencePhase::Completed,
            None
        ) | (SupervisorRotationPersistencePhase::Rejected, Some(_))
    );
    if !rejection_matches {
        return Err(supervisor_authority_read_error(
            "supervisor rotation operation",
            format!("{operation_id} has inconsistent rejection state"),
        ));
    }
    if terminal_history
        && !matches!(
            receipt.phase(),
            SupervisorRotationPersistencePhase::Completed
                | SupervisorRotationPersistencePhase::Rejected
        )
    {
        return Err(supervisor_authority_read_error(
            "supervisor rotation history",
            format!("{operation_id} is not terminal"),
        ));
    }

    match receipt.phase() {
        SupervisorRotationPersistencePhase::PreviousRevokePending
        | SupervisorRotationPersistencePhase::NextPublishPending => {
            validate_supervisor_binding_receipt(
                receipt.next(),
                &format!("supervisor rotation {operation_id} target is invalid"),
            )?;
            if receipt.next().epoch() <= receipt.previous().epoch() {
                return Err(supervisor_authority_read_error(
                    "supervisor rotation operation",
                    format!(
                        "{operation_id} target epoch {} does not advance previous epoch {}",
                        receipt.next().epoch(),
                        receipt.previous().epoch()
                    ),
                ));
            }
        }
        SupervisorRotationPersistencePhase::Completed => {
            validate_supervisor_binding_receipt(
                receipt.next(),
                &format!("supervisor rotation {operation_id} target is invalid"),
            )?;
            // A legacy member may already have the exact target installed
            // before the operation protocol assigns an id. Its adoption
            // receipt is Completed with an exact previous == next witness.
            let exact_current_adoption = receipt.previous() == receipt.next();
            if !exact_current_adoption && receipt.next().epoch() <= receipt.previous().epoch() {
                return Err(supervisor_authority_read_error(
                    "supervisor rotation operation",
                    format!(
                        "{operation_id} completed target epoch {} does not advance previous epoch {}",
                        receipt.next().epoch(),
                        receipt.previous().epoch()
                    ),
                ));
            }
        }
        SupervisorRotationPersistencePhase::Rejected => {
            let Some(rejection) = receipt.rejection() else {
                return Err(supervisor_authority_read_error(
                    "supervisor rotation operation",
                    format!("{operation_id} rejected without a rejection class"),
                ));
            };
            match rejection {
                SupervisorRotationRejection::InvalidTarget
                | SupervisorRotationRejection::UnsupportedProtocolVersion => {
                    // These two rejection classes retain the undecodable target
                    // fields as raw evidence. They are deliberately exempt from
                    // target descriptor validation and epoch comparison.
                }
                SupervisorRotationRejection::TargetEpochNotAdvanced => {
                    validate_supervisor_binding_receipt(
                        receipt.next(),
                        &format!("supervisor rotation {operation_id} rejected target is invalid"),
                    )?;
                    if receipt.next().epoch() > receipt.previous().epoch() {
                        return Err(supervisor_authority_read_error(
                            "supervisor rotation operation",
                            format!(
                                "{operation_id} rejected as non-advancing but target epoch {} advances previous epoch {}",
                                receipt.next().epoch(),
                                receipt.previous().epoch()
                            ),
                        ));
                    }
                }
                SupervisorRotationRejection::OperationConflict
                | SupervisorRotationRejection::NotBound
                | SupervisorRotationRejection::SenderMismatch => {
                    return Err(supervisor_authority_read_error(
                        "supervisor rotation operation",
                        format!(
                            "{operation_id} transient rejection {rejection:?} must not be persisted as a durable receipt"
                        ),
                    ));
                }
            }
        }
    }
    Ok(())
}

type SupervisorEpochKeyIndex = std::collections::BTreeMap<u64, [u8; 32]>;

fn record_supervisor_epoch_key(
    epochs: &mut SupervisorEpochKeyIndex,
    epoch: u64,
    signing_public_key: &str,
    context: &str,
) -> Result<(), RuntimeStoreError> {
    let key = crate::comms_drain::decode_supervisor_signing_public_key(signing_public_key)
        .map_err(|error| supervisor_authority_read_error(context, error))?;
    if let Some(existing) = epochs.get(&epoch) {
        if existing != &key {
            return Err(supervisor_authority_read_error(
                context,
                format!("epoch {epoch} is bound to conflicting supervisor signing keys"),
            ));
        }
    } else {
        epochs.insert(epoch, key);
    }
    Ok(())
}

fn record_supervisor_binding_epoch(
    epochs: &mut SupervisorEpochKeyIndex,
    receipt: &SupervisorBindingReceipt,
    context: &str,
) -> Result<(), RuntimeStoreError> {
    record_supervisor_epoch_key(
        epochs,
        receipt.epoch(),
        receipt.signing_public_key(),
        context,
    )
}

fn record_rotation_authoritative_epochs(
    epochs: &mut SupervisorEpochKeyIndex,
    receipt: &SupervisorRotationReceipt,
    context: &str,
) -> Result<(), RuntimeStoreError> {
    record_supervisor_binding_epoch(epochs, receipt.previous(), context)?;
    if matches!(
        receipt.phase(),
        SupervisorRotationPersistencePhase::PreviousRevokePending
            | SupervisorRotationPersistencePhase::NextPublishPending
            | SupervisorRotationPersistencePhase::Completed
    ) {
        record_supervisor_binding_epoch(epochs, receipt.next(), context)?;
    }
    Ok(())
}

fn record_current_authoritative_epochs(
    epochs: &mut SupervisorEpochKeyIndex,
    current: &SupervisorAuthoritySnapshot,
) -> Result<(), RuntimeStoreError> {
    match current {
        SupervisorAuthoritySnapshot::UnboundNoReceipt => Ok(()),
        SupervisorAuthoritySnapshot::Bound(binding) => {
            record_supervisor_binding_epoch(epochs, binding, "current supervisor authority")
        }
        SupervisorAuthoritySnapshot::RevocationPending(pending) => record_supervisor_epoch_key(
            epochs,
            pending.epoch(),
            pending.signing_public_key(),
            "current pending supervisor revocation authority",
        ),
        SupervisorAuthoritySnapshot::RotationOperation(rotation) => {
            record_rotation_authoritative_epochs(
                epochs,
                rotation,
                "current supervisor rotation authority",
            )
        }
        SupervisorAuthoritySnapshot::RevokedReceipt(receipt) => record_supervisor_epoch_key(
            epochs,
            receipt.epoch(),
            receipt.signing_public_key(),
            "current revoked supervisor authority",
        ),
        SupervisorAuthoritySnapshot::WithRotationHistory { .. } => {
            Err(RuntimeStoreError::ReadFailed(
                "nested supervisor rotation history is not canonical".to_string(),
            ))
        }
    }
}

fn current_supervisor_epoch(current: &SupervisorAuthoritySnapshot) -> Option<u64> {
    match current {
        SupervisorAuthoritySnapshot::UnboundNoReceipt => None,
        SupervisorAuthoritySnapshot::Bound(binding) => Some(binding.epoch()),
        SupervisorAuthoritySnapshot::RevocationPending(pending) => Some(pending.epoch()),
        SupervisorAuthoritySnapshot::RotationOperation(rotation) => Some(match rotation.phase() {
            SupervisorRotationPersistencePhase::PreviousRevokePending
            | SupervisorRotationPersistencePhase::Rejected => rotation.previous().epoch(),
            SupervisorRotationPersistencePhase::NextPublishPending
            | SupervisorRotationPersistencePhase::Completed => rotation.next().epoch(),
        }),
        SupervisorAuthoritySnapshot::RevokedReceipt(receipt) => Some(receipt.epoch()),
        SupervisorAuthoritySnapshot::WithRotationHistory { .. } => None,
    }
}

fn terminal_rotation_authority_epoch(receipt: &SupervisorRotationReceipt) -> u64 {
    match receipt.phase() {
        SupervisorRotationPersistencePhase::Completed => receipt.next().epoch(),
        SupervisorRotationPersistencePhase::Rejected => receipt.previous().epoch(),
        SupervisorRotationPersistencePhase::PreviousRevokePending
        | SupervisorRotationPersistencePhase::NextPublishPending => receipt.previous().epoch(),
    }
}

fn validate_supervisor_rotation_history_coherence(
    current: &SupervisorAuthoritySnapshot,
    terminal_receipts: &std::collections::BTreeMap<
        meerkat_contracts::wire::supervisor_bridge::SupervisorRotationOperationId,
        SupervisorRotationReceipt,
    >,
) -> Result<(), RuntimeStoreError> {
    let Some(current_epoch) = current_supervisor_epoch(current) else {
        return Err(RuntimeStoreError::ReadFailed(
            "supervisor rotation history requires a current authority epoch".to_string(),
        ));
    };

    let mut epochs = SupervisorEpochKeyIndex::new();
    record_current_authoritative_epochs(&mut epochs, current)?;
    let mut history_high_water = 0;
    for receipt in terminal_receipts.values() {
        record_rotation_authoritative_epochs(
            &mut epochs,
            receipt,
            "supervisor rotation history authority",
        )?;
        history_high_water = history_high_water.max(terminal_rotation_authority_epoch(receipt));
    }
    if current_epoch < history_high_water {
        return Err(RuntimeStoreError::ReadFailed(format!(
            "current supervisor epoch {current_epoch} is below terminal rotation history high-water {history_high_water}"
        )));
    }
    Ok(())
}

fn validate_supervisor_authority_snapshot(
    snapshot: &SupervisorAuthoritySnapshot,
) -> Result<(), RuntimeStoreError> {
    match snapshot {
        SupervisorAuthoritySnapshot::UnboundNoReceipt => Ok(()),
        SupervisorAuthoritySnapshot::Bound(binding) => {
            validate_supervisor_binding_receipt(binding, "bound supervisor is invalid")
        }
        SupervisorAuthoritySnapshot::RevocationPending(pending) => validate_supervisor_descriptor(
            pending.name(),
            pending.peer_id(),
            pending.address(),
            pending.signing_public_key(),
            "pending supervisor revocation authority is invalid",
        ),
        SupervisorAuthoritySnapshot::RotationOperation(rotation) => {
            validate_supervisor_rotation_receipt(rotation, false)
        }
        SupervisorAuthoritySnapshot::RevokedReceipt(receipt) => {
            validate_revoked_supervisor_receipt(receipt, "revoked supervisor receipt is invalid")
        }
        SupervisorAuthoritySnapshot::WithRotationHistory {
            current,
            terminal_receipts,
        } => {
            if matches!(
                current.as_ref(),
                SupervisorAuthoritySnapshot::WithRotationHistory { .. }
            ) {
                return Err(RuntimeStoreError::ReadFailed(
                    "nested supervisor rotation history is not canonical".to_string(),
                ));
            }
            if terminal_receipts.is_empty() {
                return Err(RuntimeStoreError::ReadFailed(
                    "empty supervisor rotation history wrapper is not canonical".to_string(),
                ));
            }
            validate_supervisor_authority_snapshot(current)?;
            for (operation_id, receipt) in terminal_receipts {
                if operation_id != &receipt.operation_id() {
                    return Err(RuntimeStoreError::ReadFailed(format!(
                        "supervisor rotation history key {operation_id} does not match receipt id {}",
                        receipt.operation_id()
                    )));
                }
                validate_supervisor_rotation_receipt(receipt, true)?;
            }
            if let SupervisorAuthoritySnapshot::RotationOperation(active) = current.as_ref()
                && terminal_receipts.contains_key(&active.operation_id())
            {
                return Err(RuntimeStoreError::ReadFailed(
                    "active supervisor rotation is duplicated in terminal history".to_string(),
                ));
            }
            validate_supervisor_rotation_history_coherence(current, terminal_receipts)
        }
    }
}

impl TryFrom<SupervisorAuthoritySnapshotStoreWire> for SupervisorAuthoritySnapshot {
    type Error = RuntimeStoreError;

    fn try_from(snapshot: SupervisorAuthoritySnapshotStoreWire) -> Result<Self, Self::Error> {
        match snapshot {
            SupervisorAuthoritySnapshotStoreWire::UnboundNoReceipt => Ok(Self::UnboundNoReceipt),
            SupervisorAuthoritySnapshotStoreWire::Bound { binding } => {
                let binding = binding.into();
                validate_supervisor_binding_receipt(&binding, "bound supervisor is invalid")?;
                Ok(Self::Bound(binding))
            }
            SupervisorAuthoritySnapshotStoreWire::RevocationPending { pending } => {
                let pending: SupervisorRevocationPendingReceipt = pending.into();
                validate_supervisor_descriptor(
                    pending.name(),
                    pending.peer_id(),
                    pending.address(),
                    pending.signing_public_key(),
                    "pending supervisor revocation authority is invalid",
                )?;
                Ok(Self::RevocationPending(pending))
            }
            SupervisorAuthoritySnapshotStoreWire::RotationOperation { rotation } => {
                let receipt: SupervisorRotationReceipt = rotation.try_into()?;
                validate_supervisor_rotation_receipt(&receipt, false)?;
                Ok(Self::RotationOperation(receipt))
            }
            SupervisorAuthoritySnapshotStoreWire::RevokedReceipt { receipt } => {
                let receipt = receipt.into();
                validate_revoked_supervisor_receipt(
                    &receipt,
                    "revoked supervisor receipt is invalid",
                )?;
                Ok(Self::RevokedReceipt(receipt))
            }
            SupervisorAuthoritySnapshotStoreWire::WithRotationHistory {
                current,
                terminal_receipts,
            } => {
                if terminal_receipts.is_empty() {
                    return Err(RuntimeStoreError::ReadFailed(
                        "empty supervisor rotation history wrapper is not canonical".to_string(),
                    ));
                }
                let current = Self::try_from(*current)?;
                if matches!(current, Self::WithRotationHistory { .. }) {
                    return Err(RuntimeStoreError::ReadFailed(
                        "nested supervisor rotation history is not canonical".to_string(),
                    ));
                }
                let mut receipts = std::collections::BTreeMap::new();
                for wire in terminal_receipts {
                    let receipt: SupervisorRotationReceipt = wire.try_into()?;
                    validate_supervisor_rotation_receipt(&receipt, true)?;
                    if receipts.insert(receipt.operation_id(), receipt).is_some() {
                        return Err(RuntimeStoreError::ReadFailed(
                            "supervisor rotation history contains a duplicate operation id"
                                .to_string(),
                        ));
                    }
                }
                if let Self::RotationOperation(active) = &current
                    && receipts.contains_key(&active.operation_id())
                {
                    return Err(RuntimeStoreError::ReadFailed(
                        "active supervisor rotation is duplicated in terminal history".to_string(),
                    ));
                }
                let snapshot = Self::WithRotationHistory {
                    current: Box::new(current),
                    terminal_receipts: receipts,
                };
                validate_supervisor_authority_snapshot(&snapshot)?;
                Ok(snapshot)
            }
        }
    }
}

impl From<&MachineLifecycleSnapshot> for MachineLifecycleSnapshotStoreWire {
    fn from(snapshot: &MachineLifecycleSnapshot) -> Self {
        let keeps_inputs = snapshot
            .unregister_progress()
            .is_some_and(MachineUnregisterProgressSnapshot::keeps_inputs);
        Self {
            record_version: if snapshot.placement_witness().is_some() {
                PLACEMENT_WITNESS_MACHINE_LIFECYCLE_STORE_RECORD_VERSION
            } else if keeps_inputs {
                REQUEUE_MACHINE_LIFECYCLE_STORE_RECORD_VERSION
            } else {
                MACHINE_LIFECYCLE_STORE_RECORD_VERSION
            },
            runtime_state: snapshot.runtime_state(),
            binding: snapshot.binding().into(),
            current_run_id: snapshot.run().current_run_id().cloned(),
            pre_run_phase: snapshot.run().pre_run_phase(),
            supervisor_authority: snapshot.supervisor_authority().into(),
            unregister_progress: snapshot.unregister_progress().map(Into::into),
            live_bridge_recovery: snapshot.live_bridge_recovery().clone(),
            placement_witness: snapshot.placement_witness().map(Into::into),
        }
    }
}

fn validate_unregister_progress_snapshot(
    progress: Option<&MachineUnregisterProgressSnapshot>,
) -> Result<(), RuntimeStoreError> {
    if let Some(progress) = progress {
        if progress.runtime_loop_drain_pending() && progress.runtime_loop_forced_abort() {
            return Err(RuntimeStoreError::ReadFailed(
                "unregister runtime-loop forced disposition cannot precede obligation closure"
                    .into(),
            ));
        }
        if progress.comms_drain_exit_pending() && progress.comms_drain_forced_abort() {
            return Err(RuntimeStoreError::ReadFailed(
                "unregister comms-drain forced disposition cannot precede obligation closure"
                    .into(),
            ));
        }
        if progress.requeue_max_age_ms() == Some(0) {
            return Err(RuntimeStoreError::ReadFailed(
                "unregister requeue disposition requires a max age above zero".into(),
            ));
        }
    }
    Ok(())
}

/// A disposition that keeps inputs (a requeue or a keep) is a version 6
/// fact: an older record version cannot carry it, and a version 6 record
/// must. A version 7 record is the version 6 shape plus a placement witness,
/// and may carry either.
fn validate_unregister_progress_requeue_version(
    record_version: u16,
    progress: Option<&MachineUnregisterProgressSnapshot>,
) -> Result<(), RuntimeStoreError> {
    if record_version == PLACEMENT_WITNESS_MACHINE_LIFECYCLE_STORE_RECORD_VERSION {
        return Ok(());
    }
    let requeues = progress.is_some_and(MachineUnregisterProgressSnapshot::keeps_inputs);
    match (
        record_version == REQUEUE_MACHINE_LIFECYCLE_STORE_RECORD_VERSION,
        requeues,
    ) {
        (true, true) | (false, false) => Ok(()),
        (false, true) => Err(RuntimeStoreError::ReadFailed(format!(
            "machine lifecycle record version {record_version} cannot carry a requeue disposition"
        ))),
        (true, false) => Err(RuntimeStoreError::ReadFailed(format!(
            "machine lifecycle record version {record_version} must carry a requeue disposition"
        ))),
    }
}

impl TryFrom<MachineLifecycleSnapshotStoreWireV3> for MachineLifecycleSnapshot {
    type Error = RuntimeStoreError;

    fn try_from(record: MachineLifecycleSnapshotStoreWireV3) -> Result<Self, Self::Error> {
        if record.record_version != UNREGISTER_MACHINE_LIFECYCLE_STORE_RECORD_VERSION {
            return Err(RuntimeStoreError::ReadFailed(format!(
                "unsupported machine lifecycle store record version {}",
                record.record_version
            )));
        }
        let unregister_progress =
            require_present_nullable(record.unregister_progress, "unregister_progress")?
                .map(Into::into);
        validate_unregister_progress_snapshot(unregister_progress.as_ref())?;
        validate_unregister_progress_requeue_version(
            record.record_version,
            unregister_progress.as_ref(),
        )?;
        Ok(Self::new_with_unregister_progress(
            record.runtime_state,
            record.binding.try_into()?,
            record.supervisor_authority.try_into()?,
            unregister_progress,
        ))
    }
}

fn decode_machine_lifecycle_observation_v4(
    bytes: &[u8],
) -> Result<DecodedMachineLifecycleObservation, RuntimeStoreError> {
    let record = serde_json::from_slice::<MachineLifecycleObservationStoreWireV4>(bytes)
        .map_err(|err| RuntimeStoreError::ReadFailed(err.to_string()))?;
    if record.record_version != RUN_MACHINE_LIFECYCLE_STORE_RECORD_VERSION {
        return Err(RuntimeStoreError::ReadFailed(format!(
            "unsupported machine lifecycle store record version {}",
            record.record_version
        )));
    }
    let runtime_state = require_present_nullable(record.runtime_state, "runtime_state")?;
    let current_run_id = require_present_nullable(record.current_run_id, "current_run_id")?;
    let pre_run_phase = require_present_nullable(record.pre_run_phase, "pre_run_phase")?;
    let unregister_progress =
        require_present_nullable(record.unregister_progress, "unregister_progress")?
            .map(Into::into);
    validate_unregister_progress_snapshot(unregister_progress.as_ref())?;
    validate_unregister_progress_requeue_version(
        record.record_version,
        unregister_progress.as_ref(),
    )?;
    Ok(DecodedMachineLifecycleObservation {
        record_version: record.record_version,
        runtime_state,
        binding: record.binding.try_into()?,
        run: MachineLifecycleRunFacts::new(current_run_id, pre_run_phase),
        supervisor_authority: record.supervisor_authority.try_into()?,
        unregister_progress,
        live_bridge_recovery: crate::live_execution::LiveBridgeRecoveryImage::default(),
        placement_witness: None,
    })
}

/// Decode a version 5 record, a version 6 one (the same shape, whose
/// unregister progress keeps queued inputs for the next start), or a version
/// 7 one (the version 6 shape plus a placement witness).
fn decode_machine_lifecycle_observation_v5(
    bytes: &[u8],
) -> Result<DecodedMachineLifecycleObservation, RuntimeStoreError> {
    let record = serde_json::from_slice::<MachineLifecycleObservationStoreWireV5>(bytes)
        .map_err(|err| RuntimeStoreError::ReadFailed(err.to_string()))?;
    if record.record_version != MACHINE_LIFECYCLE_STORE_RECORD_VERSION
        && record.record_version != REQUEUE_MACHINE_LIFECYCLE_STORE_RECORD_VERSION
        && record.record_version != PLACEMENT_WITNESS_MACHINE_LIFECYCLE_STORE_RECORD_VERSION
    {
        return Err(RuntimeStoreError::ReadFailed(format!(
            "unsupported machine lifecycle store record version {}",
            record.record_version
        )));
    }
    let placement_witness =
        decode_placement_witness(record.record_version, record.placement_witness)?;
    let runtime_state = require_present_nullable(record.runtime_state, "runtime_state")?;
    let current_run_id = require_present_nullable(record.current_run_id, "current_run_id")?;
    let pre_run_phase = require_present_nullable(record.pre_run_phase, "pre_run_phase")?;
    let unregister_progress =
        require_present_nullable(record.unregister_progress, "unregister_progress")?
            .map(Into::into);
    validate_unregister_progress_snapshot(unregister_progress.as_ref())?;
    validate_unregister_progress_requeue_version(
        record.record_version,
        unregister_progress.as_ref(),
    )?;
    record
        .live_bridge_recovery
        .validate_bound()
        .map_err(RuntimeStoreError::ReadFailed)?;
    Ok(DecodedMachineLifecycleObservation {
        record_version: record.record_version,
        runtime_state,
        binding: record.binding.try_into()?,
        run: MachineLifecycleRunFacts::new(current_run_id, pre_run_phase),
        supervisor_authority: record.supervisor_authority.try_into()?,
        unregister_progress,
        live_bridge_recovery: record.live_bridge_recovery,
        placement_witness,
    })
}

/// A placement witness is a version 7 fact: that version must carry one,
/// every other must not, and the one it carries names a complete runtime
/// placement (agent runtime id, fence token and generation; the epoch is
/// optional).
fn decode_placement_witness(
    record_version: u16,
    witness: Option<MachineLifecycleBindingFactsStoreWire>,
) -> Result<Option<MachineLifecycleBindingFacts>, RuntimeStoreError> {
    let carries = record_version == PLACEMENT_WITNESS_MACHINE_LIFECYCLE_STORE_RECORD_VERSION;
    match (carries, witness) {
        (false, None) => Ok(None),
        (false, Some(_)) => Err(RuntimeStoreError::ReadFailed(format!(
            "machine lifecycle record version {record_version} cannot carry a placement witness"
        ))),
        (true, None) => Err(RuntimeStoreError::ReadFailed(format!(
            "machine lifecycle record version {record_version} must carry a placement witness"
        ))),
        (true, Some(witness)) => {
            let witness = MachineLifecycleBindingFacts::try_from(witness)?;
            if witness.agent_runtime_id().is_none()
                || witness.fence_token().is_none()
                || witness.runtime_generation().is_none()
            {
                return Err(RuntimeStoreError::ReadFailed(
                    "machine lifecycle placement witness must name a complete runtime placement"
                        .to_string(),
                ));
            }
            Ok(Some(witness))
        }
    }
}

fn decoded_machine_lifecycle_from_snapshot(
    record_version: u16,
    snapshot: MachineLifecycleSnapshot,
) -> DecodedMachineLifecycleObservation {
    DecodedMachineLifecycleObservation {
        record_version,
        runtime_state: Some(snapshot.runtime_state),
        binding: snapshot.binding,
        run: snapshot.run,
        supervisor_authority: snapshot.supervisor_authority,
        unregister_progress: snapshot.unregister_progress,
        live_bridge_recovery: snapshot.live_bridge_recovery,
        placement_witness: snapshot.placement_witness,
    }
}

fn decode_machine_lifecycle_store_record(
    bytes: &[u8],
) -> Result<MachineLifecycleSnapshot, RuntimeStoreError> {
    let version = serde_json::from_slice::<MachineLifecycleSnapshotStoreVersionProbe>(bytes)
        .map_err(|err| RuntimeStoreError::ReadFailed(err.to_string()))?;
    match version.record_version {
        LEGACY_MACHINE_LIFECYCLE_STORE_RECORD_VERSION => {
            let record = serde_json::from_slice::<MachineLifecycleSnapshotStoreWireV1>(bytes)
                .map_err(|err| RuntimeStoreError::ReadFailed(err.to_string()))?;
            if record.record_version != LEGACY_MACHINE_LIFECYCLE_STORE_RECORD_VERSION {
                return Err(RuntimeStoreError::ReadFailed(format!(
                    "unsupported machine lifecycle store record version {}",
                    record.record_version
                )));
            }
            Ok(MachineLifecycleSnapshot::new(
                record.runtime_state,
                record.binding.into(),
                SupervisorAuthoritySnapshot::UnboundNoReceipt,
            ))
        }
        SUPERVISOR_MACHINE_LIFECYCLE_STORE_RECORD_VERSION => {
            let record = serde_json::from_slice::<MachineLifecycleSnapshotStoreWireV2>(bytes)
                .map_err(|err| RuntimeStoreError::ReadFailed(err.to_string()))?;
            if record.record_version != SUPERVISOR_MACHINE_LIFECYCLE_STORE_RECORD_VERSION {
                return Err(RuntimeStoreError::ReadFailed(format!(
                    "unsupported machine lifecycle store record version {}",
                    record.record_version
                )));
            }
            Ok(MachineLifecycleSnapshot::new(
                record.runtime_state,
                record.binding.try_into()?,
                record.supervisor_authority.try_into()?,
            ))
        }
        UNREGISTER_MACHINE_LIFECYCLE_STORE_RECORD_VERSION => {
            let record = serde_json::from_slice::<MachineLifecycleSnapshotStoreWireV3>(bytes)
                .map_err(|err| RuntimeStoreError::ReadFailed(err.to_string()))?;
            MachineLifecycleSnapshot::try_from(record)
        }
        RUN_MACHINE_LIFECYCLE_STORE_RECORD_VERSION => {
            let record = decode_machine_lifecycle_observation_v4(bytes)?;
            let runtime_state = record.runtime_state.ok_or_else(|| {
                RuntimeStoreError::ReadFailed(
                    "machine lifecycle runtime_state cannot be null for strict recovery".into(),
                )
            })?;
            Ok(
                MachineLifecycleSnapshot::new_with_run_and_unregister_progress(
                    runtime_state,
                    record.binding,
                    record.run,
                    record.supervisor_authority,
                    record.unregister_progress,
                ),
            )
        }
        MACHINE_LIFECYCLE_STORE_RECORD_VERSION
        | REQUEUE_MACHINE_LIFECYCLE_STORE_RECORD_VERSION
        | PLACEMENT_WITNESS_MACHINE_LIFECYCLE_STORE_RECORD_VERSION => {
            let record = decode_machine_lifecycle_observation_v5(bytes)?;
            let runtime_state = record.runtime_state.ok_or_else(|| {
                RuntimeStoreError::ReadFailed(
                    "machine lifecycle runtime_state cannot be null for strict recovery".into(),
                )
            })?;
            Ok(
                MachineLifecycleSnapshot::new_with_run_unregister_progress_and_live_bridge(
                    runtime_state,
                    record.binding,
                    record.run,
                    record.supervisor_authority,
                    record.unregister_progress,
                    record.live_bridge_recovery,
                )
                .with_placement_witness(record.placement_witness),
            )
        }
        unsupported => Err(RuntimeStoreError::ReadFailed(format!(
            "unsupported machine lifecycle store record version {unsupported}"
        ))),
    }
}

#[derive(serde::Deserialize)]
struct MachineLifecycleRawVersionProbe {
    record_version: u64,
}

fn machine_lifecycle_record_version(bytes: &[u8]) -> Result<u64, String> {
    serde_json::from_slice::<MachineLifecycleRawVersionProbe>(bytes)
        .map(|probe| probe.record_version)
        .map_err(|error| {
            format!("machine lifecycle record_version is not uniquely readable: {error}")
        })
}

fn classify_machine_lifecycle_record(bytes: &[u8]) -> MachineLifecycleObservation {
    let version = MachineLifecycleObservationVersion::from_raw_record(bytes);
    let evidence_digest = version.as_str().to_owned();
    let record_version = match machine_lifecycle_record_version(bytes) {
        Ok(record_version) => record_version,
        Err(detail) => {
            return MachineLifecycleObservation::Malformed {
                record_version: None,
                evidence_digest,
                version,
                detail,
            };
        }
    };

    let supported = [
        u64::from(LEGACY_MACHINE_LIFECYCLE_STORE_RECORD_VERSION),
        u64::from(SUPERVISOR_MACHINE_LIFECYCLE_STORE_RECORD_VERSION),
        u64::from(UNREGISTER_MACHINE_LIFECYCLE_STORE_RECORD_VERSION),
        u64::from(RUN_MACHINE_LIFECYCLE_STORE_RECORD_VERSION),
        u64::from(MACHINE_LIFECYCLE_STORE_RECORD_VERSION),
        u64::from(REQUEUE_MACHINE_LIFECYCLE_STORE_RECORD_VERSION),
        u64::from(PLACEMENT_WITNESS_MACHINE_LIFECYCLE_STORE_RECORD_VERSION),
    ];
    if !supported.contains(&record_version) {
        return MachineLifecycleObservation::Unsupported {
            record_version,
            evidence_digest,
            version,
        };
    }

    let decoded = if record_version == u64::from(MACHINE_LIFECYCLE_STORE_RECORD_VERSION)
        || record_version == u64::from(REQUEUE_MACHINE_LIFECYCLE_STORE_RECORD_VERSION)
        || record_version == u64::from(PLACEMENT_WITNESS_MACHINE_LIFECYCLE_STORE_RECORD_VERSION)
    {
        decode_machine_lifecycle_observation_v5(bytes)
    } else if record_version == u64::from(RUN_MACHINE_LIFECYCLE_STORE_RECORD_VERSION) {
        decode_machine_lifecycle_observation_v4(bytes)
    } else {
        decode_machine_lifecycle_store_record(bytes).map(|snapshot| {
            decoded_machine_lifecycle_from_snapshot(record_version as u16, snapshot)
        })
    };
    match decoded {
        Ok(record) => MachineLifecycleObservation::Decoded { record, version },
        Err(error) => MachineLifecycleObservation::Malformed {
            record_version: Some(record_version),
            evidence_digest,
            version,
            detail: error.to_string(),
        },
    }
}

#[cfg(test)]
pub(crate) async fn assert_input_idempotency_final_image_contract(store: &dyn RuntimeStore) {
    fn state_with_key(input_id: InputId, key: &str) -> StoredInputState {
        let mut state = StoredInputState::new_accepted(input_id);
        state.state.idempotency_key = Some(IdempotencyKey::new(key));
        state
    }

    fn record(state: StoredInputState) -> InputStatePersistenceRecord {
        InputStatePersistenceRecord::from_machine_snapshot(state).unwrap()
    }

    let runtime_id =
        LogicalRuntimeId::new(format!("idempotency-final-image-{}", uuid::Uuid::now_v7()));
    let left_id = InputId::new();
    let right_id = InputId::new();
    let left = state_with_key(left_id.clone(), "left-key");
    let right = state_with_key(right_id.clone(), "right-key");
    store
        .persist_input_states_atomically(
            &runtime_id,
            &[record(left.clone()), record(right.clone())],
        )
        .await
        .unwrap();

    let swapped_left = state_with_key(left_id.clone(), "right-key");
    let swapped_right = state_with_key(right_id.clone(), "left-key");
    store
        .persist_input_states_atomically(
            &runtime_id,
            &[record(swapped_left.clone()), record(swapped_right.clone())],
        )
        .await
        .expect("complete-final-image persistence must permit a key swap");
    let left_key_owner = store
        .load_input_state_by_idempotency_key(&runtime_id, &IdempotencyKey::new("left-key"))
        .await
        .unwrap()
        .expect("left key after swap");
    let right_key_owner = store
        .load_input_state_by_idempotency_key(&runtime_id, &IdempotencyKey::new("right-key"))
        .await
        .unwrap()
        .expect("right key after swap");
    assert_eq!(left_key_owner.state().state.input_id, right_id);
    assert_eq!(right_key_owner.state().state.input_id, left_id);

    assert_eq!(
        store
            .compare_and_swap_input_states_atomically(
                &runtime_id,
                &[swapped_left, swapped_right],
                &[record(left), record(right)],
            )
            .await
            .unwrap(),
        InputStateBatchCasOutcome::Swapped,
        "complete-final-image CAS must permit the reverse key swap"
    );
}

#[cfg(test)]
pub(crate) fn pending_terminal_owner_fixture(
    input_id: InputId,
    published: bool,
) -> (StoredInputState, InputStatePersistenceRecord) {
    use crate::input_state::{
        InputState, InputStateSeed, InteractionTerminalBatchKey, InteractionTerminalCandidate,
        InteractionTerminalOutbox, InteractionTerminalOutboxPhase, InteractionTerminalPublication,
        interaction_terminal_payload_digest,
    };

    let candidate = InteractionTerminalCandidate::RuntimeTerminated {
        reason: "indexed terminal recovery fixture".to_string(),
    };
    let recipients = vec![input_id.clone()];
    let candidate_digest = interaction_terminal_payload_digest(&candidate).unwrap();
    let completion_input_ids_digest = interaction_terminal_payload_digest(&recipients).unwrap();
    let phase = if published {
        InteractionTerminalOutboxPhase::Published {
            finalization_failed: false,
            publication: InteractionTerminalPublication {
                terminal_seq: 1,
                payload_digest: "published-payload".to_string(),
            },
        }
    } else {
        InteractionTerminalOutboxPhase::Candidate
    };
    let outbox = InteractionTerminalOutbox {
        interaction_id: meerkat_core::interaction::InteractionId(input_id.0),
        input_id: input_id.clone(),
        batch_ordinal: 0,
        batch_key: InteractionTerminalBatchKey::RuntimeTermination {
            candidate_owner_input_id: input_id.clone(),
        },
        owner_session_id: meerkat_core::types::SessionId::new(),
        owner_agent_runtime_id: Some("indexed-runtime".to_string()),
        owner_fence_token: Some(1),
        owner_runtime_generation: Some(1),
        owner_runtime_epoch_id: Some("indexed-epoch".to_string()),
        candidate_owner_input_id: input_id.clone(),
        released_0831_candidate: None,
        candidate_digest,
        released_0831_completion_input_ids: None,
        completion_input_ids_digest,
        phase,
    };
    outbox.validate().unwrap();
    let directed_input = crate::mob_adapter::create_tracked_flow_step_input(
        "fixture-step",
        meerkat_core::types::ContentInput::Text("fixture-directed-input".to_string()),
        "fixture-run",
        None,
        &input_id.to_string(),
    )
    .unwrap();
    let mut state = InputState::new_accepted(input_id);
    state.directed_run_started_attribution =
        crate::input_state::DirectedRunStartedAttribution::from_input(&directed_input).unwrap();
    state.interaction_terminal_outbox = Some(outbox);
    let stored = StoredInputState {
        state,
        seed: InputStateSeed::new_accepted(),
    };
    let record = InputStatePersistenceRecord::from_machine_snapshot(stored.clone()).unwrap();
    (stored, record)
}

#[cfg(test)]
pub(crate) async fn assert_pending_terminal_owner_index_contract(store: &dyn RuntimeStore) {
    let runtime_id =
        LogicalRuntimeId::new(format!("pending-terminal-index-{}", uuid::Uuid::now_v7()));
    let mut ids = [InputId::new(), InputId::new(), InputId::new()];
    ids.sort_by_key(|input_id| input_id.0);
    let fixtures = ids
        .iter()
        .cloned()
        .map(|input_id| pending_terminal_owner_fixture(input_id, false))
        .collect::<Vec<_>>();
    for (_, record) in &fixtures {
        store
            .persist_input_state(&runtime_id, record)
            .await
            .unwrap();
    }

    let first_page = store
        .load_pending_terminal_owner_ids_page(&runtime_id, None, 2)
        .await
        .unwrap();
    assert_eq!(first_page, ids[..2]);
    let second_page = store
        .load_pending_terminal_owner_ids_page(&runtime_id, first_page.last(), 2)
        .await
        .unwrap();
    assert_eq!(second_page, ids[2..]);

    let (_, published) = pending_terminal_owner_fixture(ids[1].clone(), true);
    assert_eq!(
        store
            .compare_and_swap_input_states_atomically(
                &runtime_id,
                std::slice::from_ref(&fixtures[1].0),
                std::slice::from_ref(&published),
            )
            .await
            .unwrap(),
        InputStateBatchCasOutcome::Swapped
    );
    assert_eq!(
        store
            .load_pending_terminal_owner_ids_page(&runtime_id, None, 3)
            .await
            .unwrap(),
        vec![ids[0].clone(), ids[2].clone()]
    );
}

fn replacement_repair_blocked(
    evidence_digest: Option<String>,
    detail: impl Into<String>,
) -> RuntimeStoreError {
    RuntimeStoreError::MachineLifecycleRepairBlocked {
        evidence_digest,
        detail: detail.into(),
    }
}

/// Validate whether an exact lifecycle observation may be normalized.
///
/// Binding, fence, generation, and run atoms describe the dead process that
/// authored the observed row; they are not a durable high-water authority and
/// may be cleared by an exact-version cold-normalization CAS. Unsupported and
/// malformed rows remain fail-closed because this slice cannot prove their
/// custody fields safe to preserve.
fn validate_machine_lifecycle_replacement(
    current: &MachineLifecycleObservation,
    _current_raw: Option<&[u8]>,
    _replacement: &MachineLifecycleSnapshot,
) -> Result<(), RuntimeStoreError> {
    match current {
        MachineLifecycleObservation::Missing | MachineLifecycleObservation::Decoded { .. } => {
            Ok(())
        }
        MachineLifecycleObservation::Unsupported {
            evidence_digest,
            record_version,
            ..
        } => Err(replacement_repair_blocked(
            Some(evidence_digest.clone()),
            format!(
                "unsupported lifecycle record version {record_version} cannot prove fencing semantics"
            ),
        )),
        MachineLifecycleObservation::Malformed {
            evidence_digest,
            detail,
            ..
        } => Err(replacement_repair_blocked(
            Some(evidence_digest.clone()),
            format!("malformed lifecycle evidence is not reclaimable: {detail}"),
        )),
    }
}

struct PreparedMachineLifecycleReplacement {
    snapshot: MachineLifecycleSnapshot,
    bytes: Vec<u8>,
    version: MachineLifecycleObservationVersion,
}

impl PreparedMachineLifecycleReplacement {
    /// A runtime-authority normalization owns only lifecycle, binding, and run
    /// atoms. Preserve independent supervisor and unregister custody from the
    /// exact decoded row rather than copying it through the reconciler.
    fn preserve_observed_custody(
        mut self,
        current: &MachineLifecycleObservation,
    ) -> Result<Self, RuntimeStoreError> {
        if let MachineLifecycleObservation::Decoded { record, .. } = current {
            self.snapshot.supervisor_authority = record.supervisor_authority().clone();
            self.snapshot.unregister_progress = record.unregister_progress().cloned();
            self.bytes = MachineLifecycleStoreRecord::from_snapshot(&self.snapshot).encode()?;
            self.version = MachineLifecycleObservationVersion::from_raw_record(&self.bytes);
        }
        Ok(self)
    }
}

fn prepare_machine_lifecycle_replacement(
    commit: MachineLifecycleCommit,
) -> Result<PreparedMachineLifecycleReplacement, RuntimeStoreError> {
    let bytes = commit.store_record().encode()?;
    let version = MachineLifecycleObservationVersion::from_raw_record(&bytes);
    Ok(PreparedMachineLifecycleReplacement {
        snapshot: commit.into_snapshot(),
        bytes,
        version,
    })
}

fn decoded_prepared_machine_lifecycle_replacement(
    replacement: &PreparedMachineLifecycleReplacement,
) -> Result<DecodedMachineLifecycleObservation, RuntimeStoreError> {
    match classify_machine_lifecycle_record(&replacement.bytes) {
        MachineLifecycleObservation::Decoded { record, .. } => Ok(record),
        other => Err(RuntimeStoreError::Internal(format!(
            "machine-authorized lifecycle replacement did not decode: {other:?}"
        ))),
    }
}

/// Load the last persisted runtime-state projection from a generated lifecycle
/// record.
///
/// This is a projection of [`MachineLifecycleCommit`] authority. Store
/// implementations provide only opaque record bytes; the runtime crate owns the
/// decoding and rejects compatibility rows that are not machine lifecycle
/// records.
pub async fn load_runtime_state(
    store: &dyn RuntimeStore,
    runtime_id: &LogicalRuntimeId,
) -> Result<Option<RuntimeState>, RuntimeStoreError> {
    Ok(load_machine_lifecycle(store, runtime_id)
        .await?
        .map(|snapshot| snapshot.runtime_state()))
}

pub(crate) async fn load_machine_lifecycle(
    store: &dyn RuntimeStore,
    runtime_id: &LogicalRuntimeId,
) -> Result<Option<MachineLifecycleSnapshot>, RuntimeStoreError> {
    store
        .load_machine_lifecycle_record(runtime_id)
        .await?
        .map(|bytes| decode_machine_lifecycle_store_record(&bytes))
        .transpose()
}

/// Declared durable store record for generated machine lifecycle truth.
///
/// Stores receive this record from [`MachineLifecycleCommit`] and may persist
/// its encoded form. Loading must decode this exact record shape; compatibility
/// runtime-state projections are not lifecycle authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineLifecycleStoreRecord {
    snapshot: MachineLifecycleSnapshot,
}

impl MachineLifecycleStoreRecord {
    pub(crate) fn from_snapshot(snapshot: &MachineLifecycleSnapshot) -> Self {
        Self {
            snapshot: snapshot.clone(),
        }
    }

    /// Runtime state carried by this exact machine-authorized store record.
    ///
    /// Custom stores use this bounded fact to advance an existing session
    /// catalog projection in the same transaction as the lifecycle row.
    #[must_use]
    pub fn runtime_state(&self) -> RuntimeState {
        self.snapshot.runtime_state()
    }

    pub fn encode(&self) -> Result<Vec<u8>, RuntimeStoreError> {
        validate_supervisor_authority_snapshot(self.snapshot.supervisor_authority())
            .map_err(|error| RuntimeStoreError::WriteFailed(error.to_string()))?;
        validate_unregister_progress_snapshot(self.snapshot.unregister_progress())
            .map_err(|error| RuntimeStoreError::WriteFailed(error.to_string()))?;
        let wire = MachineLifecycleSnapshotStoreWire::from(&self.snapshot);
        serde_json::to_vec(&wire).map_err(|err| RuntimeStoreError::WriteFailed(err.to_string()))
    }
}

/// Machine-owned lifecycle commit token.
///
/// This token has no public constructor. RuntimeStore implementors can persist
/// the selected state and binding facts, but callers outside the machine/driver
/// commit path cannot select arbitrary lifecycle truth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineLifecycleCommit {
    snapshot: MachineLifecycleSnapshot,
    /// When set, the store must verify the CURRENT persisted lifecycle row
    /// still matches this exact version inside the same transaction that
    /// writes the commit, and fail the whole boundary with
    /// [`RuntimeStoreError::MachineLifecycleVersionConflict`] otherwise.
    /// `None` preserves the historical last-writer semantics of the live
    /// driver commit path, whose exclusive in-process authority already
    /// serializes writers.
    expected_version: Option<MachineLifecycleExpectedVersion>,
}

impl MachineLifecycleCommit {
    /// Test support: the lifecycle row a quiescent runtime placed at the
    /// given binding leaves: Idle, bound, with no run, no supervisor and no
    /// unregister progress.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn placed_idle_for_test(
        agent_runtime_id: &str,
        fence_token: u64,
        runtime_generation: u64,
        runtime_epoch_id: &str,
    ) -> Self {
        Self::new_with_binding_run_unregister_progress_and_live_bridge(
            RuntimeState::Idle,
            MachineLifecycleBindingFacts::new(
                Some(agent_runtime_id.to_string()),
                Some(fence_token),
                Some(runtime_generation),
                Some(runtime_epoch_id.to_string()),
            ),
            MachineLifecycleRunFacts::default(),
            SupervisorAuthoritySnapshot::UnboundNoReceipt,
            None,
            crate::live_execution::LiveBridgeRecoveryImage::default(),
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_binding(
        runtime_state: RuntimeState,
        binding: MachineLifecycleBindingFacts,
        supervisor_authority: SupervisorAuthoritySnapshot,
    ) -> Self {
        Self::new_with_binding_and_unregister_progress(
            runtime_state,
            binding,
            supervisor_authority,
            None,
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_binding_and_unregister_progress(
        runtime_state: RuntimeState,
        binding: MachineLifecycleBindingFacts,
        supervisor_authority: SupervisorAuthoritySnapshot,
        unregister_progress: Option<MachineUnregisterProgressSnapshot>,
    ) -> Self {
        Self::new_with_binding_run_and_unregister_progress(
            runtime_state,
            binding,
            MachineLifecycleRunFacts::default(),
            supervisor_authority,
            unregister_progress,
        )
    }

    pub(crate) fn new_with_binding_unregister_progress_and_live_bridge(
        runtime_state: RuntimeState,
        binding: MachineLifecycleBindingFacts,
        supervisor_authority: SupervisorAuthoritySnapshot,
        unregister_progress: Option<MachineUnregisterProgressSnapshot>,
        live_bridge_recovery: crate::live_execution::LiveBridgeRecoveryImage,
    ) -> Self {
        Self::new_with_binding_run_unregister_progress_and_live_bridge(
            runtime_state,
            binding,
            MachineLifecycleRunFacts::default(),
            supervisor_authority,
            unregister_progress,
            live_bridge_recovery,
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_binding_run_and_unregister_progress(
        runtime_state: RuntimeState,
        binding: MachineLifecycleBindingFacts,
        run: MachineLifecycleRunFacts,
        supervisor_authority: SupervisorAuthoritySnapshot,
        unregister_progress: Option<MachineUnregisterProgressSnapshot>,
    ) -> Self {
        Self::new_with_binding_run_unregister_progress_and_live_bridge(
            runtime_state,
            binding,
            run,
            supervisor_authority,
            unregister_progress,
            crate::live_execution::LiveBridgeRecoveryImage::default(),
        )
    }

    pub(crate) fn new_with_binding_run_unregister_progress_and_live_bridge(
        runtime_state: RuntimeState,
        binding: MachineLifecycleBindingFacts,
        run: MachineLifecycleRunFacts,
        supervisor_authority: SupervisorAuthoritySnapshot,
        unregister_progress: Option<MachineUnregisterProgressSnapshot>,
        live_bridge_recovery: crate::live_execution::LiveBridgeRecoveryImage,
    ) -> Self {
        Self {
            snapshot: MachineLifecycleSnapshot::new_with_run_unregister_progress_and_live_bridge(
                runtime_state,
                binding,
                run,
                supervisor_authority,
                unregister_progress,
                live_bridge_recovery,
            ),
            expected_version: None,
        }
    }

    /// This commit carrying `placement_witness`: the complete runtime
    /// placement a predecessor settlement keeps in the row between its
    /// internal registration and its sweep commit (record version 7).
    /// Every other writer builds its commit from its own authority, without
    /// one, and so drops it.
    #[must_use]
    pub(crate) fn with_placement_witness(
        mut self,
        placement_witness: Option<MachineLifecycleBindingFacts>,
    ) -> Self {
        self.snapshot = self.snapshot.with_placement_witness(placement_witness);
        self
    }

    /// Fence this commit on the exact lifecycle row version it was derived
    /// from. Used by cold recovery: between observing the persisted row and
    /// committing the recovered boundary another process may register or
    /// advance the runtime, and a blind upsert would stomp its truth.
    pub(crate) fn with_expected_version(
        mut self,
        expected: MachineLifecycleExpectedVersion,
    ) -> Self {
        self.expected_version = Some(expected);
        self
    }

    /// Runtime state selected by the owning MeerkatMachine transition.
    pub fn runtime_state(&self) -> RuntimeState {
        self.snapshot.runtime_state()
    }

    /// Durable lifecycle snapshot selected by the owning MeerkatMachine transition.
    pub fn snapshot(&self) -> &MachineLifecycleSnapshot {
        &self.snapshot
    }

    /// Durable record selected by the owning MeerkatMachine transition.
    pub fn store_record(&self) -> MachineLifecycleStoreRecord {
        MachineLifecycleStoreRecord::from_snapshot(&self.snapshot)
    }

    /// Exact prior row version this commit is fenced on, when the producer
    /// demanded compare-and-swap semantics. Store implementations MUST
    /// enforce it inside the same transaction that writes the commit.
    pub fn expected_version(&self) -> Option<&MachineLifecycleExpectedVersion> {
        self.expected_version.as_ref()
    }

    pub(crate) fn into_snapshot(self) -> MachineLifecycleSnapshot {
        self.snapshot
    }
}

/// Machine-authorized final-unregister persistence token.
///
/// The token bundles terminal lifecycle truth with the exact authorized input
/// snapshot. It has no public constructor and can only be minted by consuming
/// the private-field delete witness derived from the generated
/// `DeleteSnapshot` unregister verdict.
#[derive(Debug, Clone)]
pub struct UnregisterFinalizationCommit {
    machine_lifecycle: MachineLifecycleCommit,
    input_states: Vec<InputStatePersistenceRecord>,
    retired_ops_epoch: meerkat_core::RuntimeEpochId,
}

impl UnregisterFinalizationCommit {
    pub(crate) fn new(
        machine_lifecycle: MachineLifecycleCommit,
        input_states: Vec<InputStatePersistenceRecord>,
        retired_ops_epoch: meerkat_core::RuntimeEpochId,
        _authority: crate::meerkat_machine::DeleteOpsFinalizationAuthority,
    ) -> Self {
        Self {
            machine_lifecycle,
            input_states,
            retired_ops_epoch,
        }
    }

    pub(crate) fn into_parts(
        self,
    ) -> (
        MachineLifecycleSnapshot,
        Vec<InputStatePersistenceRecord>,
        meerkat_core::RuntimeEpochId,
    ) {
        (
            self.machine_lifecycle.into_snapshot(),
            self.input_states,
            self.retired_ops_epoch,
        )
    }

    /// Opaque encoded lifecycle record selected by final-unregister machine
    /// authority. External stores can persist this without gaining a way to
    /// construct or alter the authority token.
    pub fn lifecycle_store_record(&self) -> MachineLifecycleStoreRecord {
        self.machine_lifecycle.store_record()
    }

    /// Authorized input-state rows that must commit in the same transaction.
    pub fn input_states(&self) -> &[InputStatePersistenceRecord] {
        &self.input_states
    }

    /// Exact ops epoch retired by this finalization transaction.
    pub fn retired_ops_epoch(&self) -> &meerkat_core::RuntimeEpochId {
        &self.retired_ops_epoch
    }
}

/// One durable input row observed by [`RuntimeStore::load_input_states`].
#[derive(Debug, Clone)]
pub enum InputStateRow {
    /// The row decoded under this binary's persisted contract.
    Decoded(Box<StoredInputState>),
    /// The row's persisted bytes no longer decode. The row stays on disk
    /// untouched (forensics), and is reported typed so one damaged row does
    /// not make the runtime's other durable inputs unreadable.
    Corrupt {
        /// Row key as stored (the row's JSON no longer parses, so the typed
        /// `InputId` cannot be recovered from it).
        input_id: String,
        /// Decode failure detail.
        detail: String,
    },
}

/// Recovery projection of [`RuntimeStore::load_input_states`]: corrupt rows
/// are reported loudly and skipped so one damaged row cannot make the whole
/// runtime unrecoverable (the v0.8.7 failure mode). The damaged rows stay on
/// disk untouched for forensics.
pub async fn load_input_states_for_recovery(
    store: &dyn RuntimeStore,
    runtime_id: &LogicalRuntimeId,
) -> Result<Vec<StoredInputState>, RuntimeStoreError> {
    let mut states = Vec::new();
    for row in store.load_input_states(runtime_id).await? {
        match row {
            InputStateRow::Decoded(state) => states.push(*state),
            InputStateRow::Corrupt { input_id, detail } => {
                tracing::error!(
                    runtime_id = %runtime_id.0,
                    input_id = %input_id,
                    detail = %detail,
                    "durable input row no longer decodes; recovering the runtime's remaining inputs without it"
                );
            }
        }
    }
    Ok(states)
}

/// Exact durable owner rows observed while the backend retains its writer.
/// These facts are not reconstructed permission or a reusable absence proof.
#[doc(hidden)]
pub struct RuntimeStoreControllerRuntime {
    pub(crate) runtime_id: LogicalRuntimeId,
    pub(crate) lifecycle: MachineLifecycleObservation,
    pub(crate) input_states: Vec<StoredInputState>,
}

impl RuntimeStoreControllerRuntime {
    /// Package facts read by the actual backend under its retained reservation.
    ///
    /// Include every nonterminal input and every original of the current run,
    /// even when that original's input is terminal. Include orphan input owners
    /// with a `Missing` lifecycle rather than hiding them. Decode or physical
    /// binding failures must fail the visit; they are not evidence of absence.
    /// Constructing these facts grants no permission, authenticated client, or
    /// custody. Only the backend guard held through the callback retains custody.
    pub fn new(
        runtime_id: LogicalRuntimeId,
        lifecycle: MachineLifecycleObservation,
        input_states: Vec<StoredInputState>,
    ) -> Self {
        Self {
            runtime_id,
            lifecycle,
            input_states,
        }
    }

    pub fn runtime_id(&self) -> &LogicalRuntimeId {
        &self.runtime_id
    }

    pub fn lifecycle(&self) -> &MachineLifecycleObservation {
        &self.lifecycle
    }

    pub fn input_states(&self) -> &[StoredInputState] {
        &self.input_states
    }
}

/// The actual backend reservation, borrowed only by synchronous administration.
///
/// Implementors retain their actual writer lock or transaction and operation
/// fence until this value is dropped. The caller retains native custody for
/// the same period and must not await, re-enter a driver, or perform I/O in its
/// mutation callback.
/// An observation copied out of this carrier does not retain custody.
#[doc(hidden)]
pub trait RuntimeStoreControllerCustody: Send {
    /// Visit canonical owner facts under the same retained transaction. A true
    /// result stops the scan. Completed historical input bodies are not kept.
    /// Administration is linear in canonical lifecycle/input records and their
    /// decoded bytes, not accumulated event/receipt history. It has no lifetime
    /// record cap. A malformed or misbound record refuses that entire mutation;
    /// normal acquire/refresh does not invoke this administrative inventory.
    fn visit_runtimes(
        &self,
        visit: &mut dyn FnMut(&RuntimeStoreControllerRuntime) -> bool,
    ) -> Result<bool, RuntimeStoreError>;
}

/// Atomic persistence interface for runtime state.
///
/// Implementations:
/// - `InMemoryRuntimeStore` — in-memory, no durability (ephemeral/testing)
/// - `SqliteRuntimeStore` — SQLite-backed durable runtime state
///
/// A store may contain many logical runtime ids, but each id is controlled by
/// one live `MeerkatMachine` authority. Store transactions provide durable
/// atomicity; they are not a distributed lease for two machines concurrently
/// controlling the same logical runtime.
///
/// Every operation that mutates more than one input row evaluates the unique
/// idempotency-key constraint against the batch's complete final image. Target
/// rows relinquish their old keys as one logical set before any target claims
/// its successor key, so a valid key swap is accepted regardless of mutation
/// order. A duplicate final claim or a claim held by a row outside the mutation
/// set rejects the entire operation without exposing any sibling effect.
///
/// This object-safe carrier is implemented only by real persistence backends.
/// Its methods have the same contracts as the corresponding forwarding
/// methods on [`RuntimeStore`]. Durable operations are required; optional
/// custody capabilities explicitly default to absence or refusal. Forwarding
/// a custody capability preserves the actual backend's retained owner.
///
/// This is an implementor seam. Operational callers use [`RuntimeStore`] so a
/// decorator's intentional per-operation overrides remain observable.
#[doc(hidden)]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait RuntimeSessionAuthorityOps: Send + Sync {
    /// Mechanical lifetime custody of this actual backend. Decorators forward
    /// this carrier; a backend without this capability cannot enable governed
    /// execution. Ordinary operation on unsupported backends is unchanged.
    fn execution_custody(&self) -> Option<&RuntimeStoreExecutionCustody> {
        None
    }

    /// Try one actual backend writer reservation without async work or retries.
    /// Only the backend's retained governed execution claim can acquire it.
    /// Unsupported carriers refuse; decorators forward the actual backend.
    fn try_controller_mutation_custody<'a>(
        &'a self,
        claim: &'a RuntimeStoreExecutionClaim,
    ) -> Result<Box<dyn RuntimeStoreControllerCustody + 'a>, RuntimeStoreError> {
        let _ = claim;
        Err(RuntimeStoreError::Unsupported(
            "runtime store controller administration custody is unavailable".to_string(),
        ))
    }

    fn session_persistence_profile(&self) -> RuntimeSessionPersistenceProfile;

    fn session_boundary_authority_read_cost(&self) -> RuntimeSessionAuthorityReadCost;

    /// The longest one boundary commit through this backend may take before
    /// it reports its durable outcome, or `None` for a backend whose commits
    /// cannot stall. See [`RuntimeStore::commit_outcome_deadline`].
    fn commit_outcome_deadline(&self) -> Option<std::time::Duration> {
        Some(DEFAULT_COMMIT_OUTCOME_DEADLINE)
    }

    /// Bounded transcript facts of the committed WholeBlob document that
    /// `authority` identifies, when this store already knows them without
    /// reading the body.
    ///
    /// A store may answer only for facts it recorded from a typed session
    /// whose encoding has exactly `authority`'s row digest (for example at
    /// commit time). The answer is then exact for that authority, and `None`
    /// means unknown: the caller reads the committed body. The default knows
    /// nothing.
    fn recorded_whole_blob_transcript_facts(
        &self,
        authority: &WholeBlobStoreAuthority,
    ) -> Option<WholeBlobCommittedTranscriptFacts> {
        let _ = authority;
        None
    }

    /// Consume one exact store-verified physical activation proof and align
    /// the matching runtime HeadCanonical authority atomically.
    async fn activate_head_canonical_runtime_authority(
        &self,
        authority: meerkat_core::VerifiedHeadCanonicalAuthority,
    ) -> Result<HeadCanonicalRuntimeAuthorityActivation, RuntimeStoreError>;

    async fn commit_prepared_session_boundary_execution(
        &self,
        runtime_id: &LogicalRuntimeId,
        execution: PreparedRuntimeSessionCommitExecution,
    ) -> Result<PreparedRuntimeSessionCommitResult, RuntimeStoreError>;

    async fn load_session_boundary_authority(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<RuntimeSessionAuthority>, RuntimeStoreError>;

    /// Read metadata for an exact store-issued HeadCanonical boundary without
    /// materializing transcript rows. Compact backends must hydrate the
    /// authenticated metadata projection at their own transactional seam.
    async fn load_head_canonical_metadata(
        &self,
        authority: &HeadCanonicalStoreAuthority,
    ) -> Result<serde_json::Map<String, serde_json::Value>, RuntimeStoreError> {
        let runtime_id = LogicalRuntimeId::for_session(authority.session_id());
        let current = self.load_session_boundary_authority(&runtime_id).await?;
        if current
            .as_ref()
            .and_then(RuntimeSessionAuthority::head_canonical)
            != Some(authority)
        {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "metadata read authority is no longer current".to_string(),
            });
        }
        authority
            .boundary_head()
            .materialized_metadata()
            .map_err(|error| {
                RuntimeStoreError::ReadFailed(format!(
                    "exact HeadCanonical metadata unavailable: {error}"
                ))
            })
    }

    /// Read the metadata of whichever HeadCanonical boundary is current, with
    /// the authority and its metadata observed under one snapshot. A boundary
    /// commit racing this read yields the metadata before or after it, never
    /// an authority conflict. `None` when no HeadCanonical authority is
    /// current. The default observes one authority row and materializes from
    /// that same carrier; compact backends read both in one transaction.
    async fn load_current_head_canonical_metadata(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<serde_json::Map<String, serde_json::Value>>, RuntimeStoreError> {
        let Some(authority) = self
            .load_session_boundary_authority(runtime_id)
            .await?
            .and_then(|current| current.head_canonical().cloned())
        else {
            return Ok(None);
        };
        authority
            .boundary_head()
            .materialized_metadata()
            .map(Some)
            .map_err(|error| {
                RuntimeStoreError::ReadFailed(format!(
                    "current HeadCanonical metadata unavailable: {error}"
                ))
            })
    }

    async fn load_session_resume_observation(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<RuntimeSessionResumeObservation, RuntimeStoreError>;

    async fn load_whole_blob_store_authority(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<WholeBlobStoreAuthority>, RuntimeStoreError>;

    async fn load_committed_whole_blob_snapshot(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<CommittedWholeBlobSnapshot>, RuntimeStoreError>;
    /// Load the committed WholeBlob body bytes and their store authority
    /// WITHOUT decoding them into a `Session`.
    ///
    /// Two kinds of caller use this seam:
    /// - recovery of a committed document the current-envelope decoder
    ///   refuses;
    /// - callers that only hand the exact committed bytes back to this store,
    ///   such as the startup compaction checkpoint refresh. Such a caller must
    ///   verify the bytes' row sha256 against the returned authority's
    ///   `blob_sha256`, and the store validates them again when they are
    ///   re-committed.
    ///
    /// Readers that need a `Session` must keep using
    /// [`Self::load_committed_whole_blob_snapshot`], whose decode is the
    /// authority check. Stores that cannot serve raw bytes report
    /// `Unsupported`, and callers fall back to a decoding read.
    async fn load_committed_whole_blob_bytes(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<(Arc<Vec<u8>>, WholeBlobStoreAuthority)>, RuntimeStoreError> {
        let _ = runtime_id;
        Err(RuntimeStoreError::Unsupported(
            "this runtime store cannot serve raw committed WholeBlob bytes".to_string(),
        ))
    }

    /// Load only the typed metadata facts of the committed WholeBlob body.
    ///
    /// Realm-wide scans (successor search, ownership probes) must not decode
    /// every transcript. The default reads the raw committed bytes through
    /// [`Self::load_committed_whole_blob_bytes`] and partially decodes them;
    /// a store that cannot serve raw bytes reports `Unsupported`, and callers
    /// fall back to [`Self::load_committed_whole_blob_snapshot`].
    async fn load_committed_whole_blob_metadata(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<CommittedWholeBlobMetadata>, RuntimeStoreError> {
        match self.load_committed_whole_blob_bytes(runtime_id).await? {
            Some((bytes, authority)) => {
                CommittedWholeBlobMetadata::from_committed_bytes(bytes.as_ref(), authority)
                    .map(Some)
            }
            None => Ok(None),
        }
    }

    async fn commit_prepared_whole_blob_snapshot_cas(
        &self,
        runtime_id: &LogicalRuntimeId,
        prepared: PreparedWholeBlobSnapshotCas,
    ) -> Result<WholeBlobSnapshotCasOutcome, RuntimeStoreError>;

    async fn delete_runtime_session_catalog_entry(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<(), RuntimeStoreError>;

    async fn load_runtime_session_catalog_entry(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<RuntimeSessionCatalogEntry>, RuntimeStoreError>;

    async fn list_runtime_session_catalog_entries(
        &self,
        filter: meerkat_core::SessionFilter,
    ) -> Result<Vec<RuntimeSessionCatalogEntry>, RuntimeStoreError>;

    async fn write_prepared_whole_blob_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
        prepared: PreparedWholeBlobProvisionalTail,
    ) -> Result<WholeBlobProvisionalTailAuthority, RuntimeStoreError>;

    async fn load_whole_blob_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<CommittedWholeBlobProvisionalTail>, RuntimeStoreError>;

    async fn discard_whole_blob_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected: &WholeBlobProvisionalTailAuthority,
    ) -> Result<bool, RuntimeStoreError>;

    async fn write_prepared_head_canonical_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
        prepared: PreparedHeadCanonicalProvisionalTail,
    ) -> Result<HeadCanonicalProvisionalTailAuthority, RuntimeStoreError>;

    async fn load_head_canonical_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<HeadCanonicalProvisionalTailAuthority>, RuntimeStoreError>;

    async fn discard_head_canonical_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected: &HeadCanonicalProvisionalTailAuthority,
    ) -> Result<bool, RuntimeStoreError>;

    async fn load_durable_tail_recovery_source(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<PreparedDurableTailRecoverySource>, RuntimeStoreError>;

    async fn load_durable_tail_recovery_receipts(
        &self,
        runtime_id: &LogicalRuntimeId,
        run_id: &RunId,
    ) -> Result<Vec<PreparedRecoveryReceiptSource>, RuntimeStoreError>;

    async fn load_committed_recovery_boundary(
        &self,
        runtime_id: &LogicalRuntimeId,
        candidate_id: &str,
    ) -> Result<Option<CommittedRecoveryBoundary>, RuntimeStoreError>;
}

/// The busy window of one lock-acquiring transaction in a SQLite-backed store:
/// the shared busy timeout of the production connection profiles
/// (`meerkat_sqlite::SHARED_BUSY_TIMEOUT`). A transaction that cannot take its
/// lock within it fails with `SQLITE_BUSY` instead of waiting longer.
pub const COMMIT_BUSY_WINDOW: std::time::Duration = std::time::Duration::from_mins(1);

/// The default [`RuntimeStore::commit_outcome_deadline`]: one lock-acquiring
/// transaction per boundary commit, plus one busy window of margin for the
/// write-ahead log sync and checkpoint.
pub const DEFAULT_COMMIT_OUTCOME_DEADLINE: std::time::Duration =
    std::time::Duration::from_secs(2 * COMMIT_BUSY_WINDOW.as_secs());

/// How long a delivery owner keeps its generation reader's connection open
/// after the reader's last read.
///
/// - It bounds how long a quiet reader delays maintenance. The maintenance
///   fence waits for kept connections to close. An owner closes its reader's
///   connection when the reader has read nothing for this long, and before it
///   calls into the host (a delivery, a round of owed continuations, an address
///   resolution), which can wait. What it does with the connection open is
///   store operations, which the fence refuses, and claim-registry reads, so a
///   fence deadline longer than this plus one store tick always gets the
///   database (`rkat storage migrate` waits 10 s by default).
/// - It bounds what a quiet store holds open. An armed delivery owner keeps
///   at most one reader, so each runtime delivery inbox holds at most one
///   connection (descriptors for the database, its WAL, shared memory and
///   presence lock files, and the connection's page cache), and none once its
///   store has been quiet this long.
/// - The store watch ticks a busy shared store up to every 10 ms, and those
///   reads share the one kept connection. The reader's own open and close are
///   no change to the watch (its open creates the WAL and its index, its
///   close as the last connection removes them), so a quiet store's reader
///   closes at this bound and stays closed until a commit or the watch's
///   sweep. The sweep runs every 5 s, longer than this bound, so the reader
///   closes between sweeps and each sweep opens it again, as every read did
///   before.
pub const KEPT_DELIVERY_READER_IDLE: std::time::Duration = std::time::Duration::from_secs(1);

/// A delivery owner's reader of its store's durable delivery generation
/// ([`RuntimeStore::delivery_generation_reader`]).
///
/// A reader may keep a connection open between reads; its owner releases it
/// once the store has been quiet for [`KEPT_DELIVERY_READER_IDLE`], and before
/// it calls into the host.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait DeliveryGenerationReader: Send {
    /// The store's durable delivery generation, as
    /// [`RuntimeStore::load_delivery_generation`] reads it.
    async fn read(&mut self) -> Result<u64, RuntimeStoreError>;

    /// The generation, read for a store notification: a file change the
    /// store's watch reported, never its sweep. A reader may answer from its
    /// last read when it can tell, without opening the database, that nothing
    /// a read could see has changed since that read began; a notification of
    /// a read's own open or close, on a platform that reports one, then costs
    /// no open. The default reads. The owner reads a sweep through
    /// [`Self::read`], which always reads: the sweep bounds how long a change
    /// the reader cannot tell apart waits.
    async fn read_on_notification(&mut self) -> Result<u64, RuntimeStoreError> {
        self.read().await
    }

    /// Whether the reader keeps a connection open now.
    fn keeps_connection(&self) -> bool;

    /// Close what the reader keeps between reads; the next read opens again.
    fn release(&mut self);
}

/// What [`RuntimeStore::commit_prepared_whole_blob_run_rebase`] answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WholeBlobRunRebaseOutcome {
    /// The re-base is durable (or was already): the committed successor's
    /// authority and the run's new provisional tail on it.
    Applied {
        committed: WholeBlobStoreAuthority,
        tail: WholeBlobProvisionalTailAuthority,
    },
    /// The committed authority or the tail moved: nothing was written.
    Stale,
}

/// What [`RuntimeStore::import_whole_blob_session`] answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WholeBlobSessionImport {
    /// The runtime had no committed session document: the import committed
    /// this one, with its catalog entry and its pending compaction
    /// projection intents. Carries the authority the store issued for it.
    Created(WholeBlobStoreAuthority),
    /// The runtime's committed document already is these exact bytes: the
    /// import wrote nothing. Carries the current authority.
    AlreadyCurrent(WholeBlobStoreAuthority),
}

/// The key of one governed service call occurrence's rows in the
/// service-call audit log ([`RuntimeStore::append_service_call_audit`]): the
/// identity digest of the enrolled service original the occurrence's calls
/// were admitted under, and the schedule occurrence the trusted host
/// asserted for them. Data only: a key reads rows, it authorizes nothing.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ServiceCallAuditKey {
    original_digest: String,
    occurrence: String,
}

impl ServiceCallAuditKey {
    /// The key of `occurrence`'s rows under the service original whose
    /// identity digest is `original_digest`
    /// ([`crate::input_authority::ServiceCallRequest::audit_key`] derives
    /// it from a request).
    #[must_use]
    pub fn new(original_digest: impl Into<String>, occurrence: impl Into<String>) -> Self {
        Self {
            original_digest: original_digest.into(),
            occurrence: occurrence.into(),
        }
    }

    /// The enrolled service original's identity digest.
    #[must_use]
    pub fn original_digest(&self) -> &str {
        &self.original_digest
    }

    /// The schedule occurrence the trusted host asserted.
    #[must_use]
    pub fn occurrence(&self) -> &str {
        &self.occurrence
    }
}

/// One append to the service-call audit log: the observations Core staged
/// for one occurrence's calls since its last append, in the order they were
/// made.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ServiceCallAuditBatch {
    /// The occurrence's rows the observations follow.
    pub key: ServiceCallAuditKey,
    /// The observations, oldest first.
    pub observations:
        Vec<meerkat_authorization_contracts::audit::StoredAuthorizationAuditObservation>,
}

impl ServiceCallAuditBatch {
    /// `observations` for `key`'s rows, oldest first.
    #[must_use]
    pub fn new(
        key: ServiceCallAuditKey,
        observations: Vec<
            meerkat_authorization_contracts::audit::StoredAuthorizationAuditObservation,
        >,
    ) -> Self {
        Self { key, observations }
    }
}

/// One row of the service-call audit log, as its protected native read
/// ([`RuntimeStore::read_service_call_audit`]) returns it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ServiceCallAuditRecord {
    /// The row's place among its key's rows: 0 for the first, then one more
    /// for each row after it.
    pub sequence: u64,
    /// The observation, exactly as it was appended.
    pub observation: meerkat_authorization_contracts::audit::StoredAuthorizationAuditObservation,
}

impl ServiceCallAuditRecord {
    /// The row `sequence` of `observation`.
    #[must_use]
    pub fn new(
        sequence: u64,
        observation: meerkat_authorization_contracts::audit::StoredAuthorizationAuditObservation,
    ) -> Self {
        Self {
            sequence,
            observation,
        }
    }
}

/// The identity of one runtime's durable keyed input history. Bind it to
/// the destination before the first submission. Only a retained identity
/// matching that binding can support resubmission after restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DurableInputHistory {
    /// First observation. The store just persisted this identity.
    Established(uuid::Uuid),
    /// The store already held this identity beside the input ledger.
    Retained(uuid::Uuid),
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait RuntimeStore: Send + Sync {
    /// Required carrier for the complete store-owned session-authority seam.
    ///
    /// Decorators forward this one accessor. A fault-injection decorator may
    /// still override the individual forwarding method it intentionally
    /// perturbs. Omitting the carrier is therefore a compile error instead of
    /// a runtime `Unsupported` surprise.
    #[doc(hidden)]
    fn session_authority_ops(&self) -> &dyn RuntimeSessionAuthorityOps;

    /// Identify the admission history that keeps this runtime's durable
    /// idempotency keys across restart. The owner must issue a fresh identity
    /// for independent histories and keep it stable while retaining the keys.
    /// An in-memory store or a backend without that contract returns None.
    /// Copying or rolling back a database together with this identity lies
    /// outside this guarantee.
    async fn durable_input_history(
        &self,
        _runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<DurableInputHistory>, RuntimeStoreError> {
        Ok(None)
    }

    /// Actual backend execution owner, never the wrapper's pointer identity.
    fn execution_custody(&self) -> Option<&RuntimeStoreExecutionCustody> {
        self.session_authority_ops().execution_custody()
    }

    /// Retain the actual backend reservation through synchronous administration.
    #[doc(hidden)]
    fn try_controller_mutation_custody<'a>(
        &'a self,
        claim: &'a RuntimeStoreExecutionClaim,
    ) -> Result<Box<dyn RuntimeStoreControllerCustody + 'a>, RuntimeStoreError> {
        self.session_authority_ops()
            .try_controller_mutation_custody(claim)
    }

    /// Test support: this store instance's scripted loss of an
    /// input-persistence acknowledgement (see [`InputPersistAckLossFault`]).
    /// Only `SqliteRuntimeStore` returns one. Every other store, including a
    /// store that wraps a `SqliteRuntimeStore`, returns `None`, so a control
    /// that needs the seam fails closed instead of arming nothing.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    fn input_persist_ack_loss_fault_for_test(&self) -> Option<InputPersistAckLossFault> {
        None
    }

    /// Durable session representation owned by this store.
    ///
    /// Every backend carrier must choose explicitly. `WholeBlobV1`
    /// materializes and writes the accumulated session document at each
    /// boundary, so its ordinary persistence cost is O(document).
    /// `HeadCanonicalV1` commits the prepared head/suffix mutation and small
    /// runtime authority incrementally. Every profile must implement
    /// [`RuntimeSessionAuthorityOps::commit_prepared_session_boundary_execution`]
    /// directly; there is no checkpoint-derived or whole-blob compatibility
    /// bridge.
    fn session_persistence_profile(&self) -> RuntimeSessionPersistenceProfile {
        self.session_authority_ops().session_persistence_profile()
    }

    /// Declared cost of [`Self::load_session_boundary_authority`].
    ///
    /// The carrier default is deliberately unsupported. Backends opt in only
    /// after maintaining authority separately from the document body.
    fn session_boundary_authority_read_cost(&self) -> RuntimeSessionAuthorityReadCost {
        self.session_authority_ops()
            .session_boundary_authority_read_cost()
    }

    /// The longest a boundary commit or run terminalization through this
    /// store may legitimately take before it reports its durable outcome, or
    /// `None` for a store whose commits cannot stall.
    ///
    /// A runtime loop that waits longer than this for a persistent session's
    /// commit stops waiting: it marks the session reload-required and leaves
    /// the commit running, so the session's other work ends typed instead of
    /// waiting behind a store that never answers. A declaration that is too
    /// short costs a healthy session a reload; one that is too long only
    /// delays the typed end.
    ///
    /// The backend declares it through [`RuntimeSessionAuthorityOps`], so a
    /// pure decorator forwards it. A composed store whose commit runs
    /// lock-acquiring transactions of its own declares its inner store's
    /// declaration plus the busy timeout of each such transaction. The
    /// default is [`DEFAULT_COMMIT_OUTCOME_DEADLINE`].
    fn commit_outcome_deadline(&self) -> Option<std::time::Duration> {
        self.session_authority_ops().commit_outcome_deadline()
    }

    /// Consume one exact physical HeadCanonical activation proof at the
    /// backend construction boundary.
    async fn activate_head_canonical_runtime_authority(
        &self,
        authority: meerkat_core::VerifiedHeadCanonicalAuthority,
    ) -> Result<HeadCanonicalRuntimeAuthorityActivation, RuntimeStoreError> {
        self.session_authority_ops()
            .activate_head_canonical_runtime_authority(authority)
            .await
    }

    /// Commit one valid-by-construction prepared session boundary.
    ///
    /// Every backend carrier must override this operation. Only the backend
    /// can allocate the next physical revision and atomically bind it to the
    /// exact body/head, catalog projection, receipts, input rows, and lifecycle
    /// effects. A generic implementation cannot honestly mint store-issued
    /// authority.
    async fn commit_prepared_session_boundary(
        &self,
        runtime_id: &LogicalRuntimeId,
        request: PreparedRuntimeSessionCommit,
    ) -> Result<PreparedRuntimeSessionCommitResult, RuntimeStoreError> {
        self.session_authority_ops()
            .commit_prepared_session_boundary_execution(
                runtime_id,
                PreparedRuntimeSessionCommitExecution::ordinary(request),
            )
            .await
    }

    /// Commit one prepared session boundary while an external authority fence
    /// is retained across the physical target publication.
    ///
    /// This has no forwarding default through `session_authority_ops`: a
    /// RuntimeStore decorator must opt in explicitly so it cannot bypass its
    /// own write-epoch, projection, or recovery behavior. The verb accepts
    /// only `SnapshotOnly`; run, terminal, promotion, and recovery boundaries
    /// have their own machine-owned authority protocols and are refused.
    async fn commit_prepared_session_boundary_with_fence(
        &self,
        _runtime_id: &LogicalRuntimeId,
        _request: PreparedRuntimeSessionCommit,
        _write_fence: std::sync::Arc<dyn RuntimeStoreWriteFence>,
    ) -> Result<FencedPreparedRuntimeSessionCommitOutcome, RuntimeStoreError> {
        Err(RuntimeStoreError::Unsupported(
            "commit_prepared_session_boundary_with_fence".to_string(),
        ))
    }

    /// Load the versioned session authority for a runtime.
    ///
    /// Implementations may expose this only as a bounded authority-row read.
    /// There is intentionally no default fallback through
    /// [`Self::load_session_snapshot`]: callers poll this seam during
    /// reconciliation, so parsing a WholeBlob body here would turn degraded
    /// operation into an invisible O(document) loop.
    async fn load_session_boundary_authority(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<RuntimeSessionAuthority>, RuntimeStoreError> {
        self.session_authority_ops()
            .load_session_boundary_authority(runtime_id)
            .await
    }

    /// Materialize only the metadata named by this exact boundary authority.
    async fn load_head_canonical_metadata(
        &self,
        authority: &HeadCanonicalStoreAuthority,
    ) -> Result<serde_json::Map<String, serde_json::Value>, RuntimeStoreError> {
        self.session_authority_ops()
            .load_head_canonical_metadata(authority)
            .await
    }

    /// Materialize the metadata of the current HeadCanonical boundary under
    /// one snapshot with its authority.
    async fn load_current_head_canonical_metadata(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<serde_json::Map<String, serde_json::Value>>, RuntimeStoreError> {
        self.session_authority_ops()
            .load_current_head_canonical_metadata(runtime_id)
            .await
    }

    /// Atomically observe the body-free authority and lifecycle facts needed
    /// to authorize a session resume attempt.
    ///
    /// Backends must read the session authority, catalog projection, and raw
    /// lifecycle row under one snapshot. This method decodes no Session. On
    /// most backends it reads only those rows; the host store adapter
    /// (`spi::SpiRuntimeStore`) keeps the session authority among a
    /// runtime's rows, so it answers the first such read of a runtime whose
    /// rows are not resident by loading all of them from the host, the
    /// committed session document's bytes included (its row entry, or the
    /// chunk that holds it), and they then stay resident.
    async fn load_session_resume_observation(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<RuntimeSessionResumeObservation, RuntimeStoreError> {
        self.session_authority_ops()
            .load_session_resume_observation(runtime_id)
            .await
    }

    /// Observe only the fixed-size store-issued WholeBlob identity.
    async fn load_whole_blob_store_authority(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<WholeBlobStoreAuthority>, RuntimeStoreError> {
        self.session_authority_ops()
            .load_whole_blob_store_authority(runtime_id)
            .await
    }

    /// Atomically pair the WholeBlob body with its store-issued identity.
    ///
    /// This is the source for resume/rewrite payload verification. Polling
    /// callers must use [`Self::load_whole_blob_store_authority`] instead.
    async fn load_committed_whole_blob_snapshot(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<CommittedWholeBlobSnapshot>, RuntimeStoreError> {
        self.session_authority_ops()
            .load_committed_whole_blob_snapshot(runtime_id)
            .await
    }

    /// Metadata-only sibling of [`Self::load_committed_whole_blob_snapshot`].
    ///
    /// Reads the same atomically paired body and identity but decodes only
    /// the session-authority metadata, never the transcript rows. Stores that
    /// cannot serve raw committed bytes report `Unsupported`; callers then
    /// fall back to the full snapshot read.
    async fn load_committed_whole_blob_metadata(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<CommittedWholeBlobMetadata>, RuntimeStoreError> {
        self.session_authority_ops()
            .load_committed_whole_blob_metadata(runtime_id)
            .await
    }

    /// Commit one typed WholeBlob successor only while its exact store-issued
    /// predecessor remains current.
    ///
    /// Implementations compare only [`WholeBlobStoreAuthority`]. They must not
    /// derive currentness from Session checkpoint metadata or reread/compare a
    /// whole document.
    async fn commit_prepared_whole_blob_snapshot_cas(
        &self,
        runtime_id: &LogicalRuntimeId,
        prepared: PreparedWholeBlobSnapshotCas,
    ) -> Result<WholeBlobSnapshotCasOutcome, RuntimeStoreError> {
        self.session_authority_ops()
            .commit_prepared_whole_blob_snapshot_cas(runtime_id, prepared)
            .await
    }

    /// Delete one exact runtime's catalog projection.
    async fn delete_runtime_session_catalog_entry(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<(), RuntimeStoreError> {
        self.session_authority_ops()
            .delete_runtime_session_catalog_entry(runtime_id)
            .await
    }

    /// Load one bounded, body-free runtime session catalog entry.
    async fn load_runtime_session_catalog_entry(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<RuntimeSessionCatalogEntry>, RuntimeStoreError> {
        self.session_authority_ops()
            .load_runtime_session_catalog_entry(runtime_id)
            .await
    }

    /// List body-free catalog entries in deterministic updated-descending,
    /// session-id-ascending order.
    async fn list_runtime_session_catalog_entries(
        &self,
        filter: meerkat_core::SessionFilter,
    ) -> Result<Vec<RuntimeSessionCatalogEntry>, RuntimeStoreError> {
        self.session_authority_ops()
            .list_runtime_session_catalog_entries(filter)
            .await
    }

    /// Page the service-visible catalog in its original order. Implementations
    /// must report errors from the entire snapshot, even after filling a page.
    async fn list_visible_session_catalog_entries(
        &self,
        mut query: meerkat_core::service::SessionQuery,
    ) -> Result<Vec<RuntimeSessionCatalogEntry>, RuntimeStoreError> {
        let catalog = self
            .list_runtime_session_catalog_entries(meerkat_core::SessionFilter::default())
            .await?;
        Ok(catalog
            .into_iter()
            .filter(|entry| entry.take_for_page(&mut query))
            .collect())
    }

    /// Write one typed provisional WholeBlob candidate exactly once.
    async fn write_prepared_whole_blob_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
        prepared: PreparedWholeBlobProvisionalTail,
    ) -> Result<WholeBlobProvisionalTailAuthority, RuntimeStoreError> {
        self.session_authority_ops()
            .write_prepared_whole_blob_provisional_tail(runtime_id, prepared)
            .await
    }

    /// Atomically load one provisional authority and its candidate body.
    async fn load_whole_blob_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<CommittedWholeBlobProvisionalTail>, RuntimeStoreError> {
        self.session_authority_ops()
            .load_whole_blob_provisional_tail(runtime_id)
            .await
    }

    /// Discard only the exact provisional candidate named by `expected`.
    async fn discard_whole_blob_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected: &WholeBlobProvisionalTailAuthority,
    ) -> Result<bool, RuntimeStoreError> {
        self.session_authority_ops()
            .discard_whole_blob_provisional_tail(runtime_id, expected)
            .await
    }

    /// Persist one exact HeadCanonical provisional intent before the physical
    /// SessionStore CAS it authorizes.
    async fn write_prepared_head_canonical_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
        prepared: PreparedHeadCanonicalProvisionalTail,
    ) -> Result<HeadCanonicalProvisionalTailAuthority, RuntimeStoreError> {
        self.session_authority_ops()
            .write_prepared_head_canonical_provisional_tail(runtime_id, prepared)
            .await
    }

    /// Load only the fixed-size HeadCanonical provisional authority.
    async fn load_head_canonical_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<HeadCanonicalProvisionalTailAuthority>, RuntimeStoreError> {
        self.session_authority_ops()
            .load_head_canonical_provisional_tail(runtime_id)
            .await
    }

    /// Discard only the exact HeadCanonical provisional authority supplied.
    async fn discard_head_canonical_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected: &HeadCanonicalProvisionalTailAuthority,
    ) -> Result<bool, RuntimeStoreError> {
        self.session_authority_ops()
            .discard_head_canonical_provisional_tail(runtime_id, expected)
            .await
    }

    /// Load one store-owned durable-tail source from a single verified
    /// authority/physical-head snapshot.
    ///
    /// Only a backend that atomically owns runtime authority and canonical
    /// session rows can implement this. The default refuses instead of
    /// accepting caller-supplied session/head facts.
    async fn load_durable_tail_recovery_source(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<PreparedDurableTailRecoverySource>, RuntimeStoreError> {
        self.session_authority_ops()
            .load_durable_tail_recovery_source(runtime_id)
            .await
    }

    /// Load every exact original receipt row for one store-derived recovery
    /// candidate run, ordered by boundary sequence.
    ///
    /// The row token in each opaque result lets a supported-floor missing
    /// conversation digest be enriched in the same transaction as recovery.
    async fn load_durable_tail_recovery_receipts(
        &self,
        runtime_id: &LogicalRuntimeId,
        run_id: &RunId,
    ) -> Result<Vec<PreparedRecoveryReceiptSource>, RuntimeStoreError> {
        self.session_authority_ops()
            .load_durable_tail_recovery_receipts(runtime_id, run_id)
            .await
    }

    /// Load the durable exact-retry witness for one recovery candidate.
    ///
    /// Only a backend that owns runtime authority and the physical session
    /// head in one atomic resource may implement this. The generic WholeBlob
    /// profile has no way to recheck an external SessionStore row and therefore
    /// refuses rather than presenting a partial commit as converged recovery.
    async fn load_committed_recovery_boundary(
        &self,
        runtime_id: &LogicalRuntimeId,
        candidate_id: &str,
    ) -> Result<Option<CommittedRecoveryBoundary>, RuntimeStoreError> {
        self.session_authority_ops()
            .load_committed_recovery_boundary(runtime_id, candidate_id)
            .await
    }

    /// Whether [`RuntimeStore::atomic_apply`] durably records typed compaction
    /// projection intents in the same boundary as the session rewrite.
    /// Unknown/custom stores fail closed by default.
    fn supports_compaction_projection_outbox(&self) -> bool {
        false
    }

    /// Stable key for process-local auth/OAuth authority reuse across reopened
    /// handles for the same durable store.
    fn auth_authority_key(&self) -> Option<String> {
        None
    }

    /// How sessions on this store are hosted across processes (#1813).
    ///
    /// The default makes no multi-process claim: a store that offers no
    /// hosting claims keeps single-process behavior. Decorators must forward
    /// their inner store's capability.
    fn hosting_capability(&self) -> crate::session_hosting::HostingCapability {
        crate::session_hosting::HostingCapability::None
    }

    /// The self-fence of a store whose writes hold a host store fence
    /// ([`meerkat_core::host_store::SelfFence`]), or `None`, the default. The
    /// run loop's checkpointer reads its window right before each model call
    /// and each tool dispatch, and waits on a closed one for the writer's
    /// re-acquire ([`meerkat_core::host_store::SelfFence::dispatch_window`]).
    /// Decorators must forward their inner store's fence.
    fn self_fence(&self) -> Option<std::sync::Arc<dyn meerkat_core::host_store::SelfFence>> {
        None
    }

    /// Whether this store refuses every later call that needs `runtime_id`'s
    /// state until its realm is reopened, or beyond: a host store realm that
    /// lost its fence, or whose scope of that runtime is poisoned (a batch of
    /// it failed, or its outcome stayed unknown) or quarantined (the store
    /// reports a conflict for it, refused until the scope is repaired in the
    /// store and the realm is reopened). Nothing a caller writes for the
    /// runtime lands before that, so the store keeps the runtime's inputs as
    /// it last committed them, for the next start. A store answers `true`
    /// while the calls that need the runtime's state answer such a refusal
    /// ([`RuntimeStoreError::ScopeRefused`] or
    /// [`RuntimeStoreError::RealmRefused`]), and `false` otherwise; the
    /// runtime then tells the waiters of the inputs the store keeps that
    /// they stay queued. A poisoned scope's refusal ends before a reopen when
    /// the store recovers the scope, which a host store adapter does once
    /// the scope's writer holds its fence again, at a call through the store
    /// itself that needs the runtime's state or when a generation is opened
    /// ([`Self::open_runtime_generation`]): the answer is `false` from then
    /// on, except through a handle of an earlier writer generation, whose
    /// calls for the runtime stay refused. This answer recovers nothing: it
    /// is `true` until such a call has recovered the scope, also while the
    /// next one would. A store with no such refusal answers `false`, the
    /// default. Decorators must forward their inner store's answer.
    fn refuses_runtime_until_reopen(&self, runtime_id: &LogicalRuntimeId) -> bool {
        let _ = runtime_id;
        false
    }

    /// A handle on this store stamped with `runtime_id`'s writer generation,
    /// for a caller that builds a registration from the store, or `None`,
    /// the default, for a store that keeps no generations.
    ///
    /// A store that keeps generations advances a runtime's generation only
    /// when it recovers that runtime's state after a failure that left it
    /// refused. It may recover the state at any call that needs it, not
    /// only here: the generation advances whenever it does. A caller that
    /// builds a registration from the store asks for
    /// this handle first and hands it to what the registration writes
    /// through (its driver, its operations snapshot worker). The call itself
    /// advances nothing unless it recovered the runtime: two registrations
    /// built one after the other hold the same generation, and both write.
    /// Once a generation advanced, the store refuses every call that names
    /// the runtime through a handle stamped before, whoever still holds it
    /// and whenever it wakes, with [`RuntimeStoreError::ScopeRefused`];
    /// calls for any other runtime pass through a stamped handle unchanged.
    /// Generations are kept in memory only: a store that is opened again
    /// starts with none, and another process's writers are held off by the
    /// store's own fence, not by this.
    ///
    /// With `None` the caller goes on with the handle it holds. A decorator
    /// asks its inner store and, when that answers a handle, answers a
    /// decorator of its own over that handle. One that keeps this default
    /// hands out no stamped handle, so what is built from it writes through
    /// a handle with no generation; one that answers the inner store's
    /// handle as it is takes itself out of every call made through it.
    async fn open_runtime_generation(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<Arc<dyn RuntimeStore>>, RuntimeStoreError> {
        let _ = runtime_id;
        Ok(None)
    }

    /// A handle on this store stamped with `runtime_id`'s current writer
    /// generation, read without waiting for the runtime's state, or `None`,
    /// the default, for a store that keeps no generations
    /// ([`Self::open_runtime_generation`]).
    ///
    /// It is for a writer that is no registration and replaces what the store
    /// holds without comparing: such a writer takes the view before it reads
    /// what it is about to write and writes through it, so a write whose
    /// reading came before the runtime's state was recovered is refused
    /// instead of replacing the recovered state. A decorator forwards as for
    /// [`Self::open_runtime_generation`]: it answers a decorator of its own
    /// over the handle its inner store answers.
    fn runtime_generation_view(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Option<Arc<dyn RuntimeStore>> {
        let _ = runtime_id;
        None
    }

    /// The runtime scopes this store refuses that it cannot name by runtime
    /// id, each with its refusal naming the scope as the store does. A host
    /// store names a runtime's scope by a hash of the runtime id when the id
    /// does not fit its scope names verbatim (over 200 bytes, or with a
    /// control character), and knows the id only once a call named the
    /// runtime. Such a scope quarantined before any call named it (the store
    /// reports a conflict for it) refuses every call, but the reads that list
    /// runtimes by id cannot list it: they answer every runtime they can name
    /// ([`Self::list_runtimes_with_recovery_work`],
    /// [`Self::list_runtime_delivery_authorities_or_unavailable`], which
    /// reports these in its `unnamed`), so one such scope never refuses a
    /// store-wide read. A caller that must account for every runtime reads
    /// these too, and a caller that knows a runtime's id finds whether its
    /// scope is one of them with [`Self::refuses_runtime_until_reopen`]. A
    /// store that names every runtime it refuses answers none, the default.
    /// Decorators must forward their inner store's answer.
    fn unnamed_refused_runtimes(&self) -> Vec<RefusedScope> {
        Vec::new()
    }

    /// Load the exact generated runtime-delivery authority record.
    async fn load_runtime_delivery_authority(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<RuntimeDeliveryAuthorityRecord>, RuntimeStoreError> {
        let _ = runtime_id;
        Err(RuntimeStoreError::Unsupported(
            "load_runtime_delivery_authority".into(),
        ))
    }

    /// Load one durable runtime-delivery inbox row by stable identity.
    async fn load_runtime_delivery_record(
        &self,
        runtime_id: &LogicalRuntimeId,
        delivery_id: &str,
    ) -> Result<Option<RuntimeDeliveryStoreRecord>, RuntimeStoreError> {
        let _ = (runtime_id, delivery_id);
        Err(RuntimeStoreError::Unsupported(
            "load_runtime_delivery_record".into(),
        ))
    }

    /// Compare-and-swap generated delivery authority and optionally insert one
    /// inbox row in the same atomic boundary.
    ///
    /// `expected_revision = None` means the authority row must be absent.
    /// Stores enforce only exact CAS, row uniqueness, and atomicity; the
    /// generated machine decides sequence allocation and application order.
    async fn compare_and_swap_runtime_delivery_authority(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected_revision: Option<u64>,
        replacement: RuntimeDeliveryAuthorityRecord,
        inserted_delivery: Option<RuntimeDeliveryStoreRecord>,
    ) -> Result<RuntimeDeliveryAuthorityCasOutcome, RuntimeStoreError> {
        let _ = (
            runtime_id,
            expected_revision,
            replacement,
            inserted_delivery,
        );
        Err(RuntimeStoreError::Unsupported(
            "compare_and_swap_runtime_delivery_authority".into(),
        ))
    }

    /// Load the first binding of one continuation key, if any.
    async fn load_continuation_key_binding(
        &self,
        owner: &str,
        key: &str,
    ) -> Result<Option<ContinuationKeyBinding>, RuntimeStoreError> {
        let _ = (owner, key);
        Err(RuntimeStoreError::Unsupported(
            "load_continuation_key_binding".into(),
        ))
    }

    /// [`Self::compare_and_swap_runtime_delivery_authority`] that also writes
    /// the first binding of a continuation key, all or nothing.
    ///
    /// When the `(owner, key)` pair is already bound the store writes nothing
    /// and returns the existing binding; the caller decides replay or
    /// conflict from it.
    async fn compare_and_swap_runtime_delivery_authority_with_key_binding(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected_revision: Option<u64>,
        replacement: RuntimeDeliveryAuthorityRecord,
        inserted_delivery: RuntimeDeliveryStoreRecord,
        binding: ContinuationKeyBinding,
    ) -> Result<KeyedRuntimeDeliveryCasOutcome, RuntimeStoreError> {
        let _ = (
            runtime_id,
            expected_revision,
            replacement,
            inserted_delivery,
            binding,
        );
        Err(RuntimeStoreError::Unsupported(
            "compare_and_swap_runtime_delivery_authority_with_key_binding".into(),
        ))
    }

    /// The admission recorded for one continuation delivery, if any.
    async fn load_continuation_admission(
        &self,
        address: &LogicalRuntimeId,
        delivery_id: &str,
    ) -> Result<Option<ContinuationAdmission>, RuntimeStoreError> {
        let _ = (address, delivery_id);
        Err(RuntimeStoreError::Unsupported(
            "load_continuation_admission".into(),
        ))
    }

    /// Change the admission index entry of one continuation delivery by
    /// [`ContinuationAdmissionTransition::next`], reading and writing (or
    /// removing, for a release) it in one store transaction. A reservation
    /// is written before the input is admitted, so recovery can find an
    /// admission that reached the session but not the inbox
    /// acknowledgement.
    async fn transition_continuation_admission(
        &self,
        address: &LogicalRuntimeId,
        delivery_id: &str,
        transition: ContinuationAdmissionTransition,
    ) -> Result<ContinuationAdmissionOutcome, RuntimeStoreError> {
        let _ = (address, delivery_id, transition);
        Err(RuntimeStoreError::Unsupported(
            "transition_continuation_admission".into(),
        ))
    }

    /// List every generated delivery-authority record in this store, keyed by
    /// the runtime that owns it.
    ///
    /// This is the only cross-runtime delivery read. Every other delivery verb
    /// is scoped to one `runtime_id`, which makes a caller that wants a
    /// store-wide answer invent a candidate runtime set from somewhere else -
    /// and any such set can be wrong in the direction that matters: a runtime
    /// holding committed-but-undrained rows whose originating jobs have aged
    /// out of the caller's window is invisible, which is exactly the field
    /// symptom this exists to make visible.
    ///
    /// Deliberately uncapped. A limit here would restore the same class of
    /// miss one layer down. The pending arithmetic is NOT done here: how many
    /// rows are undrained is a fact of the generated delivery machine, and the
    /// store retains that machine's state without interpreting it.
    async fn list_runtime_delivery_authorities(
        &self,
    ) -> Result<Vec<(LogicalRuntimeId, RuntimeDeliveryAuthorityRecord)>, RuntimeStoreError> {
        Err(RuntimeStoreError::Unsupported(
            "list_runtime_delivery_authorities".into(),
        ))
    }

    /// [`Self::list_runtime_delivery_authorities`], answered per runtime: the
    /// record of every runtime the store can answer for, every runtime it
    /// refuses ([`UnavailableRuntime`]: a host store whose scope of that
    /// runtime is poisoned or quarantined), and every refused runtime scope
    /// it cannot name by runtime id (`unnamed`,
    /// [`Self::unnamed_refused_runtimes`]). An unavailable runtime, named or
    /// not, may hold pending rows, so a caller never reads it as holding
    /// none: a drain leaves it alone, a boot plan reads it as an obligation,
    /// and a total refuses.
    ///
    /// The default answers every record of
    /// [`Self::list_runtime_delivery_authorities`] and no unavailable
    /// runtime: a store whose listing answers all or nothing changes nothing.
    /// A decorator forwards this method to the store it wraps; left to the
    /// default, it answers through its own listing, which a host store
    /// refuses while any of its runtime scopes is poisoned or quarantined.
    async fn list_runtime_delivery_authorities_or_unavailable(
        &self,
    ) -> Result<RuntimeDeliveryAuthorityListing, RuntimeStoreError> {
        Ok(RuntimeDeliveryAuthorityListing::new(
            self.list_runtime_delivery_authorities().await?,
            Vec::new(),
        ))
    }

    /// Every runtime whose durable state holds recovery work, in one
    /// store-wide read that loads no runtime body. Each runtime appears once.
    ///
    /// A runtime holds recovery work when it has nonterminal input rows,
    /// pending terminal owners, a provisional tail (an open run cursor), a
    /// machine lifecycle record that names a current run or does not decode,
    /// input rows with no lifecycle record, or an ops lifecycle snapshot
    /// that owes work (a background operation completion its session was not
    /// woken for, or a detached job wait still running). An archived runtime
    /// holds none, by the rule the session owner applies: its session
    /// catalog entry carries the Archived terminal, or its machine lifecycle
    /// record names a Retired or Destroyed runtime (a retire records the
    /// archive only there). A retired runtime's work stays durable and runs
    /// once its session is revived: by a resume that names it, or by the next
    /// wake of a mob member still seated on it. A destroyed runtime's session
    /// is never revived. The host store adapter's open loads exactly the
    /// bodies of runtimes that hold work, by the same predicate.
    ///
    /// A mob boot reads this to decide which members it materializes: a
    /// member whose runtime appears here is materialized, and one with no
    /// other reason to start stays dormant until something wakes it. An
    /// implementation must therefore never omit a runtime that holds work
    /// and that it can name; a refused runtime scope it cannot name by
    /// runtime id is reported by [`Self::unnamed_refused_runtimes`] instead,
    /// and a boot attributes it to its member with
    /// [`Self::refuses_runtime_until_reopen`]. Listing a runtime that holds
    /// none only materializes its member early. The
    /// default answers [`RuntimeStoreError::Unsupported`]: a boot over such a
    /// store cannot tell which members hold work and materializes all of
    /// them. A decorator forwards this method to the store it wraps; left to
    /// the default, every boot through it materializes every member.
    async fn list_runtimes_with_recovery_work(
        &self,
    ) -> Result<Vec<LogicalRuntimeId>, RuntimeStoreError> {
        Err(RuntimeStoreError::Unsupported(
            "list_runtimes_with_recovery_work".into(),
        ))
    }

    /// Whether one runtime's durable state holds recovery work, by
    /// the predicate [`Self::list_runtimes_with_recovery_work`] applies: the
    /// per-runtime read a host asks of one session it holds dormant
    /// ([`crate::MeerkatMachine::session_work_state`]). It loads no runtime
    /// body. A runtime the store never held holds none.
    ///
    /// The default answers through the store-wide scan, so a store or a
    /// decorator that implements the scan answers this too, and one that
    /// does not answers [`RuntimeStoreError::Unsupported`]. A store answers
    /// it for the one runtime when it can, with the same predicate; a store
    /// that refuses runtimes it cannot name in its scan
    /// ([`Self::unnamed_refused_runtimes`]) answers it for the runtime the
    /// caller names, a refused one holding work.
    async fn runtime_holds_recovery_work(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<bool, RuntimeStoreError> {
        Ok(self
            .list_runtimes_with_recovery_work()
            .await?
            .contains(runtime_id))
    }

    /// The store's durable delivery generation (#1813): incremented in the
    /// same transaction as every delivery-authority commit, so another
    /// process that sees the store change learns, from one read, whether a
    /// delivery was committed. A store that never committed a delivery reads
    /// zero. Stores without cross-process hosting need not count.
    async fn load_delivery_generation(&self) -> Result<u64, RuntimeStoreError> {
        Ok(0)
    }

    /// A reader of [`Self::load_delivery_generation`] for one delivery
    /// owner's store ticks, or `None`, the default, to read through
    /// [`Self::load_delivery_generation`] on every tick.
    ///
    /// A store decorator forwards this to the store it wraps, or keeps the
    /// default and reads through its own `load_delivery_generation`.
    fn delivery_generation_reader(&self) -> Option<Box<dyn DeliveryGenerationReader>> {
        None
    }

    /// List durable inbox rows in generated sequence order.
    async fn list_runtime_delivery_records(
        &self,
        runtime_id: &LogicalRuntimeId,
        after_sequence: u64,
        limit: usize,
    ) -> Result<Vec<RuntimeDeliveryStoreRecord>, RuntimeStoreError> {
        let _ = (runtime_id, after_sequence, limit);
        Err(RuntimeStoreError::Unsupported(
            "list_runtime_delivery_records".into(),
        ))
    }

    /// Persist the runtime-owned OAuth login-flow payload snapshot.
    ///
    /// The AuthMachine owns admission/consume semantics; this payload snapshot
    /// carries the PKCE verifier and device-code correlation data needed to
    /// rehydrate active flows after a persistent runtime process restart.
    fn persist_auth_oauth_flow_snapshot(
        &self,
        snapshot_json: &[u8],
    ) -> Result<(), RuntimeStoreError> {
        let _ = snapshot_json;
        Err(RuntimeStoreError::Unsupported(
            "persist_auth_oauth_flow_snapshot".into(),
        ))
    }

    /// Load the runtime-owned OAuth login-flow payload snapshot, if present.
    fn load_auth_oauth_flow_snapshot(&self) -> Result<Option<Vec<u8>>, RuntimeStoreError> {
        Err(RuntimeStoreError::Unsupported(
            "load_auth_oauth_flow_snapshot".into(),
        ))
    }

    /// Atomically update the runtime-owned OAuth login-flow payload snapshot.
    ///
    /// Stores that support OAuth snapshots must override this with a lock,
    /// transaction, or compare-and-swap boundary. A load/compute/persist
    /// fallback is not safe for admission, capacity, or consume claims.
    fn update_auth_oauth_flow_snapshot(
        &self,
        _update: &mut AuthOAuthFlowSnapshotUpdate<'_>,
    ) -> Result<(), RuntimeStoreError> {
        Err(RuntimeStoreError::Unsupported(
            "update_auth_oauth_flow_snapshot".into(),
        ))
    }

    /// Atomically persist a session snapshot that is not a run boundary.
    ///
    /// Session-control snapshots update durable session authority without
    /// producing a [`RunBoundaryReceipt`].
    async fn commit_session_snapshot(
        &self,
        runtime_id: &LogicalRuntimeId,
        session_delta: SerializedSessionSnapshot,
    ) -> Result<(), RuntimeStoreError>;

    /// Import one whole-blob session document (the bytes a WholeBlob store
    /// keeps for a session) into this store, create-only, as ordinary
    /// writes: the verb a host uses to move existing sessions into a store.
    ///
    /// When `runtime_id` has no committed session document, the store
    /// commits this one in one atomic write (one transaction, one lock, or
    /// one host store batch after the chunk batches of a large document):
    /// the document under a new store-issued authority, its catalog entry,
    /// and every pending compaction projection intent the document carries
    /// as a pending outbox row ([`Self::load_pending_compaction_projections`]),
    /// so the intents' projection work is neither refused nor dropped. It
    /// answers [`WholeBlobSessionImport::Created`].
    ///
    /// When the committed document is exactly these bytes, it writes
    /// nothing and answers [`WholeBlobSessionImport::AlreadyCurrent`], so an
    /// interrupted import can run again. When another document is committed
    /// for the runtime, it writes nothing and refuses with
    /// [`RuntimeStoreError::SessionPersistenceAuthorityConflict`]: an import
    /// never overwrites. It also refuses, writing nothing, bytes that are not
    /// a session document of the session `runtime_id` belongs to, and a
    /// document carrying an intent the outbox already finalized or holds
    /// with other content.
    ///
    /// Unlike [`Self::commit_session_snapshot`], which refuses a document
    /// whose intents are not in the outbox yet, the import writes them
    /// there. The default answers [`RuntimeStoreError::Unsupported`]; the
    /// in-memory store and the host store adapter implement it. A decorator
    /// forwards it to the store it wraps: left to the default, an import
    /// through the decorator answers `Unsupported`.
    async fn import_whole_blob_session(
        &self,
        runtime_id: &LogicalRuntimeId,
        snapshot: SerializedSessionSnapshot,
    ) -> Result<WholeBlobSessionImport, RuntimeStoreError> {
        let _ = (runtime_id, snapshot);
        Err(RuntimeStoreError::Unsupported(
            "import_whole_blob_session".into(),
        ))
    }

    /// Commit one valid-by-construction WholeBlob transcript-rewrite boundary.
    ///
    /// Implementations compare the exact current authority with
    /// `boundary.expected_authority()` and write the already-materialized
    /// successor bytes once. If the exact successor authority is already
    /// current, return it without another physical write. Any other current
    /// authority conflicts. Stores must not decode the Session or reconstruct
    /// rewrite semantics; those proofs are sealed before this mechanical CAS.
    /// Under that same lock or transaction, refuse any change to a base
    /// pinned by a provisional tail. Only [`Self::commit_prepared_whole_blob_run_rebase`]
    /// can advance the base and restart the tail together.
    /// Exact successor compaction intents must match already-committed,
    /// non-finalized outbox rows inside the same lock or transaction.
    async fn commit_prepared_whole_blob_rewrite_boundary(
        &self,
        runtime_id: &LogicalRuntimeId,
        boundary: PreparedWholeBlobRewriteStoreParts,
    ) -> Result<WholeBlobStoreAuthority, RuntimeStoreError>;

    /// Re-base a WholeBlob run at a compaction: commit the compacted
    /// document as the session's committed base and restart the run's
    /// provisional tail on it, atomically (one transaction, one lock, or one
    /// host store batch).
    ///
    /// The call compares BOTH the current committed authority with
    /// `rebase.rewrite().expected_authority()` AND the current provisional
    /// tail with `rebase.expected_tail()` (`None`: no tail exists). When both
    /// match, it writes the committed successor exactly as
    /// [`Self::commit_prepared_whole_blob_rewrite_boundary`] does (bytes,
    /// authority one revision on, catalog entry keeping the runtime state,
    /// quarantine cleared), records the successor's compaction intents in the
    /// outbox (the re-base is that compaction's boundary: an intent the outbox
    /// already finalized, or holds with other content, refuses), drops the
    /// old tail, and writes the candidate as the new tail: base = the
    /// committed authority just issued, the same run, candidate sequence one.
    /// It writes no run boundary receipt, no input row and no receipt row.
    ///
    /// When the current committed authority and tail already equal the
    /// exact successor pair ([`PreparedWholeBlobRunRebaseStoreParts::issued_authorities`]),
    /// the call answers `Applied` with them and writes nothing. Any other
    /// current state answers [`WholeBlobRunRebaseOutcome::Stale`] and writes
    /// nothing: another writer moved the session, and the run fails over.
    async fn commit_prepared_whole_blob_run_rebase(
        &self,
        runtime_id: &LogicalRuntimeId,
        rebase: PreparedWholeBlobRunRebaseStoreParts,
    ) -> Result<WholeBlobRunRebaseOutcome, RuntimeStoreError> {
        let _ = (runtime_id, rebase);
        Err(RuntimeStoreError::Unsupported(
            "commit_prepared_whole_blob_run_rebase".into(),
        ))
    }

    /// Whether this store implements
    /// [`Self::commit_prepared_whole_blob_run_rebase`].
    ///
    /// The session service re-bases a WholeBlob run after a compaction only
    /// over a store that answers `true`. Over any other store the run takes
    /// no round commit after its first rewrite, and its last round commit
    /// before that rewrite stays its resume point. Unknown and custom stores
    /// answer `false` by default; a store that implements the operation
    /// answers `true`, and a decorator forwards both together.
    fn supports_whole_blob_run_rebase(&self) -> bool {
        false
    }

    /// Append `batch` to the service-call audit log, the native owner of the
    /// audit of governed service calls: provider calls that no runtime input
    /// carries, so no input row's commit can hold their observations
    /// ([`crate::MeerkatMachine::prepare_service_call`]). The batch's rows
    /// follow every row its key already holds, in the batch's order, each
    /// under its key's next sequence, and the whole batch commits in one
    /// transaction or not at all. The log is append-only: no row is ever
    /// changed or removed. An empty batch writes nothing.
    ///
    /// A governed call waits for this append before it is sent, so an
    /// implementation must not wait without bound: it fails instead (on a
    /// held maintenance fence, or past its busy timeout behind another
    /// writer). The SQLite store fails at once under another holder's
    /// maintenance fence and waits at most its connection's busy timeout for
    /// each lock it takes.
    ///
    /// The default answers `Unsupported`, so a store without the log still
    /// compiles and Core refuses every service call over it before the call
    /// is sent. A decorator forwards this method and
    /// [`Self::read_service_call_audit`] to the store it wraps.
    async fn append_service_call_audit(
        &self,
        batch: ServiceCallAuditBatch,
    ) -> Result<(), RuntimeStoreError> {
        let _ = batch;
        Err(RuntimeStoreError::Unsupported(
            "append_service_call_audit".into(),
        ))
    }

    /// The protected native read of the service-call audit log: every row
    /// of `key`, in sequence order, with the full observations, for the
    /// trusted host. No surface projects these rows. A key with no rows
    /// reads as empty. The default answers `Unsupported`.
    ///
    /// An operation's rows end with its outcome, or its refusal. An operation
    /// whose rows end at its entry, with no outcome row, may have entered its
    /// dispatcher; it was cancelled or lost before its outcome (or refusal)
    /// was appended, or that append failed. Its outcome is unknown and it may
    /// have taken effect, the meaning `ToolError::OutcomeUncertain` gives an
    /// interrupted run's call.
    async fn read_service_call_audit(
        &self,
        key: &ServiceCallAuditKey,
    ) -> Result<Vec<ServiceCallAuditRecord>, RuntimeStoreError> {
        let _ = key;
        Err(RuntimeStoreError::Unsupported(
            "read_service_call_audit".into(),
        ))
    }

    /// Atomically persist session delta + receipt + input state updates.
    ///
    /// All writes MUST commit in a single atomic operation.
    /// If `session_store_key` is `Some`, validates that the snapshot belongs
    /// to that session and, for stores that physically share a `SessionStore`
    /// table, writes that table in the same transaction. Runtime snapshot
    /// authority remains keyed only by `runtime_id`; `session_store_key` must
    /// not create a raw session UUID runtime alias.
    /// Compaction intents must be inserted as pending outbox rows in this same
    /// boundary. An intent whose exact outbox identity is already finalized is
    /// a stale snapshot replay and must be rejected without mutating any part
    /// of the boundary.
    async fn atomic_apply(
        &self,
        runtime_id: &LogicalRuntimeId,
        session_delta: Option<SerializedSessionSnapshot>,
        receipt: RunBoundaryReceipt,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: Option<meerkat_core::types::SessionId>,
    ) -> Result<(), RuntimeStoreError>;

    /// Load exact compaction projection intents committed by atomic_apply but
    /// not yet acknowledged as finalized by the memory store.
    async fn load_pending_compaction_projections(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Vec<meerkat_core::CompactionProjectionIntent>, RuntimeStoreError> {
        let _ = runtime_id;
        Err(RuntimeStoreError::Unsupported(
            "load_pending_compaction_projections".to_string(),
        ))
    }

    /// Idempotently acknowledge post-commit memory finalization.
    ///
    /// The acknowledgement and removal of this exact intent from the
    /// authoritative persisted session snapshot MUST occur in one atomic
    /// boundary. The finalized outbox row remains as a tombstone so later
    /// snapshot writes can reject stale metadata replay.
    async fn mark_compaction_projection_finalized(
        &self,
        runtime_id: &LogicalRuntimeId,
        projection: &meerkat_core::CompactionProjectionId,
    ) -> Result<(), RuntimeStoreError> {
        let _ = (runtime_id, projection);
        Err(RuntimeStoreError::Unsupported(
            "mark_compaction_projection_finalized".to_string(),
        ))
    }

    /// Atomically persist a failed-but-applied runtime turn.
    ///
    /// This is the machine-terminal counterpart to [`Self::atomic_apply`]:
    /// the mutated session snapshot, boundary receipt, generated machine
    /// lifecycle record, and input/outbox state must become visible in one
    /// transaction. Implementations must never compose this from separate
    /// `atomic_apply` and `commit_machine_lifecycle` calls.
    async fn atomic_apply_with_machine_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
        session_delta: SerializedSessionSnapshot,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Result<(), RuntimeStoreError> {
        let _ = (
            runtime_id,
            session_delta,
            receipt,
            machine_lifecycle,
            input_updates,
            session_store_key,
        );
        Err(RuntimeStoreError::Unsupported(
            "atomic_apply_with_machine_lifecycle".to_string(),
        ))
    }

    /// Load all input states for a runtime, one row outcome per stored row.
    ///
    /// A row whose persisted bytes no longer decode under this binary's
    /// contract is surfaced as [`InputStateRow::Corrupt`] instead of failing
    /// the whole load: one damaged row must not make every other durable
    /// input unreadable. The store never drops or rewrites the damaged row;
    /// the caller owns the per-row skip/fail policy
    /// ([`RuntimeStore::load_input_states_strict`] is the fail-on-any
    /// projection).
    async fn load_input_states(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Vec<InputStateRow>, RuntimeStoreError>;

    /// Strict projection of [`RuntimeStore::load_input_states`]: every row
    /// must decode; the first corrupt row fails the whole load with its row
    /// identity in the typed error.
    async fn load_input_states_strict(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Vec<StoredInputState>, RuntimeStoreError> {
        let mut states = Vec::new();
        for row in self.load_input_states(runtime_id).await? {
            match row {
                InputStateRow::Decoded(state) => states.push(*state),
                InputStateRow::Corrupt { input_id, detail } => {
                    return Err(RuntimeStoreError::ReadFailed(format!(
                        "input state row `{input_id}` failed to decode: {detail}"
                    )));
                }
            }
        }
        Ok(states)
    }

    /// Load a specific boundary receipt.
    async fn load_boundary_receipt(
        &self,
        runtime_id: &LogicalRuntimeId,
        run_id: &RunId,
        sequence: u64,
    ) -> Result<Option<RunBoundaryReceipt>, RuntimeStoreError>;

    /// Load every durably committed boundary receipt for one run, in
    /// ascending sequence order.
    ///
    /// Recovery reads these to (a) derive the next boundary sequence for a
    /// recovered commit (an interrupted tool loop can already have committed
    /// `BoundaryContinue` receipts before losing only its final boundary)
    /// and (b) recover the exact contributing input identities the run
    /// already bound durably. The default probes ascending sequences through
    /// [`RuntimeStore::load_boundary_receipt`]; backends with range reads
    /// should override it.
    async fn load_committed_boundary_receipts(
        &self,
        runtime_id: &LogicalRuntimeId,
        run_id: &RunId,
    ) -> Result<Vec<RunBoundaryReceipt>, RuntimeStoreError> {
        // Receipt sequences are minted densely from 1 by the generated
        // machine; a gap therefore terminates the probe. The cap is a
        // corruption backstop, far above any real per-run boundary count.
        const PROBE_CAP: u64 = 100_000;
        let mut receipts = Vec::new();
        for sequence in 1..=PROBE_CAP {
            match self
                .load_boundary_receipt(runtime_id, run_id, sequence)
                .await?
            {
                Some(receipt) => receipts.push(receipt),
                None => return Ok(receipts),
            }
        }
        Err(RuntimeStoreError::ReadFailed(format!(
            "run {run_id} has more than {PROBE_CAP} boundary receipts; refusing to probe further"
        )))
    }

    /// Load one authoritative snapshot of all and only nonterminal input-state
    /// rows, with the exact domain-prefixed SHA-256 digest of each row's
    /// stored bytes and a set/absence token over the complete ordered set.
    ///
    /// Each row digest is a target-local compare token: recovery carries it
    /// back on fenced [`InputStatePersistenceRecord`]s. The snapshot's set
    /// token additionally fences inserts, removals, and terminality changes,
    /// including the empty-set case where there are no per-row tokens to CAS.
    ///
    /// Implementations that apply recovery MUST recompute the snapshot from
    /// the same complete, runtime-scoped nonterminal index/set inside the
    /// transaction that writes the boundary. A different set token fails the
    /// whole boundary with [`RuntimeStoreError::RecoveryInputSetConflict`];
    /// implementations MUST also enforce every
    /// [`InputStatePersistenceRecord::expected_row_digest`] in that
    /// transaction, failing with
    /// [`RuntimeStoreError::InputRowVersionConflict`] on mismatch.
    ///
    /// There is deliberately no compatibility derivation from decoded rows:
    /// reserializing a bundle proves only the current serializer's canonical
    /// representation, not the exact bytes the backend observed and will CAS.
    /// A backend must override this method only when it can return and enforce
    /// tokens for its actual stored-row representation. Wrappers and custom
    /// stores that cannot do so fail closed, and durable-tail recovery maps
    /// this typed absence of fencing capability to `Unfenceable`.
    async fn load_input_states_with_versions(
        &self,
        _runtime_id: &LogicalRuntimeId,
    ) -> Result<PreparedRecoveryInputSnapshot, RuntimeStoreError> {
        Err(RuntimeStoreError::Unsupported(
            "load_input_states_with_versions requires exact stored-row and complete-set tokens"
                .to_string(),
        ))
    }

    /// Load the latest committed whole-blob session snapshot for a runtime.
    ///
    /// Compatibility-only. A head-canonical implementation must return
    /// [`RuntimeStoreError::SessionPersistenceAuthorityConflict`] once a
    /// canonical authority row exists; returning a frozen migration BLOB would
    /// resurrect its predecessor as current truth.
    async fn load_session_snapshot(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<std::sync::Arc<Vec<u8>>>, RuntimeStoreError>;

    /// Remove the latest committed session snapshot for a runtime.
    ///
    /// This is used only as a fail-closed quarantine path when transcript
    /// rewrite audit failure makes the runtime snapshot itself invalid recovery
    /// authority and the service cannot restore the previous snapshot. An
    /// ordinary downstream compatibility-projection failure must retain the
    /// already-committed runtime snapshot for retry.
    /// Head-canonical stores must refuse this whole-document mutation.
    async fn clear_session_snapshot(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<(), RuntimeStoreError>;

    /// Replace the latest committed session snapshot only if it still matches
    /// `expected_current`.
    ///
    /// Used by fail-closed recovery when a rejected transcript-rewrite snapshot
    /// must be restored to its prior audited value. Implementations must compare
    /// and write atomically so recovery cannot overwrite newer runtime authority.
    /// Head-canonical stores must refuse this whole-document mutation.
    async fn replace_session_snapshot_if_current(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected_current: &[u8],
        replacement: Vec<u8>,
    ) -> Result<bool, RuntimeStoreError>;

    /// Remove the latest committed session snapshot only if it still matches
    /// `expected_current`.
    ///
    /// This is the conditional variant of the fail-closed quarantine path.
    /// Head-canonical stores must refuse this whole-document mutation.
    async fn clear_session_snapshot_if_current(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected_current: &[u8],
    ) -> Result<bool, RuntimeStoreError>;

    /// Report whether the runtime-projection fallback for `runtime_id` is
    /// quarantined.
    ///
    /// This is a durable single-owner fact: when
    /// [`clear_session_snapshot_if_current`](Self::clear_session_snapshot_if_current)
    /// matches and DELETEs a rejected runtime snapshot, the same atomic boundary
    /// records the quarantine marker. A subsequent live snapshot write clears it.
    /// Recovery reads this to decide whether a store-only projection may stand in
    /// for an absent runtime snapshot. The default is fail-safe (`false`): stores
    /// that cannot record the marker durably never claim a snapshot is
    /// quarantined.
    async fn is_runtime_projection_quarantined(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<bool, RuntimeStoreError> {
        let _ = runtime_id;
        Ok(false)
    }

    /// Persist a single input state (for durable-before-ack).
    async fn persist_input_state(
        &self,
        runtime_id: &LogicalRuntimeId,
        state: &InputStatePersistenceRecord,
    ) -> Result<(), RuntimeStoreError>;

    /// Atomically persist a batch of machine-authorized input shell updates.
    /// Used by per-input terminal outboxes so an N-input batch can never
    /// expose a mixed provisional/finalized or finalized/published phase.
    /// Idempotency-key ownership follows the trait's complete-final-image
    /// contract, including valid swaps between rows in this batch.
    async fn persist_input_states_atomically(
        &self,
        _runtime_id: &LogicalRuntimeId,
        states: &[InputStatePersistenceRecord],
    ) -> Result<(), RuntimeStoreError> {
        if states.is_empty() {
            return Ok(());
        }
        Err(RuntimeStoreError::Unsupported(
            "persist_input_states_atomically".to_string(),
        ))
    }

    /// Durable realization profile for
    /// [`Self::compare_and_swap_input_states_atomically`].
    fn input_state_batch_cas_implementation_profile(
        &self,
    ) -> InputStateBatchCasImplementationProfile {
        InputStateBatchCasImplementationProfile::Unsupported
    }

    /// Atomically replace an exact set of input-state rows only when every
    /// currently persisted row is byte-identical to its expected
    /// [`StoredInputState`] serialization.
    ///
    /// A row an earlier release wrote under an older
    /// `stored_input_state_version` is compared as this binary encodes the
    /// typed row it decodes to, since its version stamp alone differs from
    /// this binary's image of the same row.
    ///
    /// Expected and replacement batches must contain the same unique keys and
    /// at most [`MAX_INPUT_STATE_BATCH_CAS`] rows. If every current row already
    /// equals its replacement, implementations return
    /// [`InputStateBatchCasOutcome::Swapped`] without rewriting it; this makes
    /// a committed store-first transaction retryable after caller
    /// cancellation or acknowledgement loss. Missing rows, mixed
    /// expected/replacement images, and any other changed durable rows return
    /// [`InputStateBatchCasOutcome::Stale`] without writing a replacement.
    /// Implementations must hold one lock/transaction across the complete
    /// comparison and write set. Replacement idempotency-key ownership follows
    /// the trait's complete-final-image contract, including valid swaps between
    /// rows in this batch.
    async fn compare_and_swap_input_states_atomically(
        &self,
        _runtime_id: &LogicalRuntimeId,
        expected: &[StoredInputState],
        replacements: &[InputStatePersistenceRecord],
    ) -> Result<InputStateBatchCasOutcome, RuntimeStoreError> {
        let prepared = prepare_input_state_batch_cas(expected, replacements)?;
        if prepared.is_empty() {
            return Ok(InputStateBatchCasOutcome::Swapped);
        }
        Err(RuntimeStoreError::Unsupported(
            "compare_and_swap_input_states_atomically".to_string(),
        ))
    }

    /// Atomically replace an exact input-state batch while an external
    /// authority fence is held across the target write.
    ///
    /// Implementations must compare the target rows first, then retain both
    /// the target transaction and the external authority guard until every
    /// replacement is committed. This is the cold-registration recovery seam:
    /// a process whose lease expires or is superseded must never overwrite
    /// input work recovered by its successor.
    async fn compare_and_swap_input_states_atomically_with_fence(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected: &[StoredInputState],
        replacements: &[InputStatePersistenceRecord],
        write_fence: std::sync::Arc<dyn RuntimeStoreWriteFence>,
    ) -> Result<FencedInputStateBatchCasOutcome, RuntimeStoreError> {
        let prepared = prepare_input_state_batch_cas(expected, replacements)?;
        if prepared.is_empty() {
            return Ok(FencedInputStateBatchCasOutcome::Swapped);
        }
        let _ = (runtime_id, write_fence);
        Err(RuntimeStoreError::Unsupported(
            "compare_and_swap_input_states_atomically_with_fence".to_string(),
        ))
    }

    /// Atomically publish machine-normalized recovery input rows only while
    /// the exact store-owned input-set revision observed with the source rows
    /// remains current.
    ///
    /// Unlike ordinary bounded input CAS, this seam has no total-row cap and
    /// MUST compare `expected_revision` even when `replacements` is empty. The
    /// empty case is the absence-fence path: a concurrent first insert must
    /// make it stale. Each replacement additionally carries the exact
    /// predecessor-row digest returned in
    /// [`Self::load_input_states_with_versions`].
    ///
    /// A delete whose predecessor digest matches MUST still be refused for a
    /// row the store keeps ([`refuse_recovery_delete_of_a_kept_input_row`]:
    /// a terminal row, or one whose durability is not ephemeral), with
    /// [`RuntimeStoreError::RecoveryInputDeleteRefused`] and nothing of the
    /// mutation set written.
    async fn compare_and_swap_recovery_input_states_atomically(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected_revision: RecoveryInputSetRevision,
        mutations: &[RecoveryInputStateMutation],
    ) -> Result<InputStateBatchCasOutcome, RuntimeStoreError> {
        let _ = prepare_recovery_input_state_mutations(mutations)?;
        let _ = (runtime_id, expected_revision);
        Err(RuntimeStoreError::Unsupported(
            "compare_and_swap_recovery_input_states_atomically".to_string(),
        ))
    }

    /// Revision-fenced recovery input publication while an external runtime
    /// authority fence is held across the target transaction.
    ///
    /// Implementations MUST execute the external fence even for an empty
    /// replacement set, after comparing the store-owned revision and before
    /// committing. This prevents a zero-row bootstrap from bypassing either
    /// the absence witness or its runtime-authority lease.
    async fn compare_and_swap_recovery_input_states_atomically_with_fence(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected_revision: RecoveryInputSetRevision,
        mutations: &[RecoveryInputStateMutation],
        write_fence: std::sync::Arc<dyn RuntimeStoreWriteFence>,
    ) -> Result<FencedInputStateBatchCasOutcome, RuntimeStoreError> {
        let _ = prepare_recovery_input_state_mutations(mutations)?;
        let _ = (runtime_id, expected_revision, write_fence);
        Err(RuntimeStoreError::Unsupported(
            "compare_and_swap_recovery_input_states_atomically_with_fence".to_string(),
        ))
    }

    /// Load a single input state.
    async fn load_input_state(
        &self,
        runtime_id: &LogicalRuntimeId,
        input_id: &InputId,
    ) -> Result<Option<StoredInputState>, RuntimeStoreError>;

    /// Resolve one historical or live input through the store-owned
    /// idempotency-key index.
    ///
    /// Implementations MUST maintain a unique `(runtime_id, key) -> input_id`
    /// mapping atomically with every input-row insert, update, and delete.
    /// Presence and absence are authoritative only when the store proves, in
    /// the same backend snapshot as the keyed lookup, that every source row for
    /// the runtime has an unambiguous indexable key identity. A corrupt or
    /// otherwise unindexable row must return
    /// [`RuntimeStoreError::InputIdempotencyIndexUncertain`] for both hits and
    /// misses; it must never be treated as absence or ignored behind another
    /// indexed owner. A full input-history scan is not a conforming
    /// implementation. The returned digest binds the exact stored row bytes
    /// observed with the index lookup.
    async fn load_input_state_by_idempotency_key(
        &self,
        _runtime_id: &LogicalRuntimeId,
        _key: &IdempotencyKey,
    ) -> Result<Option<ExactInputStateObservation>, RuntimeStoreError> {
        Err(RuntimeStoreError::Unsupported(
            "load_input_state_by_idempotency_key requires an exact maintained index".to_string(),
        ))
    }

    /// Load an exact bounded set of input rows from one backend snapshot.
    ///
    /// Results have exactly the request's cardinality and order; a missing key
    /// occupies its corresponding `None` slot. Duplicate keys and batches
    /// larger than [`MAX_INPUT_STATE_BATCH_CAS`] are rejected. Implementations
    /// must perform one bounded backend read rather than repeatedly
    /// materializing a whole-blob ledger.
    async fn load_input_states_by_ids(
        &self,
        _runtime_id: &LogicalRuntimeId,
        input_ids: &[InputId],
    ) -> Result<Vec<Option<StoredInputState>>, RuntimeStoreError> {
        validate_input_state_batch_read_ids(input_ids)?;
        if input_ids.is_empty() {
            return Ok(Vec::new());
        }
        Err(RuntimeStoreError::Unsupported(
            "load_input_states_by_ids".to_string(),
        ))
    }

    /// Discover canonical owner ids for unfinished terminal work.
    ///
    /// Results are strictly ordered by [`InputId`], contain only ids greater
    /// than the stable exclusive `after` cursor, and contain at most `limit`
    /// entries. Implementations must maintain a store-owned index
    /// transactionally with input-state writes; scanning or decoding the
    /// accumulated input ledger inside this method violates the contract.
    ///
    /// The result is discovery only. Callers must hydrate and validate each
    /// owner's exact declared recipient batch through
    /// [`Self::load_input_states_by_ids`].
    async fn load_pending_terminal_owner_ids_page(
        &self,
        _runtime_id: &LogicalRuntimeId,
        after: Option<&InputId>,
        limit: usize,
    ) -> Result<Vec<InputId>, RuntimeStoreError> {
        validate_pending_terminal_owner_page(after, limit, &[])?;
        Err(RuntimeStoreError::Unsupported(
            "load_pending_terminal_owner_ids_page".to_string(),
        ))
    }

    /// Observe one physical machine-lifecycle row without collapsing corrupt
    /// or future-version bytes into absence.
    ///
    /// This is the recovery/reconciliation read surface. Custom stores must
    /// implement it explicitly; the default is capability-unavailable rather
    /// than inferring a total observation from the older strict decoder.
    async fn observe_machine_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<MachineLifecycleObservation, RuntimeStoreError> {
        let _ = runtime_id;
        Err(RuntimeStoreError::Unsupported(
            "observe_machine_lifecycle".to_string(),
        ))
    }

    /// Replace exactly one machine-lifecycle row when it is absent or still
    /// has the observed raw-content version.
    ///
    /// Built-in stores atomically compare the raw-content version and publish
    /// the machine-authorized replacement. Binding, generation, fence, and
    /// run atoms belong to the dead process that wrote the observed row; they
    /// are not durable high-waters and may be cleared by an exact-version
    /// cold-normalization CAS. The caller retains the prior raw digest for
    /// output-only diagnostics. Conflicts are ordinary level-triggered
    /// re-observation; unsupported or malformed bytes return
    /// [`RuntimeStoreError::MachineLifecycleRepairBlocked`].
    ///
    /// When a runtime session catalog entry already exists, an applied CAS
    /// must advance its runtime-state projection in the same atomic operation.
    async fn compare_and_swap_machine_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected: MachineLifecycleExpectedVersion,
        replacement: MachineLifecycleCommit,
    ) -> Result<MachineLifecycleCasOutcome, RuntimeStoreError> {
        let _ = (runtime_id, expected, replacement);
        Err(RuntimeStoreError::Unsupported(
            "compare_and_swap_machine_lifecycle".to_string(),
        ))
    }

    /// Replace exactly one lifecycle row while an external authority fence is
    /// held across the target write.
    ///
    /// This is the conditional-registration store seam. Built-in stores call
    /// `write_fence` inside the row lock/transaction after the exact raw-row
    /// comparison and immediately before publication. Custom stores must opt
    /// in explicitly; the default is capability-unavailable rather than an
    /// unfenced fallback to compare_and_swap_machine_lifecycle. An applied
    /// fence must also advance an existing runtime session catalog entry to
    /// the replacement state in that same operation. This includes an
    /// already-exact lifecycle row: the applied fence heals a stale catalog
    /// projection before returning [`FencedMachineLifecycleCasOutcome::AlreadyExact`].
    async fn compare_and_swap_machine_lifecycle_with_fence(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected: MachineLifecycleExpectedVersion,
        replacement: MachineLifecycleCommit,
        write_fence: std::sync::Arc<dyn RuntimeStoreWriteFence>,
    ) -> Result<FencedMachineLifecycleCasOutcome, RuntimeStoreError> {
        let _ = (runtime_id, expected, replacement, write_fence);
        Err(RuntimeStoreError::Unsupported(
            "compare_and_swap_machine_lifecycle_with_fence".to_string(),
        ))
    }

    /// Load the last persisted machine lifecycle record bytes, if any.
    ///
    /// Implementations return only the opaque bytes previously obtained from
    /// [`MachineLifecycleCommit::store_record`]. The runtime crate decodes
    /// these bytes through `load_runtime_state` or internal recovery helpers;
    /// stores must not promote compatibility rows or bare runtime states into
    /// lifecycle authority.
    async fn load_machine_lifecycle_record(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<Vec<u8>>, RuntimeStoreError>;

    /// Atomically commit machine-owned lifecycle state changes.
    ///
    /// Writes runtime state, generated runtime binding facts, and all input
    /// state updates in a single atomic operation. `MachineLifecycleCommit` has
    /// no public constructor, so this cannot be used by compatibility callers
    /// to pick runtime truth. If a runtime session catalog entry exists, its
    /// runtime-state projection must advance to [`MachineLifecycleCommit::runtime_state`]
    /// in the same operation.
    async fn commit_machine_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
        commit: MachineLifecycleCommit,
        input_states: &[InputStatePersistenceRecord],
    ) -> Result<(), RuntimeStoreError>;

    /// Atomically publish final unregister lifecycle truth and retire the
    /// matching ops-lifecycle epoch.
    ///
    /// The lifecycle record, input-state updates, and ops snapshot deletion
    /// MUST commit in one store transaction (or one indivisible in-memory
    /// critical section). A terminal lifecycle record with the old ops epoch
    /// still present is forbidden: recovery would otherwise resurrect stale
    /// operation/cursor authority after unregister. The commit also carries
    /// the exact retired ops epoch; implementations MUST atomically retain a
    /// durable deletion-wins fence for it, and every later
    /// `persist_ops_lifecycle` for that epoch must return
    /// [`RuntimeStoreError::OpsLifecycleEpochRetired`] rather than recreate the
    /// row. Implementations must also be idempotent so retry after a process
    /// crash following commit converges on the same terminal lifecycle with no
    /// ops snapshot and the same epoch fence.
    ///
    /// `Ok(())` means the whole finalization is visible. Every error except
    /// [`RuntimeStoreError::UnregisterFinalizationOutcomeUnknown`] MUST mean
    /// none of it is visible. A backend with an ambiguous commit
    /// acknowledgement must first resolve that ambiguity internally by
    /// reading its transaction authority. It may use the typed unknown error
    /// only when it cannot prove either the exact final state or the exact
    /// pre-transaction state; callers then retry without a durable rollback.
    /// The opaque token also proves the generated `DeleteSnapshot` verdict and
    /// bundles the exact lifecycle and input rows selected by the machine.
    ///
    /// The returned future is also a cancellation boundary: after it is
    /// dropped, no mutation from that invocation may become visible later.
    /// An implementation may leave the prior pair untouched or finish the
    /// entire atomic commit before cancellation is observable, but it must not
    /// detach a background write that can cross a same-runtime-ID replacement.
    /// If a runtime session catalog entry exists, its runtime-state projection
    /// is part of this same atomic finalization and is selected from
    /// [`UnregisterFinalizationCommit::lifecycle_store_record`].
    async fn commit_unregister_finalization(
        &self,
        runtime_id: &LogicalRuntimeId,
        finalization: UnregisterFinalizationCommit,
    ) -> Result<(), RuntimeStoreError> {
        let _ = (runtime_id, finalization);
        Err(RuntimeStoreError::Unsupported(
            "commit_unregister_finalization".into(),
        ))
    }

    /// Atomically initialize the ops lifecycle row if it is absent and return
    /// the canonical durable snapshot.
    ///
    /// The absence check, optional insert, and canonical read MUST share one
    /// store transaction (or one indivisible in-memory critical section).
    /// Concurrent initializer calls for the same runtime must therefore all
    /// observe the same epoch: exactly one candidate may become durable and
    /// every losing caller receives that winner's snapshot. The machine's
    /// stable registration transaction separately spans this store call
    /// through map publication/removal; this method is not a distributed
    /// machine lease. Implementations must also reject a candidate whose epoch
    /// is already covered by the unregister deletion-wins fence.
    ///
    /// Cancellation may leave the candidate as the canonical empty row: no
    /// bindings escape before this await completes, and the next registrar
    /// adopts the returned durable epoch. A cancelled invocation must never
    /// overwrite a row that was already present.
    ///
    /// There is intentionally no load-then-persist default. Custom stores
    /// that support durable ops lifecycle state must implement this atomic
    /// boundary or fail closed with [`RuntimeStoreError::Unsupported`].
    async fn initialize_ops_lifecycle_if_absent(
        &self,
        runtime_id: &LogicalRuntimeId,
        candidate: &crate::ops_lifecycle::PersistedOpsSnapshot,
    ) -> Result<crate::ops_lifecycle::PersistedOpsSnapshot, RuntimeStoreError> {
        let _ = (runtime_id, candidate);
        Err(RuntimeStoreError::Unsupported(
            "initialize_ops_lifecycle_if_absent".into(),
        ))
    }

    /// Persist a snapshot of the ops lifecycle registry state.
    ///
    /// Contract: this must complete without waiting on any state that a
    /// runtime task can hold across an `.await` (an async mutex or semaphore,
    /// a transaction or connection kept open across an await). The ops
    /// lifecycle persistence worker calls it while a terminal transition holds
    /// its runtime thread for the reply, so such a wait could wedge that
    /// thread behind a task it blocks (#1654). Short, await-free critical
    /// sections and blocking-pool work are fine.
    async fn persist_ops_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
        snapshot: &crate::ops_lifecycle::PersistedOpsSnapshot,
    ) -> Result<(), RuntimeStoreError> {
        let _ = (runtime_id, snapshot);
        Err(RuntimeStoreError::Unsupported(
            "persist_ops_lifecycle".into(),
        ))
    }

    /// Load a previously persisted ops lifecycle snapshot.
    async fn load_ops_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<crate::ops_lifecycle::PersistedOpsSnapshot>, RuntimeStoreError> {
        let _ = runtime_id;
        Err(RuntimeStoreError::Unsupported("load_ops_lifecycle".into()))
    }

    /// Delete a previously persisted ops lifecycle snapshot.
    async fn delete_ops_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<(), RuntimeStoreError> {
        let _ = runtime_id;
        Err(RuntimeStoreError::Unsupported(
            "delete_ops_lifecycle".into(),
        ))
    }

    // -----------------------------------------------------------------------
    // Direct peer-member semantic high-water
    // -----------------------------------------------------------------------

    /// Atomically admit one semantic incarnation or return the current durable
    /// high-water for this exact member session.
    ///
    /// Implementations must compare and update inside one transaction. The
    /// returned value is always the canonical durable high-water after the
    /// operation. No runtime/session bearer token is stored at this boundary.
    async fn admit_direct_member_incarnation_high_water(
        &self,
        member_session_id: &str,
        candidate: &meerkat_contracts::wire::supervisor_bridge::BridgeDirectMemberIncarnation,
    ) -> Result<
        meerkat_contracts::wire::supervisor_bridge::BridgeDirectMemberIncarnation,
        RuntimeStoreError,
    > {
        let _ = (member_session_id, candidate);
        Err(RuntimeStoreError::Unsupported(
            "admit_direct_member_incarnation_high_water".into(),
        ))
    }

    // -----------------------------------------------------------------------
    // Mob host binding rows (`runtime_mob_host_bindings`, multi-host mobs R8)
    // -----------------------------------------------------------------------
    //
    // Raw record-JSON accessors only: the TYPED record and the
    // transition-derived persistence authorities live mob-side
    // (`crates/meerkat-mob/src/runtime/host_actor.rs`); this store never interprets
    // the blob. CAS compares the full serialized record, mirroring the
    // `mob_runtime_supervisors` mechanics.

    /// Load the persisted host-binding record blob for `mob_id`, if any.
    async fn load_mob_host_binding(
        &self,
        mob_id: &str,
    ) -> Result<Option<Vec<u8>>, RuntimeStoreError> {
        let _ = mob_id;
        Err(RuntimeStoreError::Unsupported(
            "load_mob_host_binding".into(),
        ))
    }

    /// List every persisted host-binding row (boot recovery).
    async fn list_mob_host_bindings(&self) -> Result<Vec<(String, Vec<u8>)>, RuntimeStoreError> {
        Err(RuntimeStoreError::Unsupported(
            "list_mob_host_bindings".into(),
        ))
    }

    /// Insert the host-binding row for `mob_id` iff absent. Returns whether
    /// the row was inserted.
    async fn put_mob_host_binding_if_absent(
        &self,
        mob_id: &str,
        record_json: &[u8],
    ) -> Result<bool, RuntimeStoreError> {
        let _ = (mob_id, record_json);
        Err(RuntimeStoreError::Unsupported(
            "put_mob_host_binding_if_absent".into(),
        ))
    }

    /// Replace the host-binding row for `mob_id` iff the stored blob equals
    /// `expected_json`. Returns whether the swap applied.
    async fn compare_and_put_mob_host_binding(
        &self,
        mob_id: &str,
        expected_json: &[u8],
        next_json: &[u8],
    ) -> Result<bool, RuntimeStoreError> {
        let _ = (mob_id, expected_json, next_json);
        Err(RuntimeStoreError::Unsupported(
            "compare_and_put_mob_host_binding".into(),
        ))
    }

    /// Delete the host-binding row for `mob_id` iff the stored blob equals
    /// `expected_json`. Returns whether a row was deleted.
    async fn delete_mob_host_binding(
        &self,
        mob_id: &str,
        expected_json: &[u8],
    ) -> Result<bool, RuntimeStoreError> {
        let _ = (mob_id, expected_json);
        Err(RuntimeStoreError::Unsupported(
            "delete_mob_host_binding".into(),
        ))
    }

    /// Load the durable receipt for an already-completed host revocation.
    ///
    /// The blob is deliberately separate from `runtime_mob_host_bindings`:
    /// boot recovery must never mistake a revoke retry receipt for a live
    /// binding or revive the materialized-member rows that the revoke
    /// removed. The typed receipt and its transition witness live mob-side;
    /// this store treats it as opaque bytes.
    async fn load_mob_host_revocation(
        &self,
        mob_id: &str,
    ) -> Result<Option<Vec<u8>>, RuntimeStoreError> {
        let _ = mob_id;
        Err(RuntimeStoreError::Unsupported(
            "load_mob_host_revocation".into(),
        ))
    }

    /// List durable host-revocation receipts for boot recovery of exact
    /// reply-loss retries. Receipts are not bindings and carry no member
    /// revival rows.
    async fn list_mob_host_revocations(&self) -> Result<Vec<(String, Vec<u8>)>, RuntimeStoreError> {
        Err(RuntimeStoreError::Unsupported(
            "list_mob_host_revocations".into(),
        ))
    }

    /// Atomically delete the expected active binding and publish its revoke
    /// receipt. Returns `false` when the expected binding did not match; in
    /// that case neither write is visible.
    ///
    /// This is the durable terminal boundary for host revocation. A crash
    /// before it leaves the binding retryable; a crash after it leaves no
    /// binding/member rows to revive and an exact receipt to replay.
    async fn revoke_mob_host_binding(
        &self,
        mob_id: &str,
        expected_binding_json: &[u8],
        receipt_json: &[u8],
    ) -> Result<bool, RuntimeStoreError> {
        let _ = (mob_id, expected_binding_json, receipt_json);
        Err(RuntimeStoreError::Unsupported(
            "revoke_mob_host_binding".into(),
        ))
    }

    // -----------------------------------------------------------------------
    // Scoped tool grants (`runtime-tool-grants`)
    // -----------------------------------------------------------------------
    //
    // Raw record-JSON accessors only: the typed row (one grant's descriptor
    // and its generated `ToolGrantLifecycleMachine` state) and the audit
    // vocabulary live in `crate::tool_grant`; this store never interprets
    // the blobs. A grant row is filed under its subject's key, and each
    // subject's audit rows are numbered 0, 1, 2, ... in append order. CAS
    // compares the full stored row. The lifecycle audit rows a write carries
    // commit in the same transaction as the row, or not at all.
    //
    // Every default answers `Unsupported`, so a store without grants still
    // compiles; the grant service then refuses every grant, and a gated
    // name stays closed. A decorator forwards these methods to the store it
    // wraps.

    /// Load one grant's row, if any. This also settles approved issuance.
    /// After a [put](Self::put_tool_grant_if_absent) returns or its future
    /// is dropped, a later load through any handle must reflect the insert
    /// or establish it can no longer commit. If uncertain, wait or fail
    /// the read. An absent row authorizes release of the execution permit.
    async fn load_tool_grant(&self, grant_id: &str) -> Result<Option<Vec<u8>>, RuntimeStoreError> {
        let _ = grant_id;
        Err(RuntimeStoreError::Unsupported("load_tool_grant".into()))
    }

    /// Read every supplied subject together while excluding grant writers.
    /// The guard must cover new rows as well as changes through other store
    /// handles until dropped. Backends unable to prove this refuse.
    async fn fence_tool_grants(
        &self,
        subjects: &[String],
    ) -> Result<FencedToolGrants, RuntimeStoreError> {
        let _ = subjects;
        Err(RuntimeStoreError::Unsupported("fence_tool_grants".into()))
    }

    /// Every grant row filed under `subject_key`, as `(grant_id, row)` in
    /// grant id order. A subject with no grants reads as empty. A grant whose
    /// row the store refuses because it quarantined its scope (a host store
    /// reports a conflict for it) has an unknown subject: no subject's
    /// listing holds it, and [`Self::quarantined_tool_grants`] reports it.
    async fn list_tool_grants(
        &self,
        subject_key: &str,
    ) -> Result<Vec<(String, Vec<u8>)>, RuntimeStoreError> {
        let _ = subject_key;
        Err(RuntimeStoreError::Unsupported("list_tool_grants".into()))
    }

    /// Every tool grant whose row the store refuses because it quarantined
    /// the grant's scope (a host store reports a conflict for it, refused
    /// until the scope is repaired in the store and the realm is reopened).
    /// Its head, and so its subject and target, are unknown, so
    /// [`Self::list_tool_grants`] leaves it out of every subject's listing:
    /// the grant service reads these beside it, refuses a call no known live
    /// grant admits as unavailable, naming them, and lists them among the
    /// rows it cannot read. No store read. A store that quarantines nothing
    /// answers none, the default. Decorators must forward their inner
    /// store's answer.
    fn quarantined_tool_grants(&self) -> Vec<QuarantinedToolGrant> {
        Vec::new()
    }

    /// Insert `grant_id`'s row under `subject_key` iff no row has that id,
    /// appending `audit_rows` to the subject's log in the same transaction.
    /// Returns whether the row was inserted. On error or cancellation
    /// the outcome may be unknown. A detached writer must remain fenced
    /// against subsequent [loads](Self::load_tool_grant) until settled.
    async fn put_tool_grant_if_absent(
        &self,
        grant_id: &str,
        subject_key: &str,
        record_json: &[u8],
        audit_rows: &[Vec<u8>],
    ) -> Result<bool, RuntimeStoreError> {
        let _ = (grant_id, subject_key, record_json, audit_rows);
        Err(RuntimeStoreError::Unsupported(
            "put_tool_grant_if_absent".into(),
        ))
    }

    /// Replace `grant_id`'s row iff it is filed under `subject_key` and
    /// equals `expected_json`, appending `audit_rows` to the subject's log in
    /// the same transaction. Returns whether the swap applied; when it did
    /// not, nothing was written.
    async fn compare_and_put_tool_grant(
        &self,
        grant_id: &str,
        subject_key: &str,
        expected_json: &[u8],
        next_json: &[u8],
        audit_rows: &[Vec<u8>],
    ) -> Result<bool, RuntimeStoreError> {
        let _ = (grant_id, subject_key, expected_json, next_json, audit_rows);
        Err(RuntimeStoreError::Unsupported(
            "compare_and_put_tool_grant".into(),
        ))
    }

    /// Append `audit_rows` to `subject_key`'s log, after every row it holds
    /// and in order, in one transaction. An empty append writes nothing.
    async fn append_tool_grant_audit(
        &self,
        subject_key: &str,
        audit_rows: &[Vec<u8>],
    ) -> Result<(), RuntimeStoreError> {
        let _ = (subject_key, audit_rows);
        Err(RuntimeStoreError::Unsupported(
            "append_tool_grant_audit".into(),
        ))
    }

    /// At most `limit` of `subject_key`'s audit rows, as `(sequence, row)`
    /// in sequence order: those after `after` when it is given, else from
    /// the first. A subject with no rows reads as empty.
    async fn read_tool_grant_audit(
        &self,
        subject_key: &str,
        after: Option<u64>,
        limit: usize,
    ) -> Result<Vec<(u64, Vec<u8>)>, RuntimeStoreError> {
        let _ = (subject_key, after, limit);
        Err(RuntimeStoreError::Unsupported(
            "read_tool_grant_audit".into(),
        ))
    }
}

pub use memory::InMemoryRuntimeStore;
#[cfg(feature = "sqlite-store")]
pub use sqlite::{
    SqliteRuntimeStore, StandaloneWholeBlobConversionReport, StandaloneWholeBlobRuntimeConversion,
    StandaloneWholeBlobSessionSource, WholeBlobMediaRuntime, WholeBlobMediaStage,
};

#[cfg(test)]
mod runtime_store_write_fence_tests {
    use super::*;

    struct InvokeThenContradict {
        error: bool,
    }

    impl RuntimeStoreWriteFence for InvokeThenContradict {
        fn execute_if_current(
            &self,
            operation: Box<dyn FnOnce() -> Result<(), RuntimeStoreError> + '_>,
        ) -> Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError> {
            operation()?;
            if self.error {
                Err(RuntimeStoreError::Internal(
                    "synthetic post-commit fence error".to_string(),
                ))
            } else {
                Ok(RuntimeStoreWriteFenceOutcome::Conflict {
                    reason: "synthetic contradictory conflict".to_string(),
                })
            }
        }
    }

    struct AppliedWithoutInvocation;

    impl RuntimeStoreWriteFence for AppliedWithoutInvocation {
        fn execute_if_current(
            &self,
            _operation: Box<dyn FnOnce() -> Result<(), RuntimeStoreError> + '_>,
        ) -> Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError> {
            Ok(RuntimeStoreWriteFenceOutcome::Applied)
        }
    }

    struct DefaultFenceDecorator {
        inner: InMemoryRuntimeStore,
    }

    #[async_trait::async_trait]
    impl RuntimeStore for DefaultFenceDecorator {
        fn session_authority_ops(&self) -> &dyn RuntimeSessionAuthorityOps {
            &self.inner
        }

        async fn commit_session_snapshot(
            &self,
            runtime_id: &LogicalRuntimeId,
            session_delta: SerializedSessionSnapshot,
        ) -> Result<(), RuntimeStoreError> {
            self.inner
                .commit_session_snapshot(runtime_id, session_delta)
                .await
        }

        async fn commit_prepared_whole_blob_rewrite_boundary(
            &self,
            runtime_id: &LogicalRuntimeId,
            boundary: PreparedWholeBlobRewriteStoreParts,
        ) -> Result<WholeBlobStoreAuthority, RuntimeStoreError> {
            self.inner
                .commit_prepared_whole_blob_rewrite_boundary(runtime_id, boundary)
                .await
        }

        async fn atomic_apply(
            &self,
            runtime_id: &LogicalRuntimeId,
            session_delta: Option<SerializedSessionSnapshot>,
            receipt: RunBoundaryReceipt,
            input_updates: Vec<InputStatePersistenceRecord>,
            session_store_key: Option<meerkat_core::types::SessionId>,
        ) -> Result<(), RuntimeStoreError> {
            self.inner
                .atomic_apply(
                    runtime_id,
                    session_delta,
                    receipt,
                    input_updates,
                    session_store_key,
                )
                .await
        }

        async fn load_input_states(
            &self,
            runtime_id: &LogicalRuntimeId,
        ) -> Result<Vec<InputStateRow>, RuntimeStoreError> {
            self.inner.load_input_states(runtime_id).await
        }

        async fn load_boundary_receipt(
            &self,
            runtime_id: &LogicalRuntimeId,
            run_id: &RunId,
            sequence: u64,
        ) -> Result<Option<RunBoundaryReceipt>, RuntimeStoreError> {
            self.inner
                .load_boundary_receipt(runtime_id, run_id, sequence)
                .await
        }

        async fn load_session_snapshot(
            &self,
            runtime_id: &LogicalRuntimeId,
        ) -> Result<Option<std::sync::Arc<Vec<u8>>>, RuntimeStoreError> {
            self.inner.load_session_snapshot(runtime_id).await
        }

        async fn clear_session_snapshot(
            &self,
            runtime_id: &LogicalRuntimeId,
        ) -> Result<(), RuntimeStoreError> {
            self.inner.clear_session_snapshot(runtime_id).await
        }

        async fn replace_session_snapshot_if_current(
            &self,
            runtime_id: &LogicalRuntimeId,
            expected_current: &[u8],
            replacement: Vec<u8>,
        ) -> Result<bool, RuntimeStoreError> {
            self.inner
                .replace_session_snapshot_if_current(runtime_id, expected_current, replacement)
                .await
        }

        async fn clear_session_snapshot_if_current(
            &self,
            runtime_id: &LogicalRuntimeId,
            expected_current: &[u8],
        ) -> Result<bool, RuntimeStoreError> {
            self.inner
                .clear_session_snapshot_if_current(runtime_id, expected_current)
                .await
        }

        async fn persist_input_state(
            &self,
            runtime_id: &LogicalRuntimeId,
            state: &InputStatePersistenceRecord,
        ) -> Result<(), RuntimeStoreError> {
            self.inner.persist_input_state(runtime_id, state).await
        }

        async fn load_input_state(
            &self,
            runtime_id: &LogicalRuntimeId,
            input_id: &InputId,
        ) -> Result<Option<StoredInputState>, RuntimeStoreError> {
            self.inner.load_input_state(runtime_id, input_id).await
        }

        async fn load_machine_lifecycle_record(
            &self,
            runtime_id: &LogicalRuntimeId,
        ) -> Result<Option<Vec<u8>>, RuntimeStoreError> {
            self.inner.load_machine_lifecycle_record(runtime_id).await
        }

        async fn commit_machine_lifecycle(
            &self,
            runtime_id: &LogicalRuntimeId,
            commit: MachineLifecycleCommit,
            input_states: &[InputStatePersistenceRecord],
        ) -> Result<(), RuntimeStoreError> {
            self.inner
                .commit_machine_lifecycle(runtime_id, commit, input_states)
                .await
        }
    }

    #[test]
    fn successful_target_write_remains_applied_after_fence_contradiction() {
        for error in [false, true] {
            let invoked = std::sync::atomic::AtomicBool::new(false);
            let outcome =
                execute_runtime_store_write_fence(&InvokeThenContradict { error }, || {
                    invoked.store(true, std::sync::atomic::Ordering::SeqCst);
                    Ok(())
                })
                .unwrap();
            assert!(invoked.load(std::sync::atomic::Ordering::SeqCst));
            assert_eq!(outcome, RuntimeStoreWriteFenceOutcome::Applied);
        }
    }

    #[test]
    fn applied_without_target_write_is_rejected() {
        let invoked = std::sync::atomic::AtomicBool::new(false);
        let error = execute_runtime_store_write_fence(&AppliedWithoutInvocation, || {
            invoked.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        })
        .expect_err("Applied must prove target operation invocation");
        assert!(!invoked.load(std::sync::atomic::Ordering::SeqCst));
        assert!(matches!(error, RuntimeStoreError::Internal(_)));
    }

    #[test]
    fn non_snapshot_boundary_cannot_carry_external_write_fence() {
        let request = PreparedRuntimeSessionCommit::success(
            None,
            RunBoundaryReceipt {
                run_id: RunId::new(),
                boundary: meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunStart,
                contributing_input_ids: Vec::new(),
                conversation_digest: None,
                message_count: 0,
                sequence: 0,
                owner_contributions: Vec::new(),
            },
            Vec::new(),
            None,
        );
        let error = PreparedRuntimeSessionCommitExecution::fenced(
            request,
            std::sync::Arc::new(AppliedWithoutInvocation),
        )
        .expect_err("only snapshot boundaries may carry an external write fence");
        assert!(matches!(error, RuntimeStoreError::Unsupported(_)));
    }

    #[test]
    fn decorator_forwards_same_backend_execution_custody_in_both_orders() {
        let inner = InMemoryRuntimeStore::new();
        let decorated = DefaultFenceDecorator {
            inner: inner.clone(),
        };
        let direct_owner = RuntimeStore::execution_custody(&inner).unwrap();
        let decorated_owner = RuntimeStore::execution_custody(&decorated).unwrap();
        let direct = direct_owner.try_acquire_shared().unwrap();
        let mut wrapped = decorated_owner.try_acquire_shared().unwrap();
        assert_eq!(
            wrapped.try_upgrade_to_governed(),
            Err(RuntimeStoreExecutionCustodyError::Busy)
        );
        drop(direct);
        wrapped.try_upgrade_to_governed().unwrap();
        assert!(matches!(
            direct_owner.try_acquire_shared(),
            Err(RuntimeStoreExecutionCustodyError::Busy)
        ));
        drop(wrapped);
        let mut direct = direct_owner.try_acquire_shared().unwrap();
        direct.try_upgrade_to_governed().unwrap();
        assert!(matches!(
            decorated_owner.try_acquire_shared(),
            Err(RuntimeStoreExecutionCustodyError::Busy)
        ));
        drop(direct);
        decorated_owner.try_acquire_shared().unwrap();
    }

    #[tokio::test]
    async fn decorator_must_explicitly_opt_in_to_fenced_session_boundary() {
        let store = DefaultFenceDecorator {
            inner: InMemoryRuntimeStore::new(),
        };
        let session = meerkat_core::Session::new();
        let runtime_id = LogicalRuntimeId::for_session(session.id());
        let request = PreparedRuntimeSessionCommit::snapshot_only(
            BoundSessionCommit::sealed(std::sync::Arc::new(session)).unwrap(),
        );
        let error = store
            .commit_prepared_session_boundary_with_fence(
                &runtime_id,
                request,
                std::sync::Arc::new(AppliedWithoutInvocation),
            )
            .await
            .expect_err("default decorator must not forward fenced commit implicitly");
        assert!(matches!(error, RuntimeStoreError::Unsupported(_)));
    }

    /// A store that does not implement the service-call audit log answers
    /// `Unsupported` for its append and its read: the provided defaults,
    /// which a decorator that forwards nothing keeps.
    #[tokio::test]
    async fn a_store_without_the_service_call_audit_log_answers_unsupported() {
        let store = DefaultFenceDecorator {
            inner: InMemoryRuntimeStore::new(),
        };
        let key = ServiceCallAuditKey::new("original", "occurrence");
        let appended = store
            .append_service_call_audit(ServiceCallAuditBatch::new(
                key.clone(),
                vec![service_call_audit_tests::observation("attempt-1")],
            ))
            .await;
        assert!(
            matches!(appended, Err(RuntimeStoreError::Unsupported(_))),
            "{appended:?}"
        );
        let read = store.read_service_call_audit(&key).await;
        assert!(
            matches!(read, Err(RuntimeStoreError::Unsupported(_))),
            "{read:?}"
        );
    }

    /// A store that does not implement scoped tool grants answers
    /// `Unsupported` for every grant method: the provided defaults, which a
    /// decorator that forwards nothing keeps even when the store it wraps
    /// implements them.
    #[tokio::test]
    async fn a_store_without_tool_grants_answers_unsupported() {
        let store = DefaultFenceDecorator {
            inner: InMemoryRuntimeStore::new(),
        };
        assert!(matches!(
            store.load_tool_grant("g1").await,
            Err(RuntimeStoreError::Unsupported(_))
        ));
        assert!(matches!(
            store.list_tool_grants("s:a").await,
            Err(RuntimeStoreError::Unsupported(_))
        ));
        assert!(matches!(
            store
                .put_tool_grant_if_absent("g1", "s:a", b"one", &[])
                .await,
            Err(RuntimeStoreError::Unsupported(_))
        ));
        assert!(matches!(
            store
                .compare_and_put_tool_grant("g1", "s:a", b"one", b"two", &[])
                .await,
            Err(RuntimeStoreError::Unsupported(_))
        ));
        assert!(matches!(
            store
                .append_tool_grant_audit("s:a", &[b"row".to_vec()])
                .await,
            Err(RuntimeStoreError::Unsupported(_))
        ));
        assert!(matches!(
            store.read_tool_grant_audit("s:a", None, 1).await,
            Err(RuntimeStoreError::Unsupported(_))
        ));
    }

    /// Ending a subject's grants on a store without the grant domain ends
    /// none, since such a store holds no grant: a mob retirement ends the
    /// retiring identity's grants whatever store its runtime has.
    #[tokio::test]
    async fn ending_a_subjects_grants_on_a_store_without_grants_ends_none() {
        let store = DefaultFenceDecorator {
            inner: InMemoryRuntimeStore::new(),
        };
        let service = crate::tool_grant::ToolGrantService::new(std::sync::Arc::new(store));
        let subject = meerkat_core::tool_grant::ToolGrantSubject::session(
            meerkat_core::types::SessionId::new(),
        )
        .key();
        let ended = service
            .revoke_subject(&subject, crate::tool_grant::ToolGrantRevocation::default())
            .await;
        assert!(matches!(ended, Ok(0)), "{ended:?}");
    }

    /// A store that does not implement the whole-blob session import
    /// answers `Unsupported` and writes nothing: the provided default, which
    /// a decorator that does not forward the import keeps even when the
    /// store it wraps implements it.
    #[tokio::test]
    async fn a_store_without_the_session_import_answers_unsupported_and_writes_nothing() {
        let inner = InMemoryRuntimeStore::new();
        let store = DefaultFenceDecorator {
            inner: inner.clone(),
        };
        let session = meerkat_core::Session::new();
        let runtime_id = LogicalRuntimeId::for_session(session.id());
        let imported = store
            .import_whole_blob_session(
                &runtime_id,
                SerializedSessionSnapshot {
                    session_snapshot: std::sync::Arc::new(serde_json::to_vec(&session).unwrap()),
                },
            )
            .await;
        assert!(
            matches!(imported, Err(RuntimeStoreError::Unsupported(_))),
            "{imported:?}"
        );
        assert_eq!(
            inner.load_session_snapshot(&runtime_id).await.unwrap(),
            None
        );
    }

    /// A store that does not implement the obligation scan answers
    /// `Unsupported`: the provided default, which a decorator that does not
    /// forward the scan keeps even when the store it wraps answers it.
    #[tokio::test]
    async fn boot_obligation_scan_default_answers_unsupported() {
        let inner = InMemoryRuntimeStore::new();
        let runtime_id = LogicalRuntimeId::new("boot-obligation-default");
        inner
            .persist_input_state(
                &runtime_id,
                &InputStatePersistenceRecord::from_machine_snapshot(
                    StoredInputState::new_accepted(InputId::new()),
                )
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            inner.list_runtimes_with_recovery_work().await.unwrap(),
            vec![runtime_id],
            "the wrapped store answers the scan"
        );
        let store = DefaultFenceDecorator { inner };
        let scanned = store.list_runtimes_with_recovery_work().await;
        assert!(
            matches!(scanned, Err(RuntimeStoreError::Unsupported(_))),
            "{scanned:?}"
        );
    }
}

#[cfg(test)]
mod service_call_audit_tests {
    use super::*;
    use meerkat_authorization_contracts::audit::{
        AuditObservation, AuthorizationAuditObservation, StoredAuthorizationAuditObservation,
    };

    /// A distinguishable observation of a service call: its attempt names it.
    pub(super) fn observation(attempt: &str) -> StoredAuthorizationAuditObservation {
        StoredAuthorizationAuditObservation {
            contributors: Arc::from([]),
            observation: AuthorizationAuditObservation {
                operation_id: meerkat_core::OperationId::new(),
                execution_scope: meerkat_core::exact_operation::OperationExecutionScope::Domain,
                run_id: None,
                context_revision: None,
                review_attribution: None,
                delegate_attribution: None,
                observation: AuditObservation::ReviewAttemptStarted {
                    attempt_ref: attempt.to_owned(),
                },
            },
        }
    }

    /// Each row's sequence and the attempt its observation names.
    fn rows(records: &[ServiceCallAuditRecord]) -> Vec<(u64, String)> {
        records
            .iter()
            .map(|record| match &record.observation.observation.observation {
                AuditObservation::ReviewAttemptStarted { attempt_ref } => {
                    (record.sequence, attempt_ref.clone())
                }
                _ => (record.sequence, String::new()),
            })
            .collect()
    }

    fn expected(rows: &[(u64, &str)]) -> Vec<(u64, String)> {
        rows.iter()
            .map(|(sequence, attempt)| (*sequence, (*attempt).to_owned()))
            .collect()
    }

    /// The log reads empty before any append, writes nothing for an empty
    /// batch, keeps each key's rows in append order under sequences that
    /// continue across batches, keeps keys apart, and reads back each
    /// observation exactly.
    async fn appends_in_order_and_reads_back(store: &dyn RuntimeStore) {
        let key = ServiceCallAuditKey::new("original-a", "occurrence-1");
        let other = ServiceCallAuditKey::new("original-a", "occurrence-2");
        assert!(
            store
                .read_service_call_audit(&key)
                .await
                .unwrap()
                .is_empty()
        );
        store
            .append_service_call_audit(ServiceCallAuditBatch::new(key.clone(), Vec::new()))
            .await
            .unwrap();
        assert!(
            store
                .read_service_call_audit(&key)
                .await
                .unwrap()
                .is_empty()
        );

        let first = observation("a");
        store
            .append_service_call_audit(ServiceCallAuditBatch::new(
                key.clone(),
                vec![first.clone(), observation("b")],
            ))
            .await
            .unwrap();
        store
            .append_service_call_audit(ServiceCallAuditBatch::new(
                other.clone(),
                vec![observation("x")],
            ))
            .await
            .unwrap();
        store
            .append_service_call_audit(ServiceCallAuditBatch::new(
                key.clone(),
                vec![observation("c")],
            ))
            .await
            .unwrap();

        let records = store.read_service_call_audit(&key).await.unwrap();
        assert_eq!(rows(&records), expected(&[(0, "a"), (1, "b"), (2, "c")]));
        assert!(records[0].observation == first, "read back exactly");
        assert_eq!(
            rows(&store.read_service_call_audit(&other).await.unwrap()),
            expected(&[(0, "x")])
        );
    }

    #[tokio::test]
    async fn the_in_memory_service_call_audit_log_appends_in_order_and_reads_back() {
        appends_in_order_and_reads_back(&InMemoryRuntimeStore::new()).await;
    }

    /// The SQLite log, in the runtime store's file: its schema domain is
    /// provisioned by the first append (opening and reading the store
    /// provision nothing), and its rows outlive the store's reopen, the
    /// next append's sequence continuing after them.
    #[cfg(feature = "sqlite-store")]
    #[tokio::test]
    async fn the_sqlite_service_call_audit_log_appends_in_order_reads_back_and_outlives_a_reopen() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("runtime.sqlite3");
        let ledger_version = || {
            let conn = rusqlite::Connection::open(&path).unwrap();
            meerkat_sqlite::domain_version(&conn, "runtime-service-call-audit").unwrap()
        };
        let store = SqliteRuntimeStore::new(path.clone()).unwrap();
        let key = ServiceCallAuditKey::new("original-a", "occurrence-1");
        assert!(
            store
                .read_service_call_audit(&key)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            ledger_version(),
            None,
            "opening and reading provision nothing"
        );

        appends_in_order_and_reads_back(&store).await;
        assert_eq!(
            ledger_version(),
            Some(1),
            "the first append provisioned the log"
        );
        drop(store);

        let reopened = SqliteRuntimeStore::new(path.clone()).unwrap();
        reopened
            .append_service_call_audit(ServiceCallAuditBatch::new(
                key.clone(),
                vec![observation("d")],
            ))
            .await
            .unwrap();
        assert_eq!(
            rows(&reopened.read_service_call_audit(&key).await.unwrap()),
            expected(&[(0, "a"), (1, "b"), (2, "c"), (3, "d")])
        );
    }

    /// An append under another holder's maintenance fence fails typed at
    /// once (the fence guard never waits for the holder) and writes nothing;
    /// once the fence is released, the same append is written.
    #[cfg(feature = "sqlite-store")]
    #[tokio::test]
    async fn a_sqlite_append_under_another_holders_maintenance_fence_fails_typed_at_once() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("runtime.sqlite3");
        let store = SqliteRuntimeStore::new(path.clone()).unwrap();
        let key = ServiceCallAuditKey::new("original-a", "occurrence-1");
        // Another holder's exclusive fence: a raw lock on the fence file,
        // without this process's holder registry entry.
        let fence = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(meerkat_sqlite::fence_lock_path(&path))
            .unwrap();
        fence.try_lock().unwrap();

        let started = std::time::Instant::now();
        let fenced = store
            .append_service_call_audit(ServiceCallAuditBatch::new(
                key.clone(),
                vec![observation("a")],
            ))
            .await;
        assert!(
            matches!(fenced, Err(RuntimeStoreError::MaintenanceFenceHeld { .. })),
            "{fenced:?}"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "the fence guard does not wait for its holder"
        );

        fence.unlock().unwrap();
        drop(fence);
        store
            .append_service_call_audit(ServiceCallAuditBatch::new(
                key.clone(),
                vec![observation("a")],
            ))
            .await
            .unwrap();
        assert_eq!(
            rows(&store.read_service_call_audit(&key).await.unwrap()),
            expected(&[(0, "a")]),
            "only the append after the release was written"
        );
    }
}

#[cfg(test)]
mod store_authority_record_tests {
    use super::*;
    use meerkat_core::session_store::PreparedHeadCanonicalMutation;
    use meerkat_core::types::{Message, UserMessage};

    fn row_digest(byte: char) -> String {
        format!("row-sha256:{}", byte.to_string().repeat(64))
    }

    fn head_record() -> (
        meerkat_core::types::SessionId,
        meerkat_core::session_store::SessionHead,
        String,
    ) {
        let mut session = meerkat_core::Session::new();
        session.push(Message::User(UserMessage::text("canonical head")));
        let session_id = session.id().clone();
        let mutation =
            PreparedHeadCanonicalMutation::prepare(&session, None).expect("prepare canonical head");
        (
            session_id,
            mutation.successor_head().clone(),
            mutation.successor_head_token().to_string(),
        )
    }

    #[test]
    fn borrowed_whole_blob_provisional_prepare_encodes_once_and_retains_no_session() {
        let mut session = meerkat_core::Session::new();
        session.push(Message::User(UserMessage::text("candidate")));
        let session_id = session.id().clone();
        let base = WholeBlobStoreAuthority::issued(session_id.clone(), 7, row_digest('b'))
            .expect("valid base authority");
        let prepared =
            PreparedWholeBlobProvisionalTail::prepare_from_session(base, RunId::new(), 1, &session)
                .expect("prepare borrowed WholeBlob candidate");
        assert_eq!(
            prepared.whole_blob_encode_count(),
            1,
            "borrowed preparation must stream the Session exactly once"
        );
        let retained = prepared.clone();
        drop(prepared);
        drop(session);
        assert_eq!(
            retained.whole_blob_encode_count(),
            1,
            "cloning the bounded carrier must share bytes, not re-encode"
        );

        let (authority, artifact, digest, message_count, catalog, intents) = retained.into_parts();
        assert_eq!(authority.session_id(), &session_id);
        assert_eq!(
            authority.candidate_blob_sha256(),
            artifact.row_sha256_token()
        );
        assert_eq!(catalog.session_id(), &session_id);
        assert_eq!(catalog.message_count(), 1);
        assert_eq!(message_count, 1);
        assert!(!digest.is_empty());
        assert!(intents.is_empty());
        let decoded = meerkat_core::Session::from_persisted_bytes(artifact.bytes())
            .expect("carrier bytes remain independently usable after the Session is dropped");
        assert_eq!(decoded.id(), &session_id);
        assert_eq!(decoded.messages().len(), 1);
    }

    #[test]
    fn committed_whole_blob_decode_installs_store_owned_rewrite_lineage() {
        let mut session = meerkat_core::Session::new();
        session.push(Message::User(UserMessage::text("original")));
        let artifact = session
            .to_persisted_artifact()
            .expect("serialize WholeBlob document");
        let authority = WholeBlobStoreAuthority::issued(
            session.id().clone(),
            1,
            artifact.row_sha256_token().to_string(),
        )
        .expect("issue exact WholeBlob authority");
        let committed = CommittedWholeBlobSnapshot::new(artifact.bytes_arc(), authority)
            .expect("decode store-owned WholeBlob document");

        let mut decoded = committed.session().clone();
        let parent_revision = decoded.transcript_revision().expect("read parent revision");
        decoded
            .commit_transcript_rewrite(
                meerkat_core::TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
                vec![Message::User(UserMessage::text("edited"))],
                meerkat_core::TranscriptRewriteReason::new("test"),
                Some("runtime-store-test".to_string()),
                Some(parent_revision),
            )
            .expect("store-owned WholeBlob decode must carry exact rewrite lineage");
    }

    #[test]
    fn whole_blob_store_record_constructor_validates_every_fixed_field() {
        let session_id = meerkat_core::types::SessionId::new();
        let valid = WholeBlobStoreAuthority::from_store_record(
            WholeBlobStoreAuthority::VERSION,
            session_id.clone(),
            7,
            row_digest('a'),
        )
        .expect("valid WholeBlob record");
        assert_eq!(valid.authority_version(), WholeBlobStoreAuthority::VERSION);
        assert_eq!(valid.session_id(), &session_id);
        assert_eq!(valid.store_revision(), 7);
        assert_eq!(valid.blob_sha256(), row_digest('a'));

        for (version, revision, digest) in [
            (WholeBlobStoreAuthority::VERSION + 1, 7, row_digest('a')),
            (WholeBlobStoreAuthority::VERSION, 0, row_digest('a')),
            (WholeBlobStoreAuthority::VERSION, 7, String::new()),
            (
                WholeBlobStoreAuthority::VERSION,
                7,
                format!("sha256:{}", "a".repeat(64)),
            ),
            (WholeBlobStoreAuthority::VERSION, 7, row_digest('A')),
            (
                WholeBlobStoreAuthority::VERSION,
                7,
                format!("row-sha256:{}", "a".repeat(63)),
            ),
        ] {
            assert!(
                WholeBlobStoreAuthority::from_store_record(
                    version,
                    session_id.clone(),
                    revision,
                    digest,
                )
                .is_err()
            );
        }
    }

    #[test]
    fn head_canonical_store_record_constructor_validates_every_bound_fact() {
        let (session_id, head, token) = head_record();
        let valid = HeadCanonicalStoreAuthority::from_store_record(
            HeadCanonicalStoreAuthority::VERSION,
            session_id.clone(),
            11,
            head.clone(),
            token.clone(),
        )
        .expect("valid HeadCanonical record");
        assert_eq!(
            valid.authority_version(),
            HeadCanonicalStoreAuthority::VERSION
        );
        assert_eq!(valid.session_id(), &session_id);
        assert_eq!(valid.store_revision(), 11);
        assert_eq!(valid.boundary_head(), &head);
        assert_eq!(valid.committed_head_token(), token);

        assert!(
            HeadCanonicalStoreAuthority::from_store_record(
                HeadCanonicalStoreAuthority::VERSION + 1,
                session_id.clone(),
                11,
                head.clone(),
                token.clone(),
            )
            .is_err()
        );
        assert!(
            HeadCanonicalStoreAuthority::from_store_record(
                HeadCanonicalStoreAuthority::VERSION,
                session_id.clone(),
                0,
                head.clone(),
                token.clone(),
            )
            .is_err()
        );
        assert!(
            HeadCanonicalStoreAuthority::from_store_record(
                HeadCanonicalStoreAuthority::VERSION,
                session_id.clone(),
                11,
                head.clone(),
                String::new(),
            )
            .is_err()
        );
        assert!(
            HeadCanonicalStoreAuthority::from_store_record(
                HeadCanonicalStoreAuthority::VERSION,
                session_id.clone(),
                11,
                head.clone(),
                "head-cas:different".to_string(),
            )
            .is_err()
        );

        let mut wrong_session = head.clone();
        wrong_session.id = meerkat_core::types::SessionId::new();
        assert!(
            HeadCanonicalStoreAuthority::from_store_record(
                HeadCanonicalStoreAuthority::VERSION,
                session_id.clone(),
                11,
                wrong_session,
                token.clone(),
            )
            .is_err()
        );

        let mut missing_row_prefix = head.clone();
        missing_row_prefix.message_row_prefix = None;
        assert!(
            HeadCanonicalStoreAuthority::from_store_record(
                HeadCanonicalStoreAuthority::VERSION,
                session_id.clone(),
                11,
                missing_row_prefix,
                token.clone(),
            )
            .is_err()
        );

        let mut wrong_row_count = head.clone();
        wrong_row_count.message_count = wrong_row_count.message_count.saturating_add(1);
        assert!(
            HeadCanonicalStoreAuthority::from_store_record(
                HeadCanonicalStoreAuthority::VERSION,
                session_id.clone(),
                11,
                wrong_row_count,
                token.clone(),
            )
            .is_err()
        );

        let mut wrong_rewrite_count = head;
        wrong_rewrite_count.rewrite_count = wrong_rewrite_count.rewrite_count.saturating_add(1);
        assert!(
            HeadCanonicalStoreAuthority::from_store_record(
                HeadCanonicalStoreAuthority::VERSION,
                session_id,
                11,
                wrong_rewrite_count,
                token,
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod runtime_session_catalog_entry_tests {
    use super::*;
    use meerkat_core::session_store::PreparedHeadCanonicalMutation;
    use meerkat_core::types::{Message, UserMessage};

    fn labeled_session() -> meerkat_core::Session {
        let mut session = meerkat_core::Session::new();
        session.push(Message::User(UserMessage::text(
            "transcript body must not enter the catalog",
        )));
        session.set_metadata(
            RuntimeSessionCatalogEntry::SESSION_LABELS_KEY,
            serde_json::json!({
                "owner": "operations",
                "tier": "production"
            }),
        );
        session
    }

    #[test]
    fn public_session_projection_is_validated_and_body_free() {
        let session = labeled_session();
        let entry = RuntimeSessionCatalogEntry::from_session(
            &session,
            RuntimeSessionPersistenceProfile::WholeBlobV1,
            Some(RuntimeState::Idle),
        )
        .expect("typed Session projects to bounded catalog metadata");

        assert_eq!(entry.session_id(), session.id());
        assert_eq!(
            entry.persistence_profile(),
            RuntimeSessionPersistenceProfile::WholeBlobV1
        );
        assert_eq!(entry.created_at(), session.created_at());
        assert_eq!(entry.updated_at(), session.updated_at());
        assert_eq!(entry.message_count(), session.messages().len());
        assert_eq!(entry.total_tokens(), session.total_tokens());
        assert_eq!(
            entry.labels(),
            &BTreeMap::from([
                ("owner".to_string(), "operations".to_string()),
                ("tier".to_string(), "production".to_string()),
            ])
        );
        assert_eq!(entry.runtime_state(), Some(RuntimeState::Idle));

        let encoded = serde_json::to_string(&entry).expect("catalog entry serializes");
        assert!(
            !encoded.contains("transcript body must not enter the catalog"),
            "catalog projection must never carry transcript body data"
        );
    }

    #[test]
    fn public_head_projection_matches_session_catalog_facts() {
        let session = labeled_session();
        let mutation =
            PreparedHeadCanonicalMutation::prepare(&session, None).expect("prepare canonical head");
        let from_session = RuntimeSessionCatalogEntry::from_session(
            &session,
            RuntimeSessionPersistenceProfile::HeadCanonicalV1,
            None,
        )
        .expect("Session catalog projection");
        let from_head = RuntimeSessionCatalogEntry::from_head(
            mutation.successor_head(),
            RuntimeSessionPersistenceProfile::HeadCanonicalV1,
            None,
        )
        .expect("SessionHead catalog projection");

        assert_eq!(from_head, from_session);
    }

    #[test]
    fn public_catalog_projections_reject_malformed_labels() {
        let mut session = labeled_session();
        session.set_metadata(
            RuntimeSessionCatalogEntry::SESSION_LABELS_KEY,
            serde_json::json!(["not", "a", "label", "map"]),
        );

        assert!(matches!(
            RuntimeSessionCatalogEntry::from_session(
                &session,
                RuntimeSessionPersistenceProfile::WholeBlobV1,
                None,
            ),
            Err(RuntimeStoreError::WriteFailed(detail))
                if detail.contains("malformed catalog labels")
        ));

        let mutation =
            PreparedHeadCanonicalMutation::prepare(&session, None).expect("prepare canonical head");
        assert!(matches!(
            RuntimeSessionCatalogEntry::from_head(
                mutation.successor_head(),
                RuntimeSessionPersistenceProfile::HeadCanonicalV1,
                None,
            ),
            Err(RuntimeStoreError::WriteFailed(detail))
                if detail.contains("malformed catalog labels")
        ));
    }
}

#[cfg(test)]
mod lifecycle_record_compatibility_tests {
    use super::*;

    fn durable_live_bridge_evidence() -> crate::live_execution::LiveBridgeRecoveryImage {
        serde_json::from_value(serde_json::json!({
            "operations": [
                {
                    "operation_id": "op-in-flight",
                    "channel_id": "channel-in-flight",
                    "interaction_id": "interaction-in-flight",
                    "provider_turn_ref": "turn-in-flight",
                    "provider_delegation_ref": "delegation-in-flight",
                    "provider_call_ref": "call-in-flight",
                    "source_agent_identity": "executor-in-flight",
                    "canonical_context_revision": "context-in-flight",
                    "request_digest": "sha256:request-in-flight",
                    "phase": "execution_running",
                    "terminal": null,
                    "result_digest": null,
                    "cancellation_reason": "restart",
                    "submission_output_kind": null,
                    "submission_digest": null,
                    "submission_state": null,
                    "current_for_channel": false,
                    "channel_revoked": true
                },
                {
                    "operation_id": "op-ambiguous",
                    "channel_id": "channel-ambiguous",
                    "interaction_id": "interaction-ambiguous",
                    "provider_turn_ref": "turn-ambiguous",
                    "provider_delegation_ref": "delegation-ambiguous",
                    "provider_call_ref": "call-ambiguous",
                    "source_agent_identity": "executor-ambiguous",
                    "canonical_context_revision": "context-ambiguous",
                    "request_digest": "sha256:request-ambiguous",
                    "phase": "execution_terminal",
                    "terminal": "completed",
                    "result_digest": "sha256:result-ambiguous",
                    "cancellation_reason": "channel_close",
                    "submission_output_kind": "success",
                    "submission_digest": "sha256:submission-ambiguous",
                    "submission_state": "submission_ambiguous",
                    "current_for_channel": false,
                    "channel_revoked": true
                }
            ]
        }))
        .expect("valid durable live bridge test image")
    }

    fn operation_id(
        value: u128,
    ) -> meerkat_contracts::wire::supervisor_bridge::SupervisorRotationOperationId {
        meerkat_contracts::wire::supervisor_bridge::SupervisorRotationOperationId::from_uuid(
            uuid::Uuid::from_u128(value),
        )
    }

    fn binding(seed: u8, name: &str, epoch: u64) -> SupervisorBindingReceipt {
        let pubkey = [seed; 32];
        SupervisorBindingReceipt::new(
            name.to_string(),
            meerkat_core::comms::PeerId::from_ed25519_pubkey(&pubkey).as_str(),
            format!("inproc://{name}"),
            crate::comms_drain::encode_supervisor_signing_public_key(pubkey),
            epoch,
        )
    }

    fn rotation(
        operation_id: meerkat_contracts::wire::supervisor_bridge::SupervisorRotationOperationId,
        phase: SupervisorRotationPersistencePhase,
        rejection: Option<SupervisorRotationRejection>,
        previous: SupervisorBindingReceipt,
        next: SupervisorBindingReceipt,
    ) -> SupervisorRotationReceipt {
        SupervisorRotationReceipt::new(operation_id, phase, rejection, previous, next)
    }

    fn snapshot(authority: SupervisorAuthoritySnapshot) -> MachineLifecycleSnapshot {
        MachineLifecycleSnapshot::new(
            RuntimeState::Idle,
            MachineLifecycleBindingFacts::new(None, None, None, None),
            authority,
        )
    }

    fn encode_snapshot(snapshot: &MachineLifecycleSnapshot) -> Vec<u8> {
        MachineLifecycleStoreRecord::from_snapshot(snapshot)
            .encode()
            .expect("encode lifecycle snapshot")
    }

    fn encode_unvalidated_snapshot(snapshot: &MachineLifecycleSnapshot) -> Vec<u8> {
        serde_json::to_vec(&MachineLifecycleSnapshotStoreWire::from(snapshot))
            .expect("serialize deliberately corrupt lifecycle snapshot")
    }

    fn encoded_value(snapshot: &MachineLifecycleSnapshot) -> serde_json::Value {
        serde_json::from_slice(&encode_snapshot(snapshot)).expect("decode encoded snapshot as JSON")
    }

    fn assert_decode_fails(value: serde_json::Value) {
        let bytes = serde_json::to_vec(&value).expect("serialize corrupt lifecycle record");
        assert!(
            decode_machine_lifecycle_store_record(&bytes).is_err(),
            "corrupt lifecycle record must fail closed: {value}"
        );
    }

    #[test]
    fn version_one_record_without_supervisor_authority_migrates_explicitly_to_unbound() {
        let bytes = serde_json::to_vec(&serde_json::json!({
            "record_version": LEGACY_MACHINE_LIFECYCLE_STORE_RECORD_VERSION,
            "runtime_state": RuntimeState::Retired,
            "binding": {
                "agent_runtime_id": "rt:session:legacy-v1",
                "fence_token": 19,
                "runtime_generation": 4,
                "runtime_epoch_id": "epoch-legacy-v1"
            }
        }))
        .expect("serialize legacy v1 lifecycle record");

        let decoded = decode_machine_lifecycle_store_record(&bytes)
            .expect("valid v1 record without the additive field must decode");
        assert_eq!(decoded.runtime_state(), RuntimeState::Retired);
        assert_eq!(
            decoded.supervisor_authority(),
            &SupervisorAuthoritySnapshot::UnboundNoReceipt
        );
    }

    #[test]
    fn current_record_requires_supervisor_authority_and_unregister_progress_presence() {
        assert_decode_fails(serde_json::json!({
            "record_version": MACHINE_LIFECYCLE_STORE_RECORD_VERSION,
            "runtime_state": RuntimeState::Idle,
            "binding": {
                "agent_runtime_id": null,
                "fence_token": null,
                "runtime_generation": null,
                "runtime_epoch_id": null
            },
            "unregister_progress": null
        }));
    }

    /// A stopping unregister's progress keeps the version 5 record shape
    /// exactly: the five progress fields 0.9.4 writes and nothing else. A
    /// requeue's progress also carries its disposition and max age, is
    /// written as version 6 and round-trips. Version 5 cannot carry a
    /// requeue disposition and version 6 must; a higher version is refused
    /// as unsupported, the typed refusal 0.9.4 gives a version 6 record.
    #[test]
    fn requeue_unregister_progress_is_a_version_6_record_and_a_stop_stays_version_5() {
        let progress = MachineUnregisterProgressSnapshot::new(true, true, true, false, false);
        let unbound = || MachineLifecycleBindingFacts::new(None, None, None, None);
        let stopping = MachineLifecycleSnapshot::new_with_unregister_progress(
            RuntimeState::Running,
            unbound(),
            SupervisorAuthoritySnapshot::UnboundNoReceipt,
            Some(progress.clone()),
        );
        let stop_value = encoded_value(&stopping);
        assert_eq!(
            stop_value["record_version"],
            serde_json::json!(MACHINE_LIFECYCLE_STORE_RECORD_VERSION)
        );
        assert_eq!(
            stop_value["unregister_progress"],
            serde_json::json!({
                "runtime_loop_drain_pending": true,
                "comms_drain_exit_pending": true,
                "completion_waiter_drain_pending": true,
                "runtime_loop_forced_abort": false,
                "comms_drain_forced_abort": false
            })
        );

        let requeue = MachineLifecycleSnapshot::new_with_unregister_progress(
            RuntimeState::Running,
            unbound(),
            SupervisorAuthoritySnapshot::UnboundNoReceipt,
            Some(progress.with_requeue_max_age_ms(Some(900_000))),
        );
        let requeue_bytes = encode_snapshot(&requeue);
        let requeue_value: serde_json::Value =
            serde_json::from_slice(&requeue_bytes).expect("requeue record is JSON");
        assert_eq!(
            requeue_value["record_version"],
            serde_json::json!(REQUEUE_MACHINE_LIFECYCLE_STORE_RECORD_VERSION)
        );
        assert_eq!(
            requeue_value["unregister_progress"]["queued_inputs"],
            serde_json::json!({ "disposition": "requeue", "max_age_ms": 900_000 })
        );
        assert_eq!(
            decode_machine_lifecycle_store_record(&requeue_bytes)
                .expect("a version 6 requeue record decodes"),
            requeue
        );
        assert!(matches!(
            classify_machine_lifecycle_record(&requeue_bytes),
            MachineLifecycleObservation::Decoded { .. }
        ));

        let mut version_5_with_requeue = requeue_value.clone();
        version_5_with_requeue["record_version"] =
            serde_json::json!(MACHINE_LIFECYCLE_STORE_RECORD_VERSION);
        assert_decode_fails(version_5_with_requeue);
        let mut version_6_without_requeue = stop_value;
        version_6_without_requeue["record_version"] =
            serde_json::json!(REQUEUE_MACHINE_LIFECYCLE_STORE_RECORD_VERSION);
        assert_decode_fails(version_6_without_requeue);
        let mut future = requeue_value;
        future["record_version"] =
            serde_json::json!(PLACEMENT_WITNESS_MACHINE_LIFECYCLE_STORE_RECORD_VERSION + 1);
        let future_bytes = serde_json::to_vec(&future).expect("serialize future record");
        assert!(matches!(
            classify_machine_lifecycle_record(&future_bytes),
            MachineLifecycleObservation::Unsupported { record_version, .. }
                if record_version
                    == u64::from(PLACEMENT_WITNESS_MACHINE_LIFECYCLE_STORE_RECORD_VERSION + 1)
        ));
    }

    /// A placement witness is a version 7 fact. A snapshot that carries one
    /// is written as version 7 (the version 6 shape plus the witness) and
    /// round-trips, keep-inputs progress included; a snapshot without one
    /// stays version 5. Versions 5 and 6 cannot carry a witness, version 7
    /// must, and its witness must name a complete runtime placement.
    #[test]
    fn a_placement_witness_is_a_version_7_record_and_its_absence_stays_version_5() {
        let unbound = || MachineLifecycleBindingFacts::new(None, None, None, None);
        let witness = MachineLifecycleBindingFacts::new(
            Some("witnessed-runtime".to_string()),
            Some(7),
            Some(2),
            None,
        );
        let clean = MachineLifecycleSnapshot::new(
            RuntimeState::Idle,
            unbound(),
            SupervisorAuthoritySnapshot::UnboundNoReceipt,
        );
        let clean_value = encoded_value(&clean);
        assert_eq!(
            clean_value["record_version"],
            serde_json::json!(MACHINE_LIFECYCLE_STORE_RECORD_VERSION)
        );
        assert!(clean_value.get("placement_witness").is_none());

        let witnessed = clean.clone().with_placement_witness(Some(witness.clone()));
        let witnessed_bytes = encode_snapshot(&witnessed);
        let witnessed_value: serde_json::Value =
            serde_json::from_slice(&witnessed_bytes).expect("witnessed record is JSON");
        assert_eq!(
            witnessed_value["record_version"],
            serde_json::json!(PLACEMENT_WITNESS_MACHINE_LIFECYCLE_STORE_RECORD_VERSION)
        );
        assert_eq!(
            witnessed_value["placement_witness"],
            serde_json::json!({
                "agent_runtime_id": "witnessed-runtime",
                "fence_token": 7,
                "runtime_generation": 2,
                "runtime_epoch_id": null
            })
        );
        assert_eq!(
            decode_machine_lifecycle_store_record(&witnessed_bytes)
                .expect("a version 7 record decodes"),
            witnessed
        );
        let MachineLifecycleObservation::Decoded { record, .. } =
            classify_machine_lifecycle_record(&witnessed_bytes)
        else {
            panic!("a version 7 record is observed decoded");
        };
        assert_eq!(
            record.record_version(),
            PLACEMENT_WITNESS_MACHINE_LIFECYCLE_STORE_RECORD_VERSION
        );
        assert_eq!(record.placement_witness(), Some(&witness));

        let keep_witnessed = MachineLifecycleSnapshot::new_with_unregister_progress(
            RuntimeState::Idle,
            unbound(),
            SupervisorAuthoritySnapshot::UnboundNoReceipt,
            Some(
                MachineUnregisterProgressSnapshot::new(true, true, true, false, false)
                    .with_keeps_recovered_inputs(true),
            ),
        )
        .with_placement_witness(Some(witness));
        let keep_bytes = encode_snapshot(&keep_witnessed);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&keep_bytes)
                .expect("witnessed keep record is JSON")["record_version"],
            serde_json::json!(PLACEMENT_WITNESS_MACHINE_LIFECYCLE_STORE_RECORD_VERSION)
        );
        assert_eq!(
            decode_machine_lifecycle_store_record(&keep_bytes)
                .expect("a version 7 keep record decodes"),
            keep_witnessed
        );

        let refused = |value: serde_json::Value| {
            let bytes = serde_json::to_vec(&value).expect("serialize refused record");
            assert!(
                matches!(
                    classify_machine_lifecycle_record(&bytes),
                    MachineLifecycleObservation::Malformed { .. }
                ),
                "a refused record is observed malformed: {value}"
            );
            assert_decode_fails(value);
        };
        for older in [
            MACHINE_LIFECYCLE_STORE_RECORD_VERSION,
            REQUEUE_MACHINE_LIFECYCLE_STORE_RECORD_VERSION,
        ] {
            let mut carries = witnessed_value.clone();
            carries["record_version"] = serde_json::json!(older);
            refused(carries);
        }
        let mut without = clean_value;
        without["record_version"] =
            serde_json::json!(PLACEMENT_WITNESS_MACHINE_LIFECYCLE_STORE_RECORD_VERSION);
        refused(without);
        let mut incomplete = witnessed_value;
        incomplete["placement_witness"]["fence_token"] = serde_json::Value::Null;
        refused(incomplete);
    }

    /// The keep of a materialization rollback is a version 6 fact too: its
    /// progress carries the keep disposition with a zero max age and
    /// round-trips. Version 5 cannot carry it, and a keep with a max age is
    /// refused (it would decode as keeping nothing under version 6).
    #[test]
    fn keep_unregister_progress_is_a_version_6_record() {
        let keep = MachineLifecycleSnapshot::new_with_unregister_progress(
            RuntimeState::Idle,
            MachineLifecycleBindingFacts::new(None, None, None, None),
            SupervisorAuthoritySnapshot::UnboundNoReceipt,
            Some(
                MachineUnregisterProgressSnapshot::new(true, true, true, false, false)
                    .with_keeps_recovered_inputs(true),
            ),
        );
        let keep_bytes = encode_snapshot(&keep);
        let keep_value: serde_json::Value =
            serde_json::from_slice(&keep_bytes).expect("keep record is JSON");
        assert_eq!(
            keep_value["record_version"],
            serde_json::json!(REQUEUE_MACHINE_LIFECYCLE_STORE_RECORD_VERSION)
        );
        assert_eq!(
            keep_value["unregister_progress"]["queued_inputs"],
            serde_json::json!({ "disposition": "keep", "max_age_ms": 0 })
        );
        let decoded =
            decode_machine_lifecycle_store_record(&keep_bytes).expect("a version 6 keep decodes");
        assert_eq!(decoded, keep);
        let progress = decoded
            .unregister_progress()
            .expect("the keep record carries its progress");
        assert!(progress.keeps_recovered_inputs());
        assert_eq!(progress.requeue_max_age_ms(), None);

        let mut version_5_with_keep = keep_value.clone();
        version_5_with_keep["record_version"] =
            serde_json::json!(MACHINE_LIFECYCLE_STORE_RECORD_VERSION);
        assert_decode_fails(version_5_with_keep);
        let mut keep_with_max_age = keep_value;
        keep_with_max_age["unregister_progress"]["queued_inputs"]["max_age_ms"] =
            serde_json::json!(900_000);
        assert_decode_fails(keep_with_max_age);
    }

    #[test]
    fn current_nullable_fields_require_presence_but_accept_explicit_null() {
        let unbound = snapshot(SupervisorAuthoritySnapshot::UnboundNoReceipt);
        let encoded = encoded_value(&unbound);
        assert_eq!(
            decode_machine_lifecycle_store_record(
                &serde_json::to_vec(&encoded).expect("serialize valid current record")
            )
            .expect("explicit-null current binding fields must decode"),
            unbound
        );
        let mut missing_progress = encoded.clone();
        missing_progress
            .as_object_mut()
            .expect("lifecycle record object")
            .remove("unregister_progress");
        assert_decode_fails(missing_progress);

        for field in [
            "agent_runtime_id",
            "fence_token",
            "runtime_generation",
            "runtime_epoch_id",
        ] {
            let mut partial = encoded.clone();
            partial["binding"]
                .as_object_mut()
                .expect("binding object")
                .remove(field);
            assert_decode_fails(partial);
        }
        for field in ["current_run_id", "pre_run_phase"] {
            let mut partial = encoded.clone();
            partial
                .as_object_mut()
                .expect("lifecycle record object")
                .remove(field);
            assert_decode_fails(partial);
        }

        let completed = snapshot(SupervisorAuthoritySnapshot::RotationOperation(rotation(
            operation_id(101),
            SupervisorRotationPersistencePhase::Completed,
            None,
            binding(30, "required-null-previous", 4),
            binding(31, "required-null-next", 5),
        )));
        let mut missing_rejection = encoded_value(&completed);
        assert!(missing_rejection["supervisor_authority"]["rotation"]["rejection"].is_null());
        missing_rejection["supervisor_authority"]["rotation"]
            .as_object_mut()
            .expect("rotation object")
            .remove("rejection");
        assert_decode_fails(missing_rejection);
    }

    #[test]
    fn lossless_observation_preserves_partial_run_pair_and_nullable_lifecycle() {
        let mut value = encoded_value(&snapshot(SupervisorAuthoritySnapshot::UnboundNoReceipt));
        let run_id = RunId::new();
        value["runtime_state"] = serde_json::Value::Null;
        value["current_run_id"] = serde_json::to_value(&run_id).expect("serialize run id");
        value["pre_run_phase"] = serde_json::Value::Null;
        let bytes = serde_json::to_vec(&value).expect("serialize partial lifecycle row");

        let MachineLifecycleObservation::Decoded { record, version } =
            classify_machine_lifecycle_record(&bytes)
        else {
            panic!("explicitly nullable partial runtime tuple must remain decoded");
        };
        assert_eq!(
            record.record_version(),
            MACHINE_LIFECYCLE_STORE_RECORD_VERSION
        );
        assert_eq!(record.runtime_state(), None);
        assert_eq!(record.run().current_run_id(), Some(&run_id));
        assert_eq!(record.run().pre_run_phase(), None);
        assert_eq!(
            version.as_str(),
            format!("sha256:{:x}", Sha256::digest(&bytes))
        );
        assert!(decode_machine_lifecycle_store_record(&bytes).is_err());
    }

    #[test]
    fn lifecycle_observation_distinguishes_unsupported_and_malformed_raw_rows() {
        let unsupported = br#"{"record_version":99,"opaque":"future"}"#;
        assert!(matches!(
            classify_machine_lifecycle_record(unsupported),
            MachineLifecycleObservation::Unsupported {
                record_version: 99,
                ..
            }
        ));

        let malformed = br#"{"record_version":4,"binding":"torn"}"#;
        assert!(matches!(
            classify_machine_lifecycle_record(malformed),
            MachineLifecycleObservation::Malformed {
                record_version: Some(4),
                ..
            }
        ));

        let undecodable = b"not-json";
        assert!(matches!(
            classify_machine_lifecycle_record(undecodable),
            MachineLifecycleObservation::Malformed {
                record_version: None,
                ..
            }
        ));
    }

    #[test]
    fn version_three_unregister_record_migrates_without_run_binding() {
        let expected = snapshot(SupervisorAuthoritySnapshot::UnboundNoReceipt);
        let mut value = encoded_value(&expected);
        value["record_version"] =
            serde_json::json!(UNREGISTER_MACHINE_LIFECYCLE_STORE_RECORD_VERSION);
        value
            .as_object_mut()
            .expect("lifecycle record object")
            .remove("current_run_id");
        value
            .as_object_mut()
            .expect("lifecycle record object")
            .remove("pre_run_phase");
        value
            .as_object_mut()
            .expect("lifecycle record object")
            .remove("live_bridge_recovery");
        let bytes = serde_json::to_vec(&value).expect("serialize v3 row");
        let decoded = decode_machine_lifecycle_store_record(&bytes).expect("decode v3 row");
        assert_eq!(decoded, expected);
        assert_eq!(decoded.run(), &MachineLifecycleRunFacts::default());
    }

    #[test]
    fn completed_unregister_v5_round_trip_preserves_durable_live_bridge_evidence() {
        let live_bridge_recovery = durable_live_bridge_evidence();
        let snapshot = MachineLifecycleSnapshot::new_with_run_unregister_progress_and_live_bridge(
            RuntimeState::Retired,
            MachineLifecycleBindingFacts::default(),
            MachineLifecycleRunFacts::default(),
            SupervisorAuthoritySnapshot::UnboundNoReceipt,
            None,
            live_bridge_recovery.clone(),
        );

        let decoded = decode_machine_lifecycle_store_record(&encode_snapshot(&snapshot))
            .expect("decode completed unregister v5 row");

        assert_eq!(decoded.runtime_state(), RuntimeState::Retired);
        assert_eq!(decoded.binding(), &MachineLifecycleBindingFacts::default());
        assert_eq!(decoded.unregister_progress(), None);
        assert_eq!(decoded.live_bridge_recovery(), &live_bridge_recovery);
    }

    #[test]
    fn version_four_completed_unregister_remains_compatible_with_empty_bridge_image() {
        let expected = snapshot(SupervisorAuthoritySnapshot::UnboundNoReceipt);
        let mut value = encoded_value(&expected);
        value["record_version"] = serde_json::json!(RUN_MACHINE_LIFECYCLE_STORE_RECORD_VERSION);
        value
            .as_object_mut()
            .expect("lifecycle record object")
            .remove("live_bridge_recovery");
        let bytes = serde_json::to_vec(&value).expect("serialize v4 completed unregister row");

        let decoded = decode_machine_lifecycle_store_record(&bytes)
            .expect("decode v4 completed unregister row");

        assert_eq!(decoded, expected);
        assert_eq!(
            decoded.live_bridge_recovery(),
            &crate::live_execution::LiveBridgeRecoveryImage::default()
        );
    }

    #[test]
    fn version_two_supervisor_record_migrates_with_no_unregister_progress() {
        let bytes = serde_json::to_vec(&serde_json::json!({
            "record_version": SUPERVISOR_MACHINE_LIFECYCLE_STORE_RECORD_VERSION,
            "runtime_state": RuntimeState::Retired,
            "binding": {
                "agent_runtime_id": "rt:session:legacy-v2",
                "fence_token": 23,
                "runtime_generation": 5,
                "runtime_epoch_id": "epoch-legacy-v2"
            },
            "supervisor_authority": { "kind": "unbound_no_receipt" }
        }))
        .expect("serialize v2 lifecycle record");

        let decoded = decode_machine_lifecycle_store_record(&bytes)
            .expect("valid v2 supervisor record must migrate");
        assert_eq!(decoded.runtime_state(), RuntimeState::Retired);
        assert_eq!(decoded.unregister_progress(), None);
    }

    #[test]
    fn current_unregister_progress_rejects_forced_disposition_before_feedback() {
        let mut value = encoded_value(&snapshot(SupervisorAuthoritySnapshot::UnboundNoReceipt));
        value["unregister_progress"] = serde_json::json!({
            "runtime_loop_drain_pending": true,
            "comms_drain_exit_pending": false,
            "completion_waiter_drain_pending": true,
            "runtime_loop_forced_abort": true,
            "comms_drain_forced_abort": false
        });
        assert_decode_fails(value);
    }

    #[test]
    fn version_one_migration_rejects_current_authority_fields() {
        assert_decode_fails(serde_json::json!({
            "record_version": LEGACY_MACHINE_LIFECYCLE_STORE_RECORD_VERSION,
            "runtime_state": RuntimeState::Idle,
            "binding": {
                "agent_runtime_id": null,
                "fence_token": null,
                "runtime_generation": null,
                "runtime_epoch_id": null
            },
            "supervisor_authority": { "kind": "unbound_no_receipt" }
        }));
    }

    #[test]
    fn mixed_or_unknown_supervisor_authority_fields_fail_closed() {
        let current = binding(1, "current-supervisor", 7);
        let mut value = encoded_value(&snapshot(SupervisorAuthoritySnapshot::Bound(current)));
        value["supervisor_authority"]["rotation"] = serde_json::json!({});
        assert_decode_fails(value);
    }

    #[test]
    fn completed_rotation_operation_receipt_round_trips_for_cold_observation() {
        let snapshot = snapshot(SupervisorAuthoritySnapshot::RotationOperation(rotation(
            operation_id(1),
            SupervisorRotationPersistencePhase::Completed,
            None,
            binding(1, "previous-supervisor", 7),
            binding(2, "next-supervisor", 8),
        )));

        let encoded = encode_snapshot(&snapshot);
        let decoded = decode_machine_lifecycle_store_record(&encoded)
            .expect("decode completed rotation receipt");

        assert_eq!(decoded, snapshot);
    }

    #[test]
    fn exact_current_completed_adoption_round_trips_but_other_equal_epoch_completion_fails() {
        let current = binding(3, "already-rotated-supervisor", 9);
        let adoption = snapshot(SupervisorAuthoritySnapshot::RotationOperation(rotation(
            operation_id(2),
            SupervisorRotationPersistencePhase::Completed,
            None,
            current.clone(),
            current,
        )));
        assert_eq!(
            decode_machine_lifecycle_store_record(&encode_snapshot(&adoption))
                .expect("exact-current legacy adoption receipt must decode"),
            adoption
        );

        let non_advancing = snapshot(SupervisorAuthoritySnapshot::RotationOperation(rotation(
            operation_id(3),
            SupervisorRotationPersistencePhase::Completed,
            None,
            binding(3, "previous-supervisor", 9),
            binding(4, "different-supervisor", 9),
        )));
        assert!(
            decode_machine_lifecycle_store_record(&encode_unvalidated_snapshot(&non_advancing))
                .is_err()
        );
    }

    #[test]
    fn malformed_rotation_descriptors_epochs_and_operation_ids_fail_closed() {
        let invalid_previous = SupervisorBindingReceipt::new(
            String::new(),
            "not-a-uuid".to_string(),
            "not-an-address".to_string(),
            "not-a-key".to_string(),
            1,
        );
        let invalid_previous_receipt =
            snapshot(SupervisorAuthoritySnapshot::RotationOperation(rotation(
                operation_id(4),
                SupervisorRotationPersistencePhase::Rejected,
                Some(SupervisorRotationRejection::InvalidTarget),
                invalid_previous,
                binding(5, "raw-target", 2),
            )));
        assert!(
            decode_machine_lifecycle_store_record(&encode_unvalidated_snapshot(
                &invalid_previous_receipt,
            ))
            .is_err()
        );

        let invalid_next = SupervisorBindingReceipt::new(
            "invalid-target".to_string(),
            "not-a-uuid".to_string(),
            "not-an-address".to_string(),
            "not-a-key".to_string(),
            2,
        );
        let invalid_completed_target =
            snapshot(SupervisorAuthoritySnapshot::RotationOperation(rotation(
                operation_id(5),
                SupervisorRotationPersistencePhase::Completed,
                None,
                binding(6, "previous-supervisor", 1),
                invalid_next,
            )));
        assert!(
            decode_machine_lifecycle_store_record(&encode_unvalidated_snapshot(
                &invalid_completed_target,
            ))
            .is_err()
        );

        let mut invalid_id = encoded_value(&snapshot(
            SupervisorAuthoritySnapshot::RotationOperation(rotation(
                operation_id(6),
                SupervisorRotationPersistencePhase::PreviousRevokePending,
                None,
                binding(7, "previous-supervisor", 1),
                binding(8, "next-supervisor", 2),
            )),
        ));
        invalid_id["supervisor_authority"]["rotation"]["operation_id"] =
            serde_json::json!("not-a-uuid");
        assert_decode_fails(invalid_id);

        let nil_id = snapshot(SupervisorAuthoritySnapshot::RotationOperation(rotation(
            operation_id(0),
            SupervisorRotationPersistencePhase::PreviousRevokePending,
            None,
            binding(7, "previous-supervisor", 1),
            binding(8, "next-supervisor", 2),
        )));
        assert!(
            decode_machine_lifecycle_store_record(&encode_unvalidated_snapshot(&nil_id)).is_err()
        );

        let non_advancing_pending =
            snapshot(SupervisorAuthoritySnapshot::RotationOperation(rotation(
                operation_id(13),
                SupervisorRotationPersistencePhase::PreviousRevokePending,
                None,
                binding(7, "previous-supervisor", 4),
                binding(8, "next-supervisor", 4),
            )));
        assert!(
            decode_machine_lifecycle_store_record(&encode_unvalidated_snapshot(
                &non_advancing_pending,
            ))
            .is_err()
        );
    }

    #[test]
    fn rejected_invalid_or_unsupported_target_preserves_raw_evidence() {
        for (id, rejection) in [
            (7, SupervisorRotationRejection::InvalidTarget),
            (14, SupervisorRotationRejection::UnsupportedProtocolVersion),
        ] {
            let raw_invalid_target = SupervisorBindingReceipt::new(
                "".to_string(),
                "not-a-peer-id".to_string(),
                "not-an-address".to_string(),
                "not-a-signing-key".to_string(),
                0,
            );
            let snapshot = snapshot(SupervisorAuthoritySnapshot::RotationOperation(rotation(
                operation_id(id),
                SupervisorRotationPersistencePhase::Rejected,
                Some(rejection),
                binding(9, "retained-supervisor", 11),
                raw_invalid_target,
            )));
            assert_eq!(
                decode_machine_lifecycle_store_record(&encode_snapshot(&snapshot))
                    .expect("rejected raw target evidence must remain durable"),
                snapshot
            );
        }
    }

    #[test]
    fn only_raw_target_rejections_are_durable_and_epoch_rejection_must_be_genuine() {
        for (id, rejection) in [
            (102, SupervisorRotationRejection::OperationConflict),
            (103, SupervisorRotationRejection::NotBound),
            (104, SupervisorRotationRejection::SenderMismatch),
        ] {
            let impossible = snapshot(SupervisorAuthoritySnapshot::RotationOperation(rotation(
                operation_id(id),
                SupervisorRotationPersistencePhase::Rejected,
                Some(rejection),
                binding(32, "retained-supervisor", 7),
                binding(33, "requested-supervisor", 8),
            )));
            assert!(
                MachineLifecycleStoreRecord::from_snapshot(&impossible)
                    .encode()
                    .is_err()
            );
            assert!(
                decode_machine_lifecycle_store_record(&encode_unvalidated_snapshot(&impossible))
                    .is_err()
            );
        }

        let advancing = snapshot(SupervisorAuthoritySnapshot::RotationOperation(rotation(
            operation_id(105),
            SupervisorRotationPersistencePhase::Rejected,
            Some(SupervisorRotationRejection::TargetEpochNotAdvanced),
            binding(34, "retained-supervisor", 9),
            binding(35, "advancing-target", 10),
        )));
        assert!(
            MachineLifecycleStoreRecord::from_snapshot(&advancing)
                .encode()
                .is_err()
        );
        assert!(
            decode_machine_lifecycle_store_record(&encode_unvalidated_snapshot(&advancing))
                .is_err()
        );

        let non_advancing = snapshot(SupervisorAuthoritySnapshot::RotationOperation(rotation(
            operation_id(106),
            SupervisorRotationPersistencePhase::Rejected,
            Some(SupervisorRotationRejection::TargetEpochNotAdvanced),
            binding(36, "retained-supervisor", 11),
            binding(37, "non-advancing-target", 11),
        )));
        assert_eq!(
            decode_machine_lifecycle_store_record(&encode_snapshot(&non_advancing))
                .expect("genuine target-epoch rejection must remain durable"),
            non_advancing
        );
    }

    #[test]
    fn malformed_current_authority_variants_fail_closed() {
        let malformed = SupervisorBindingReceipt::new(
            String::new(),
            "not-a-peer-id".to_string(),
            "not-an-address".to_string(),
            "not-a-signing-key".to_string(),
            1,
        );
        let bound = snapshot(SupervisorAuthoritySnapshot::Bound(malformed.clone()));
        assert!(
            decode_machine_lifecycle_store_record(&encode_unvalidated_snapshot(&bound)).is_err()
        );

        let pending = snapshot(SupervisorAuthoritySnapshot::RevocationPending(
            SupervisorRevocationPendingReceipt::new(
                malformed.name().to_owned(),
                malformed.peer_id().to_owned(),
                malformed.address().to_owned(),
                malformed.signing_public_key().to_owned(),
                malformed.epoch(),
            ),
        ));
        assert!(
            decode_machine_lifecycle_store_record(&encode_unvalidated_snapshot(&pending)).is_err()
        );

        let revoked = snapshot(SupervisorAuthoritySnapshot::RevokedReceipt(
            RevokedSupervisorReceipt::new(
                malformed.peer_id().to_owned(),
                malformed.signing_public_key().to_owned(),
                malformed.epoch(),
            ),
        ));
        assert!(
            decode_machine_lifecycle_store_record(&encode_unvalidated_snapshot(&revoked)).is_err()
        );
    }

    #[test]
    fn partial_and_nonterminal_history_records_fail_closed() {
        let receipt = rotation(
            operation_id(8),
            SupervisorRotationPersistencePhase::Completed,
            None,
            binding(10, "history-previous", 1),
            binding(11, "history-next", 2),
        );
        let history = std::collections::BTreeMap::from([(receipt.operation_id(), receipt)]);
        let snapshot = snapshot(SupervisorAuthoritySnapshot::WithRotationHistory {
            current: Box::new(SupervisorAuthoritySnapshot::Bound(binding(
                12,
                "current-supervisor",
                3,
            ))),
            terminal_receipts: history,
        });

        let mut partial = encoded_value(&snapshot);
        partial["supervisor_authority"]["terminal_receipts"][0]
            .as_object_mut()
            .expect("history receipt object")
            .remove("next");
        assert_decode_fails(partial);

        let mut nonterminal = encoded_value(&snapshot);
        nonterminal["supervisor_authority"]["terminal_receipts"][0]["phase"] =
            serde_json::json!("next_publish_pending");
        assert_decode_fails(nonterminal);
    }

    #[test]
    fn duplicate_nested_and_active_history_conflicts_fail_closed() {
        let history_receipt = rotation(
            operation_id(9),
            SupervisorRotationPersistencePhase::Completed,
            None,
            binding(13, "history-previous", 1),
            binding(14, "history-next", 2),
        );
        let history = std::collections::BTreeMap::from([(
            history_receipt.operation_id(),
            history_receipt.clone(),
        )]);
        let wrapper = snapshot(SupervisorAuthoritySnapshot::WithRotationHistory {
            current: Box::new(SupervisorAuthoritySnapshot::Bound(binding(
                15,
                "current-supervisor",
                3,
            ))),
            terminal_receipts: history,
        });

        let mut duplicate = encoded_value(&wrapper);
        let receipt = duplicate["supervisor_authority"]["terminal_receipts"][0].clone();
        duplicate["supervisor_authority"]["terminal_receipts"]
            .as_array_mut()
            .expect("history receipt array")
            .push(receipt);
        assert_decode_fails(duplicate);

        let mut nested = encoded_value(&wrapper);
        let nested_current = nested["supervisor_authority"].clone();
        nested["supervisor_authority"]["current"] = nested_current;
        assert_decode_fails(nested);

        let active_conflict = snapshot(SupervisorAuthoritySnapshot::WithRotationHistory {
            current: Box::new(SupervisorAuthoritySnapshot::RotationOperation(
                history_receipt.clone(),
            )),
            terminal_receipts: std::collections::BTreeMap::from([(
                history_receipt.operation_id(),
                history_receipt,
            )]),
        });
        assert!(
            MachineLifecycleStoreRecord::from_snapshot(&active_conflict)
                .encode()
                .is_err()
        );

        let empty_history = snapshot(SupervisorAuthoritySnapshot::WithRotationHistory {
            current: Box::new(SupervisorAuthoritySnapshot::Bound(binding(
                20,
                "current-supervisor",
                4,
            ))),
            terminal_receipts: std::collections::BTreeMap::new(),
        });
        assert!(
            MachineLifecycleStoreRecord::from_snapshot(&empty_history)
                .encode()
                .is_err()
        );
        assert!(
            decode_machine_lifecycle_store_record(&encode_unvalidated_snapshot(&empty_history))
                .is_err()
        );

        let mismatched_key = snapshot(SupervisorAuthoritySnapshot::WithRotationHistory {
            current: Box::new(SupervisorAuthoritySnapshot::Bound(binding(
                21,
                "current-supervisor",
                4,
            ))),
            terminal_receipts: std::collections::BTreeMap::from([(
                operation_id(99),
                rotation(
                    operation_id(98),
                    SupervisorRotationPersistencePhase::Completed,
                    None,
                    binding(22, "history-previous", 2),
                    binding(23, "history-next", 3),
                ),
            )]),
        });
        assert!(
            MachineLifecycleStoreRecord::from_snapshot(&mismatched_key)
                .encode()
                .is_err()
        );
    }

    #[test]
    fn history_current_epoch_and_same_epoch_identity_must_cohere() {
        let previous = binding(38, "history-previous", 12);
        let next = binding(39, "history-next", 13);
        let completed = rotation(
            operation_id(107),
            SupervisorRotationPersistencePhase::Completed,
            None,
            previous.clone(),
            next.clone(),
        );
        let history =
            std::collections::BTreeMap::from([(completed.operation_id(), completed.clone())]);

        let stale_current = snapshot(SupervisorAuthoritySnapshot::WithRotationHistory {
            current: Box::new(SupervisorAuthoritySnapshot::Bound(binding(
                38,
                "refreshed-history-previous",
                12,
            ))),
            terminal_receipts: history.clone(),
        });
        assert!(
            MachineLifecycleStoreRecord::from_snapshot(&stale_current)
                .encode()
                .is_err()
        );
        assert!(
            decode_machine_lifecycle_store_record(&encode_unvalidated_snapshot(&stale_current))
                .is_err()
        );

        let conflicting_current = snapshot(SupervisorAuthoritySnapshot::WithRotationHistory {
            current: Box::new(SupervisorAuthoritySnapshot::Bound(binding(
                40,
                "conflicting-current",
                13,
            ))),
            terminal_receipts: history.clone(),
        });
        assert!(
            MachineLifecycleStoreRecord::from_snapshot(&conflicting_current)
                .encode()
                .is_err()
        );
        assert!(
            decode_machine_lifecycle_store_record(&encode_unvalidated_snapshot(
                &conflicting_current,
            ))
            .is_err()
        );

        let route_refreshed_current = snapshot(SupervisorAuthoritySnapshot::WithRotationHistory {
            current: Box::new(SupervisorAuthoritySnapshot::Bound(binding(
                39,
                "route-refreshed-history-next",
                13,
            ))),
            terminal_receipts: history,
        });
        assert_eq!(
            decode_machine_lifecycle_store_record(&encode_snapshot(&route_refreshed_current))
                .expect("same identity may refresh route metadata within one epoch"),
            route_refreshed_current
        );
    }

    #[test]
    fn terminal_history_survives_later_rotation_and_recovery() {
        let first = rotation(
            operation_id(10),
            SupervisorRotationPersistencePhase::Completed,
            None,
            binding(16, "first-supervisor", 1),
            binding(17, "second-supervisor", 2),
        );
        let rejected = rotation(
            operation_id(11),
            SupervisorRotationPersistencePhase::Rejected,
            Some(SupervisorRotationRejection::TargetEpochNotAdvanced),
            binding(17, "second-supervisor", 2),
            binding(18, "rejected-supervisor", 2),
        );
        let later = rotation(
            operation_id(12),
            SupervisorRotationPersistencePhase::Completed,
            None,
            binding(17, "second-supervisor", 2),
            binding(19, "current-supervisor", 3),
        );
        let snapshot = snapshot(SupervisorAuthoritySnapshot::WithRotationHistory {
            current: Box::new(SupervisorAuthoritySnapshot::RotationOperation(later)),
            terminal_receipts: std::collections::BTreeMap::from([
                (first.operation_id(), first),
                (rejected.operation_id(), rejected),
            ]),
        });

        let decoded = decode_machine_lifecycle_store_record(&encode_snapshot(&snapshot))
            .expect("later rotation and old terminal history must recover together");
        assert_eq!(decoded, snapshot);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod committed_whole_blob_metadata_tests {
    use super::*;

    /// A committed WholeBlob body whose envelope and metadata are current but
    /// whose transcript rows the full decoder refuses.
    fn body_with_undecodable_rows() -> (meerkat_core::Session, Vec<u8>) {
        let mut session = meerkat_core::Session::new();
        session
            .set_lifecycle_terminal(meerkat_core::SessionLifecycleTerminal::Active)
            .unwrap();
        let mut document = serde_json::to_value(&session).unwrap();
        document["messages"] = serde_json::json!([{ "role": "not-a-role", "rows": 7 }]);
        let bytes = serde_json::to_vec(&document).unwrap();
        (session, bytes)
    }

    fn authority_for(
        session_id: &meerkat_core::types::SessionId,
        bytes: &[u8],
    ) -> WholeBlobStoreAuthority {
        let token = meerkat_core::Session::decode_whole_blob_metadata_document(bytes)
            .unwrap()
            .row_sha256_token()
            .to_string();
        WholeBlobStoreAuthority::issued(session_id.clone(), 1, token).unwrap()
    }

    #[test]
    fn metadata_read_never_decodes_transcript_rows() {
        let (session, bytes) = body_with_undecodable_rows();
        assert!(
            meerkat_core::Session::decode_whole_blob_document(&bytes).is_err(),
            "fixture rows must be refused by the full decoder"
        );
        let metadata = CommittedWholeBlobMetadata::from_committed_bytes(
            &bytes,
            authority_for(session.id(), &bytes),
        )
        .expect("metadata-only read skips the transcript rows");
        assert_eq!(metadata.document().session_id(), session.id());
        let view = metadata.into_document().try_into_view().unwrap();
        assert_eq!(
            view.lifecycle_terminal,
            Some(meerkat_core::SessionLifecycleTerminal::Active)
        );
    }

    #[test]
    fn metadata_read_still_verifies_digest_and_identity() {
        let (session, bytes) = body_with_undecodable_rows();
        let (other, other_bytes) = body_with_undecodable_rows();
        let foreign_digest = WholeBlobStoreAuthority::issued(
            session.id().clone(),
            1,
            authority_for(other.id(), &other_bytes)
                .blob_sha256()
                .to_string(),
        )
        .unwrap();
        assert!(matches!(
            CommittedWholeBlobMetadata::from_committed_bytes(&bytes, foreign_digest),
            Err(RuntimeStoreError::SessionPersistenceAuthorityConflict { .. })
        ));
        let foreign_session = WholeBlobStoreAuthority::issued(
            other.id().clone(),
            1,
            authority_for(session.id(), &bytes)
                .blob_sha256()
                .to_string(),
        )
        .unwrap();
        assert!(matches!(
            CommittedWholeBlobMetadata::from_committed_bytes(&bytes, foreign_session),
            Err(RuntimeStoreError::SessionPersistenceAuthorityConflict { .. })
        ));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod committing_whole_blob_session_tests {
    use super::*;
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;

    fn session_with_user(content: &str) -> meerkat_core::Session {
        let mut session = meerkat_core::Session::new();
        session.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text(content.to_string()),
        ));
        session
    }

    fn request(session: &Arc<meerkat_core::Session>) -> PreparedRuntimeSessionCommit {
        PreparedRuntimeSessionCommit::snapshot_only(
            BoundSessionCommit::sealed(Arc::clone(session)).unwrap(),
        )
    }

    #[tokio::test]
    async fn committing_session_binds_to_its_own_commit_without_a_decode() {
        let store = InMemoryRuntimeStore::new();
        let session = Arc::new(session_with_user("first"));
        let runtime_id = LogicalRuntimeId::for_session(session.id());
        let request = request(&session);
        let committing = request
            .committing_whole_blob_session()
            .expect("a sealed typed WholeBlob boundary carries its session");
        assert_eq!(committing.session_id(), session.id());

        let result = RuntimeStore::commit_prepared_session_boundary(&store, &runtime_id, request)
            .await
            .unwrap();
        let decodes_before = meerkat_core::whole_blob_decodes_of_session(session.id());
        let bound = committing
            .bind_committed(&result)
            .expect("the store committed exactly this carrier's bytes");
        let authority = RuntimeStore::load_whole_blob_store_authority(&store, &runtime_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(bound.authority(), &authority);
        assert!(Arc::ptr_eq(&bound.session_arc(), &session));

        let reused =
            reuse_or_load_committed_whole_blob_snapshot(&store, &runtime_id, Some(bound.clone()))
                .await
                .unwrap()
                .unwrap();
        assert!(
            Arc::ptr_eq(&reused.session_arc(), &session),
            "an unchanged head reuses the committing session"
        );
        assert_eq!(
            meerkat_core::whole_blob_decodes_of_session(session.id()),
            decodes_before,
            "binding and reusing the committing session decode nothing"
        );

        // A newer commit advances the head: the stale binding must not be
        // served, and the guard falls back to the authoritative read.
        let mut successor = (*session).clone();
        successor.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("second".to_string()),
        ));
        let successor = Arc::new(successor);
        RuntimeStore::commit_prepared_session_boundary(
            &store,
            &runtime_id,
            self::request(&successor),
        )
        .await
        .unwrap();
        let current = reuse_or_load_committed_whole_blob_snapshot(&store, &runtime_id, Some(bound))
            .await
            .unwrap()
            .unwrap();
        assert!(!Arc::ptr_eq(&current.session_arc(), &session));
        assert_eq!(current.session().messages().len(), 2);
    }

    #[tokio::test]
    async fn committing_session_refuses_a_result_it_did_not_produce() {
        let store = InMemoryRuntimeStore::new();
        let session = Arc::new(session_with_user("mine"));
        let runtime_id = LogicalRuntimeId::for_session(session.id());
        let request = request(&session);
        let committing = request.committing_whole_blob_session().unwrap();

        let other = Arc::new(session_with_user("other"));
        let other_runtime = LogicalRuntimeId::for_session(other.id());
        let other_result = RuntimeStore::commit_prepared_session_boundary(
            &store,
            &other_runtime,
            self::request(&other),
        )
        .await
        .unwrap();
        assert!(
            committing.bind_committed(&other_result).is_none(),
            "another session's authority never binds"
        );

        let result = RuntimeStore::commit_prepared_session_boundary(&store, &runtime_id, request)
            .await
            .unwrap();
        assert!(committing.bind_committed(&result).is_some());

        // Byte-identical carrier the store never consumed: nothing was
        // materialized, and binding does not encode to find out.
        let unconsumed = self::request(&session)
            .committing_whole_blob_session()
            .unwrap();
        assert!(
            unconsumed.bind_committed(&result).is_none(),
            "binding never materializes a carrier the store did not consume"
        );

        // Same session, different bytes: the digest guard refuses.
        let divergent = Arc::new({
            let mut divergent = (*session).clone();
            divergent.push(meerkat_core::types::Message::User(
                meerkat_core::types::UserMessage::text("divergent".to_string()),
            ));
            divergent
        });
        let divergent_request = self::request(&divergent);
        let divergent_committing = divergent_request.committing_whole_blob_session().unwrap();
        let _ = divergent_request
            .session()
            .unwrap()
            .whole_blob_artifact()
            .unwrap();
        assert!(
            divergent_committing.bind_committed(&result).is_none(),
            "a carrier whose bytes differ from the committed row never binds"
        );

        assert!(
            PreparedRuntimeSessionCommit::snapshot_only(BoundSessionCommit::untyped(
                serde_json::to_vec(session.as_ref()).unwrap()
            ))
            .committing_whole_blob_session()
            .is_none(),
            "untyped compatibility bytes carry no typed session"
        );
    }
}

#[cfg(test)]
mod recovery_disposition_pairing_tests {
    use std::collections::BTreeSet;

    use super::recovery_class_realizes_disposition;
    use crate::meerkat_machine::dsl as mm_dsl;

    /// The store admits exactly the (class, disposition) commit pairs the
    /// generated authorization arms emit, ordinary and operator: a pair the
    /// machine authorizes is never refused at the seal, and the seal admits
    /// nothing the machine never authorizes.
    #[test]
    fn store_pairing_matches_the_generated_commit_arms() {
        use mm_dsl::{
            DurableRecoveryInputEvidence as Evidence,
            DurableRecoveryObservedLifecycle as Lifecycle, DurableRecoveryPriorCommit as Prior,
            DurableTailRecoveryClass as Class, DurableTailRecoveryDisposition as Disposition,
        };
        let classes = [
            Class::CompletedCandidate,
            Class::InterruptedRepairableCandidate,
            Class::Ambiguous,
            Class::ContinuableCandidate,
        ];
        let mut emitted = BTreeSet::new();
        for class in classes {
            for lifecycle in [Lifecycle::MissingRow, Lifecycle::Idle, Lifecycle::Retired] {
                for prior in [Prior::NoPriorCommit, Prior::PrecedesCandidate] {
                    for evidence in [Evidence::AllBoundOrInert, Evidence::UnboundContentInput] {
                        for operator in [false, true] {
                            let mut authority =
                                mm_dsl::MeerkatMachineAuthority::recover_from_state(
                                    mm_dsl::MeerkatMachineState {
                                        lifecycle_phase: mm_dsl::MeerkatPhase::Idle,
                                        session_id: Some(mm_dsl::SessionId(
                                            "session-pairing".to_string(),
                                        )),
                                        ..Default::default()
                                    },
                                )
                                .expect("an idle quiescent state must be recoverable");
                            let session_id = mm_dsl::SessionId("session-pairing".to_string());
                            let candidate_id = "candidate-pairing".to_string();
                            let candidate_run_id = mm_dsl::RunId("run-pairing".to_string());
                            let input = if operator {
                                mm_dsl::MeerkatMachineInput::AuthorizeOperatorDurableTailRepair {
                                    session_id,
                                    candidate_id,
                                    candidate_run_id,
                                    class,
                                    observed_lifecycle: lifecycle,
                                    observed_current_run: mm_dsl::DurableRecoveryObservedRun::NoRun,
                                    last_committed_sequence: 0,
                                    prior_commit: prior,
                                    input_evidence: evidence,
                                    plan_token: "review".into(),
                                    reviewed_plan_token: Some("review".into()),
                                }
                            } else {
                                mm_dsl::MeerkatMachineInput::AuthorizeDurableTailRecovery {
                                    session_id,
                                    candidate_id,
                                    candidate_run_id,
                                    class,
                                    observed_lifecycle: lifecycle,
                                    observed_current_run: mm_dsl::DurableRecoveryObservedRun::NoRun,
                                    last_committed_sequence: 0,
                                    prior_commit: prior,
                                    input_evidence: evidence,
                                    ownership: mm_dsl::DurableRecoveryOwnership::NotProven,
                                }
                            };
                            let transition =
                                mm_dsl::MeerkatMachineMutator::apply(&mut authority, input)
                                    .expect("recovery authorization is total over its phases");
                            for effect in transition.into_effects() {
                                if let mm_dsl::MeerkatMachineEffect::DurableTailRecoveryCommitAuthorized {
                                    disposition,
                                    ..
                                } = effect
                                {
                                    emitted.insert((class, disposition));
                                }
                            }
                        }
                    }
                }
            }
        }
        for (class, disposition) in &emitted {
            assert!(
                recovery_class_realizes_disposition(*class, *disposition),
                "the machine authorizes {class:?} with {disposition:?}, so the seal must admit it"
            );
        }
        let dispositions = [
            Disposition::RefuseRecovery,
            Disposition::CommitCompleted,
            Disposition::RepairAndCommitInterrupted,
            Disposition::CommitCompletedRetainInputs,
            Disposition::HoldIntact,
            Disposition::ContinueRun,
            Disposition::OperatorRepairAndCommitInterrupted,
        ];
        for class in classes {
            for disposition in dispositions {
                if recovery_class_realizes_disposition(class, disposition) {
                    assert!(
                        emitted.contains(&(class, disposition)),
                        "the seal admits {class:?} with {disposition:?}, which no arm authorizes"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tool_grant_store_tests {
    use super::*;

    fn rows(read: Vec<(u64, Vec<u8>)>) -> Vec<(u64, String)> {
        read.into_iter()
            .map(|(sequence, row)| (sequence, String::from_utf8(row).unwrap()))
            .collect()
    }

    fn expected(rows: &[(u64, &str)]) -> Vec<(u64, String)> {
        rows.iter()
            .map(|(sequence, row)| (*sequence, (*row).to_string()))
            .collect()
    }

    /// The scoped tool grant rows every store keeps: an insert iff absent
    /// that carries its audit rows, a CAS on the full row (and its subject)
    /// that writes nothing when it misses, a listing by subject, and an
    /// append-only audit log numbered from 0 per subject, read with a cursor
    /// and a limit. Run on a fresh store.
    pub(crate) async fn tool_grant_rows_conform(store: &dyn RuntimeStore) {
        assert_eq!(store.load_tool_grant("g1").await.unwrap(), None);
        assert!(store.list_tool_grants("s:a").await.unwrap().is_empty());
        assert!(
            store
                .read_tool_grant_audit("s:a", None, 10)
                .await
                .unwrap()
                .is_empty()
        );

        assert!(
            store
                .put_tool_grant_if_absent("g1", "s:a", b"one", &[b"granted-1".to_vec()])
                .await
                .unwrap()
        );
        assert!(
            !store
                .put_tool_grant_if_absent("g1", "s:a", b"other", &[b"granted-again".to_vec()])
                .await
                .unwrap(),
            "a grant id is inserted once, and a refused insert appends nothing"
        );
        assert!(
            store
                .put_tool_grant_if_absent("g2", "s:a", b"two", &[b"granted-2".to_vec()])
                .await
                .unwrap()
        );
        assert!(
            store
                .put_tool_grant_if_absent("g3", "s:b", b"three", &[])
                .await
                .unwrap()
        );
        assert_eq!(
            store.load_tool_grant("g1").await.unwrap(),
            Some(b"one".to_vec())
        );
        assert_eq!(
            store.list_tool_grants("s:a").await.unwrap(),
            vec![
                ("g1".to_string(), b"one".to_vec()),
                ("g2".to_string(), b"two".to_vec()),
            ]
        );
        assert_eq!(
            store.list_tool_grants("s:b").await.unwrap(),
            vec![("g3".to_string(), b"three".to_vec())]
        );

        // A CAS against a stale row or another subject writes nothing, its
        // audit rows included.
        assert!(
            !store
                .compare_and_put_tool_grant("g1", "s:a", b"stale", b"next", &[b"x".to_vec()])
                .await
                .unwrap()
        );
        assert!(
            !store
                .compare_and_put_tool_grant("g1", "s:b", b"one", b"next", &[b"x".to_vec()])
                .await
                .unwrap()
        );
        assert!(
            store
                .compare_and_put_tool_grant("g1", "s:a", b"one", b"next", &[b"expired-1".to_vec()])
                .await
                .unwrap()
        );
        assert_eq!(
            store.load_tool_grant("g1").await.unwrap(),
            Some(b"next".to_vec())
        );

        store
            .append_tool_grant_audit("s:a", &[b"refused-1".to_vec(), b"refused-2".to_vec()])
            .await
            .unwrap();
        store.append_tool_grant_audit("s:a", &[]).await.unwrap();
        assert_eq!(
            rows(store.read_tool_grant_audit("s:a", None, 10).await.unwrap()),
            expected(&[
                (0, "granted-1"),
                (1, "granted-2"),
                (2, "expired-1"),
                (3, "refused-1"),
                (4, "refused-2"),
            ])
        );
        assert_eq!(
            rows(
                store
                    .read_tool_grant_audit("s:a", Some(1), 2)
                    .await
                    .unwrap()
            ),
            expected(&[(2, "expired-1"), (3, "refused-1")])
        );
        assert!(
            store
                .read_tool_grant_audit("s:a", Some(4), 10)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .read_tool_grant_audit("s:b", None, 10)
                .await
                .unwrap()
                .is_empty(),
            "an insert without audit rows appends none"
        );
    }

    #[tokio::test]
    async fn the_in_memory_store_keeps_tool_grant_rows_like_the_sqlite_store() {
        tool_grant_rows_conform(&InMemoryRuntimeStore::new()).await;
    }

    /// The SQLite rows live in their own schema domain, which the first
    /// grant write provisions: opening the store and reading grants
    /// provision nothing. The rows outlive a reopen.
    #[cfg(feature = "sqlite-store")]
    #[tokio::test]
    async fn tool_grant_domain_is_provisioned_by_the_first_write() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("runtime.sqlite3");
        let ledger_version = |domain: &str| {
            let conn = rusqlite::Connection::open(&path).unwrap();
            meerkat_sqlite::domain_version(&conn, domain).unwrap()
        };
        let store = SqliteRuntimeStore::new(path.clone()).unwrap();
        assert_eq!(store.load_tool_grant("g1").await.unwrap(), None);
        assert!(store.list_tool_grants("s:a").await.unwrap().is_empty());
        assert!(
            store
                .read_tool_grant_audit("s:a", None, 10)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            ledger_version("runtime-tool-grants"),
            None,
            "opening and reading provision nothing"
        );

        tool_grant_rows_conform(&store).await;
        assert_eq!(
            ledger_version("runtime-tool-grants"),
            Some(1),
            "the first grant write provisioned the domain"
        );
        drop(store);

        let reopened = SqliteRuntimeStore::new(path.clone()).unwrap();
        assert_eq!(
            reopened.load_tool_grant("g1").await.unwrap(),
            Some(b"next".to_vec())
        );
        reopened
            .append_tool_grant_audit("s:a", &[b"after-reopen".to_vec()])
            .await
            .unwrap();
        assert_eq!(
            reopened
                .read_tool_grant_audit("s:a", Some(4), 10)
                .await
                .unwrap(),
            vec![(5, b"after-reopen".to_vec())]
        );
    }

    /// A file whose grant domain was provisioned still opens through the
    /// runtime store's own domain alone, as a binary that does not know the
    /// grant domain opens it: the runtime store's domain is unchanged, and
    /// the grant rows stay for a binary that knows them.
    #[cfg(feature = "sqlite-store")]
    #[tokio::test]
    async fn a_binary_without_the_domain_still_opens_the_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("runtime.sqlite3");
        let runtime_store_version = {
            let store = SqliteRuntimeStore::new(path.clone()).unwrap();
            let conn = rusqlite::Connection::open(&path).unwrap();
            let version = meerkat_sqlite::domain_version(&conn, "runtime-store").unwrap();
            store
                .put_tool_grant_if_absent("g1", "s:a", b"one", &[b"granted".to_vec()])
                .await
                .unwrap();
            version
        };
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            assert_eq!(
                meerkat_sqlite::domain_version(&conn, "runtime-tool-grants").unwrap(),
                Some(1)
            );
            assert_eq!(
                meerkat_sqlite::domain_version(&conn, "runtime-store").unwrap(),
                runtime_store_version,
                "grant use leaves the runtime store's domain alone"
            );
        }

        // What a binary without the grant domain does at open: preflight and
        // migrate the runtime store's own domain, nothing else.
        let mut conn = meerkat_sqlite::open_with(
            &path,
            meerkat_sqlite::ConnectionProfile::PRIMARY,
            meerkat_sqlite::OpenOptions {
                schema_preflight: &[&sqlite::RUNTIME_STORE_DOMAIN],
                ..meerkat_sqlite::OpenOptions::default()
            },
        )
        .unwrap();
        meerkat_sqlite::apply_domain_migrations(&mut conn, &sqlite::RUNTIME_STORE_DOMAIN).unwrap();
        drop(conn);

        let reopened = SqliteRuntimeStore::new(path).unwrap();
        assert_eq!(
            reopened.load_tool_grant("g1").await.unwrap(),
            Some(b"one".to_vec())
        );
    }
}

#[cfg(test)]
mod recovery_delete_guard_tests {
    //! The store's own rule for a recovery delete, on each backend: only an
    //! unfinished row of ephemeral durability is deleted. A durable, derived
    //! or unset-durability row and a terminal row are kept, with a typed
    //! refusal and nothing written, so an input's idempotency key keeps
    //! answering for an input that was ever admitted.
    #![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

    use super::*;
    use crate::input::InputDurability;
    use crate::input_state::{InputLifecycleState, InputTerminalOutcome};

    fn row(durability: Option<InputDurability>, terminal: bool) -> StoredInputState {
        let mut stored = StoredInputState::new_accepted(InputId::new());
        stored.state.durability = durability;
        if terminal {
            stored.seed.phase = InputLifecycleState::Consumed;
            stored.seed.terminal_outcome = Some(InputTerminalOutcome::Consumed);
            stored.seed.recovery_lane = None;
        }
        stored
    }

    /// The predecessor digest of a row as the store holds it.
    async fn digest_of(
        store: &dyn RuntimeStore,
        runtime_id: &LogicalRuntimeId,
        input_id: &InputId,
    ) -> String {
        let stored = store
            .load_input_state(runtime_id, input_id)
            .await
            .expect("load the row")
            .expect("the row is stored");
        let bytes = serde_json::to_vec(&stored).expect("encode the row");
        format!("sha256:{:x}", Sha256::digest(&bytes))
    }

    async fn delete(
        store: &dyn RuntimeStore,
        runtime_id: &LogicalRuntimeId,
        input_ids: &[&InputId],
    ) -> Result<InputStateBatchCasOutcome, RuntimeStoreError> {
        let revision = store
            .load_input_states_with_versions(runtime_id)
            .await
            .expect("the recovery snapshot")
            .input_set_revision();
        let mut mutations = Vec::new();
        for input_id in input_ids {
            let digest = digest_of(store, runtime_id, input_id).await;
            mutations.push(
                RecoveryInputStateMutation::delete((*input_id).clone(), digest)
                    .expect("a recovery delete"),
            );
        }
        store
            .compare_and_swap_recovery_input_states_atomically(runtime_id, revision, &mutations)
            .await
    }

    async fn stored(
        store: &dyn RuntimeStore,
        runtime_id: &LogicalRuntimeId,
        input_id: &InputId,
    ) -> bool {
        store
            .load_input_state(runtime_id, input_id)
            .await
            .expect("load the row")
            .is_some()
    }

    async fn the_recovery_delete_removes_only_unfinished_ephemeral_rows(
        store: &dyn RuntimeStore,
        backend: &str,
    ) {
        let runtime_id = LogicalRuntimeId::new(format!("recovery-delete-guard-{backend}"));
        let durable = row(Some(InputDurability::Durable), false);
        let derived = row(Some(InputDurability::Derived), false);
        let unset = row(None, false);
        let terminal_ephemeral = row(Some(InputDurability::Ephemeral), true);
        let terminal_durable = row(Some(InputDurability::Durable), true);
        let ephemeral = row(Some(InputDurability::Ephemeral), false);
        let ephemeral_beside_a_kept_row = row(Some(InputDurability::Ephemeral), false);
        let records = [
            &durable,
            &derived,
            &unset,
            &terminal_ephemeral,
            &terminal_durable,
            &ephemeral,
            &ephemeral_beside_a_kept_row,
        ]
        .map(|stored| {
            InputStatePersistenceRecord::from_machine_snapshot(stored.clone())
                .expect("a persistable row")
        });
        store
            .persist_input_states_atomically(&runtime_id, &records)
            .await
            .expect("persist the rows");

        for (kept, refusal, what) in [
            (
                &durable,
                RecoveryInputDeleteRefusal::NotEphemeral,
                "a durable unfinished row",
            ),
            (
                &derived,
                RecoveryInputDeleteRefusal::NotEphemeral,
                "a derived unfinished row",
            ),
            (
                &unset,
                RecoveryInputDeleteRefusal::NotEphemeral,
                "an unfinished row of unset durability",
            ),
            (
                &terminal_ephemeral,
                RecoveryInputDeleteRefusal::TerminalRow,
                "a terminal ephemeral row",
            ),
            (
                &terminal_durable,
                RecoveryInputDeleteRefusal::TerminalRow,
                "a terminal durable row",
            ),
        ] {
            let input_id = &kept.state.input_id;
            let answer = delete(store, &runtime_id, &[input_id]).await;
            assert!(
                matches!(
                    &answer,
                    Err(RuntimeStoreError::RecoveryInputDeleteRefused {
                        runtime_id: named_runtime,
                        input_id: named_input,
                        refusal: named_refusal,
                    }) if named_runtime == &runtime_id.to_string()
                        && named_input == &input_id.to_string()
                        && *named_refusal == refusal
                ),
                "{backend}: the delete of {what} is refused as {refusal:?}, got {answer:?}"
            );
            assert!(
                stored(store, &runtime_id, input_id).await,
                "{backend}: {what} is still stored after its refused delete"
            );
        }

        // A mutation set that names a kept row writes nothing: the deletable
        // row beside it stays.
        let beside = &ephemeral_beside_a_kept_row.state.input_id;
        let answer = delete(store, &runtime_id, &[beside, &durable.state.input_id]).await;
        assert!(
            matches!(
                &answer,
                Err(RuntimeStoreError::RecoveryInputDeleteRefused { .. })
            ),
            "{backend}: a set that names a kept row is refused, got {answer:?}"
        );
        assert!(
            stored(store, &runtime_id, beside).await
                && stored(store, &runtime_id, &durable.state.input_id).await,
            "{backend}: nothing of a refused set is deleted"
        );

        // Unfinished ephemeral work is deleted, as before.
        let input_id = &ephemeral.state.input_id;
        let answer = delete(store, &runtime_id, &[input_id]).await;
        assert!(
            matches!(&answer, Ok(InputStateBatchCasOutcome::Swapped)),
            "{backend}: the delete of an unfinished ephemeral row is applied, got {answer:?}"
        );
        assert!(
            !stored(store, &runtime_id, input_id).await,
            "{backend}: the unfinished ephemeral row is gone"
        );
    }

    #[tokio::test]
    async fn the_in_memory_store_refuses_a_recovery_delete_of_a_kept_input_row() {
        let store = InMemoryRuntimeStore::new();
        the_recovery_delete_removes_only_unfinished_ephemeral_rows(&store, "memory").await;
    }

    #[cfg(feature = "sqlite-store")]
    #[tokio::test]
    async fn the_sqlite_store_refuses_a_recovery_delete_of_a_kept_input_row() {
        let directory = tempfile::TempDir::new().expect("a temporary directory");
        let store = SqliteRuntimeStore::new(directory.path().join("runtime.sqlite3"))
            .expect("a runtime database");
        the_recovery_delete_removes_only_unfinished_ephemeral_rows(&store, "sqlite").await;
    }
}
