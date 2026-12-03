//! Realm-scoped config runtime with generation CAS semantics.
//!
//! This wraps a [`ConfigStore`] and maintains a monotonic generation counter in
//! a sidecar state file. Writes support expected-generation checks so clients
//! can do optimistic concurrency control across surfaces.
//!
//! Every write is fenced ([`crate::realm_admission`]): it takes the admission
//! fences of its document and its sidecar EXCLUSIVE before its config
//! custody, and settles the document and generation writes together on an
//! owned task that owns the guard. A held fence refuses the write with
//! [`ConfigRuntimeError::AdmissionInProgress`] and nothing written. The
//! runtime's in-process lock is taken before the fences, so writers of one
//! runtime queue in process instead of refusing one another; a waiter there
//! waits at most for one writer's fence and custody bounds (5 s each).

use crate::config::{Config, ConfigDelta, ConfigError, ConfigWarning};
use crate::config_store::{ConfigResolvedPaths, ConfigStore, ConfigStoreMetadata};
use crate::realm_admission::{
    AdmissionFence, AdmissionGuard, AdmissionRefusal, INTERACTIVE_FENCE_WAIT,
};
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, OwnedMutexGuard};

const LOCK_RETRY_DELAY: Duration = Duration::from_millis(20);
const LOCK_TIMEOUT: Duration = Duration::from_secs(5);
/// Bounded re-opens when the file a holder locked is no longer the file at
/// the lock path (removed from outside the convention).
const REOPEN_ATTEMPTS: u32 = 4;

/// Snapshot returned by config runtime operations.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigSnapshot {
    pub config: Config,
    pub generation: u64,
    pub metadata: Option<ConfigStoreMetadata>,
}

/// Wire envelope returned by config APIs across surfaces.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigEnvelope {
    #[cfg_attr(feature = "schema", schemars(with = "serde_json::Value"))]
    pub config: Config,
    pub generation: u64,
    pub realm_id: Option<String>,
    pub instance_id: Option<String>,
    pub backend: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_paths: Option<ConfigResolvedPaths>,
}

/// Policy for exposing diagnostic filesystem paths in config envelopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigEnvelopePolicy {
    /// Public shape: omit resolved filesystem paths.
    Public,
    /// Diagnostic shape: include resolved filesystem paths when available.
    Diagnostic,
}

impl ConfigEnvelope {
    /// The envelope of `snapshot`: the answer of a configuration API. It
    /// shows a marker in place of every stored secret value
    /// ([`crate::config_secrets::mask_config_secrets`]); a write may send
    /// the marker back where the answer showed it. A caller in the process
    /// that needs the values reads the snapshot, not the envelope.
    pub fn from_snapshot(snapshot: ConfigSnapshot, policy: ConfigEnvelopePolicy) -> Self {
        let metadata = snapshot.metadata;
        let resolved_paths = match policy {
            ConfigEnvelopePolicy::Public => None,
            ConfigEnvelopePolicy::Diagnostic => {
                metadata.as_ref().and_then(|m| m.resolved_paths.clone())
            }
        };
        let mut config = snapshot.config;
        crate::config_secrets::mask_config_secrets(&mut config);
        Self {
            config,
            generation: snapshot.generation,
            realm_id: metadata.as_ref().and_then(|m| m.realm_id.clone()),
            instance_id: metadata.as_ref().and_then(|m| m.instance_id.clone()),
            backend: metadata.as_ref().and_then(|m| m.backend.clone()),
            resolved_paths,
        }
    }
}

impl From<ConfigSnapshot> for ConfigEnvelope {
    fn from(snapshot: ConfigSnapshot) -> Self {
        Self::from_snapshot(snapshot, ConfigEnvelopePolicy::Diagnostic)
    }
}

/// Errors returned by [`ConfigRuntime`].
#[derive(Debug, thiserror::Error)]
pub enum ConfigRuntimeError {
    /// The store's own error. A store's admission refusal is reported as
    /// [`Self::AdmissionInProgress`] or [`Self::AdmissionFenceUnavailable`]
    /// instead.
    #[error(transparent)]
    Config(ConfigError),
    #[error("generation conflict: expected {expected}, current {current}")]
    GenerationConflict { expected: u64, current: u64 },
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("timed out acquiring config lock")]
    LockTimeout,
    /// The admission fence of the document or its generation sidecar is
    /// held, by an admission or another fenced write, beyond the write's
    /// bound. The write did not start and nothing was written. It may be
    /// retried, though an admission's hold can last until the process
    /// holding it restarts.
    #[error(
        "an admission is in progress for this config document; nothing was written; retry \
         later (an admission's hold may last until its process restarts)"
    )]
    AdmissionInProgress,
    /// An admission fence of the write could not be opened, created, locked
    /// or identity-checked, or the caller's guard does not hold it. The write
    /// did not start and nothing was written; it fails closed.
    #[error("the config document's admission fence is unavailable; nothing was written: {0}")]
    AdmissionFenceUnavailable(String),
}

impl From<ConfigError> for ConfigRuntimeError {
    fn from(error: ConfigError) -> Self {
        match error {
            ConfigError::AdmissionInProgress => Self::AdmissionInProgress,
            ConfigError::AdmissionFenceUnavailable(reason) => {
                Self::AdmissionFenceUnavailable(reason)
            }
            error => Self::Config(error),
        }
    }
}

impl From<AdmissionRefusal> for ConfigRuntimeError {
    fn from(refusal: AdmissionRefusal) -> Self {
        ConfigError::from(refusal).into()
    }
}

impl From<ConfigRuntimeError> for ConfigError {
    /// A runtime error as a store reports it ([`ConfigStore`]'s own fenced
    /// writes run through a [`ConfigRuntime`]).
    fn from(error: ConfigRuntimeError) -> Self {
        match error {
            ConfigRuntimeError::Config(error) => error,
            ConfigRuntimeError::Io(error) => Self::Io(error),
            ConfigRuntimeError::Json(error) => Self::Json(error),
            ConfigRuntimeError::LockTimeout => Self::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "timed out acquiring config lock",
            )),
            ConfigRuntimeError::AdmissionInProgress => Self::AdmissionInProgress,
            ConfigRuntimeError::AdmissionFenceUnavailable(reason) => {
                Self::AdmissionFenceUnavailable(reason)
            }
            error @ ConfigRuntimeError::GenerationConflict { .. } => {
                Self::InternalError(error.to_string())
            }
        }
    }
}

/// Why an admitted config write ([`ConfigRuntime::patch_entered`]) did not
/// complete.
#[derive(Debug, thiserror::Error)]
pub enum EnteredConfigWriteError {
    /// Refused or failed before the entry check: nothing was written.
    #[error(transparent)]
    NotWritten(ConfigRuntimeError),
    /// The entry check refused the write: nothing was written.
    #[error(transparent)]
    NotAdmitted(crate::AdministrationEntryRefusal),
    /// The write began after the entry check and failed: the document and
    /// its generation may hold the earlier state or the new one.
    #[error("the config write's outcome is unknown: {0}")]
    OutcomeUnknown(ConfigRuntimeError),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RuntimeState {
    generation: u64,
}

/// File-backed config runtime with monotonic generation CAS.
pub struct ConfigRuntime {
    store: Arc<dyn ConfigStore>,
    state_path: PathBuf,
    lock_path: PathBuf,
    process_lock: Arc<Mutex<()>>,
}

impl ConfigRuntime {
    /// Create a config runtime using an explicit state file path.
    pub fn new(store: Arc<dyn ConfigStore>, state_path: PathBuf) -> Self {
        let lock_path = state_path.with_extension("lock");
        Self {
            store,
            state_path,
            lock_path,
            process_lock: Arc::new(Mutex::new(())),
        }
    }

    /// Construct from store metadata when a resolved realm root is available.
    pub fn from_store_metadata(store: Arc<dyn ConfigStore>) -> Option<Self> {
        let root = store
            .metadata()
            .and_then(|m| m.resolved_paths)
            .map(|p| PathBuf::from(p.root))?;
        Some(Self::new(store, root.join("config_state.json")))
    }

    /// Read current config + generation.
    pub async fn get(&self) -> Result<ConfigSnapshot, ConfigRuntimeError> {
        let _file_lock = ConfigReadLock::acquire(&self.lock_path).await?;
        let config = self.store.get().await?;
        let generation = self.read_generation().await?;
        Ok(ConfigSnapshot {
            config,
            generation,
            metadata: self.store.metadata(),
        })
    }

    /// Replace config with optional generation check.
    ///
    /// A full replace (see [`ConfigStore::set`]): in a realm document every
    /// field becomes an explicit override of the parent realm. Use
    /// [`Self::patch`] to change individual keys.
    ///
    /// The write takes its admission fences ([`Self::admission_fences`]),
    /// waiting up to the interactive bound, and settles on an owned task
    /// (see the module documentation).
    pub async fn set(
        &self,
        config: Config,
        expected_generation: Option<u64>,
    ) -> Result<ConfigSnapshot, ConfigRuntimeError> {
        let process = Arc::clone(&self.process_lock).lock_owned().await;
        let guard = self.acquire_fences().await?;
        let custody = self.take_custody(process, expected_generation).await?;
        let (snapshot, _) = self
            .settle(custody, guard, DocumentWrite::Set(config), None)
            .await?;
        Ok(snapshot)
    }

    /// [`Self::set`] for an operation that already holds `guard`, whose
    /// fences must include every fence of [`Self::admission_fences`]: it
    /// takes no fence of its own. A guard that does not hold them is refused
    /// with nothing locked or written
    /// ([`ConfigRuntimeError::AdmissionFenceUnavailable`]). The write keeps
    /// its own reference to `guard` until it has settled.
    pub async fn set_under(
        &self,
        guard: &Arc<AdmissionGuard>,
        config: Config,
        expected_generation: Option<u64>,
    ) -> Result<ConfigSnapshot, ConfigRuntimeError> {
        self.require_covered(guard)?;
        let process = Arc::clone(&self.process_lock).lock_owned().await;
        let custody = self.take_custody(process, expected_generation).await?;
        let (snapshot, _) = self
            .settle(custody, Arc::clone(guard), DocumentWrite::Set(config), None)
            .await?;
        Ok(snapshot)
    }

    /// The config [`Self::patch`] would commit for `delta`, without writing
    /// it (see [`ConfigStore::patch_preview`]). Surfaces validate this preview
    /// before committing, so it merges exactly as the store's patch does,
    /// and a marker the delta carries in place of a stored secret value
    /// ([`crate::config_secrets`]) is resolved as the write resolves it: the
    /// preview holds the stored value, or the refusal the write would give.
    pub async fn patch_preview(&self, delta: &ConfigDelta) -> Result<Config, ConfigRuntimeError> {
        let _file_lock = ConfigReadLock::acquire(&self.lock_path).await?;
        let (mut preview, _) = self.store.patch_preview(delta).await?;
        if crate::config_secrets::patch_reads_stored(&delta.0) {
            let stored = self.store.get().await?;
            crate::config_secrets::resolve_written_patch(
                &mut delta.0.clone(),
                &mut preview,
                &stored,
            )?;
        }
        Ok(preview)
    }

    /// The config [`Self::set`] would commit for `config`, without writing
    /// it: `config` with each marker it carries in place of a stored secret
    /// value ([`crate::config_secrets`]) resolved to the stored value, or
    /// the refusal the write would give. Surfaces validate this preview
    /// before committing, as they validate [`Self::patch_preview`], and
    /// commit `config` as it was sent: the write resolves it again under
    /// its own custody.
    pub async fn set_preview(&self, config: &Config) -> Result<Config, ConfigRuntimeError> {
        let mut preview = config.clone();
        if crate::config_secrets::replace_reads_stored(config)? {
            let _file_lock = ConfigReadLock::acquire(&self.lock_path).await?;
            let stored = self.store.get().await?;
            crate::config_secrets::resolve_written_config(&mut preview, &stored)?;
        }
        Ok(preview)
    }

    /// Apply JSON merge patch with optional generation check.
    ///
    /// Only the keys the patch names are written (see [`ConfigStore::patch`]).
    /// Fenced and settled as [`Self::set`].
    pub async fn patch(
        &self,
        delta: ConfigDelta,
        expected_generation: Option<u64>,
    ) -> Result<ConfigSnapshot, ConfigRuntimeError> {
        let process = Arc::clone(&self.process_lock).lock_owned().await;
        let guard = self.acquire_fences().await?;
        let custody = self.take_custody(process, expected_generation).await?;
        let (snapshot, _) = self
            .settle(custody, guard, DocumentWrite::Patch(delta), None)
            .await?;
        Ok(snapshot)
    }

    /// [`Self::patch`] for an operation that already holds `guard`, as
    /// [`Self::set_under`].
    pub async fn patch_under(
        &self,
        guard: &Arc<AdmissionGuard>,
        delta: ConfigDelta,
        expected_generation: Option<u64>,
    ) -> Result<ConfigSnapshot, ConfigRuntimeError> {
        self.require_covered(guard)?;
        let process = Arc::clone(&self.process_lock).lock_owned().await;
        let custody = self.take_custody(process, expected_generation).await?;
        let (snapshot, _) = self
            .settle(
                custody,
                Arc::clone(guard),
                DocumentWrite::Patch(delta),
                None,
            )
            .await?;
        Ok(snapshot)
    }

    /// [`Self::patch`], returning the store's typed load warnings to the
    /// caller instead of the store's own report: a store's own fenced patch
    /// ([`ConfigStore::patch_with_warnings`]) runs through this.
    pub(crate) async fn patch_with_warnings(
        &self,
        delta: ConfigDelta,
        expected_generation: Option<u64>,
    ) -> Result<(ConfigSnapshot, Vec<ConfigWarning>), ConfigRuntimeError> {
        let process = Arc::clone(&self.process_lock).lock_owned().await;
        let guard = self.acquire_fences().await?;
        let custody = self.take_custody(process, expected_generation).await?;
        self.settle(
            custody,
            guard,
            DocumentWrite::PatchWithWarnings(delta),
            None,
        )
        .await
    }

    /// [`Self::patch`], admitted by `entry` at the write's entry: after the
    /// process lock, the admission fences, the document's file lock and the
    /// generation check, immediately before the document is written. A
    /// refusal there writes nothing.
    ///
    /// Once admitted, the write is settled by an owned task that holds the
    /// fences, both locks and the entered admission through the document
    /// write and the generation publication, and releases them only then: a
    /// caller that stops waiting neither releases them between the two nor
    /// abandons the settlement. Any failure after the admission is
    /// [`EnteredConfigWriteError::OutcomeUnknown`]; a held or unavailable
    /// fence is [`EnteredConfigWriteError::NotWritten`]. An admission that
    /// states its administrator is recorded by that task when it releases it
    /// ([`crate::EnteredAdministration::administered_by`]): the patch and the
    /// generation it publishes, committed or unknown.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn patch_entered(
        &self,
        delta: ConfigDelta,
        expected_generation: Option<u64>,
        entry: &dyn crate::AdministrationEntry,
    ) -> Result<ConfigSnapshot, EnteredConfigWriteError> {
        let process = Arc::clone(&self.process_lock).lock_owned().await;
        let guard = self
            .acquire_fences()
            .await
            .map_err(EnteredConfigWriteError::NotWritten)?;
        self.patch_entered_held(process, guard, delta, expected_generation, entry)
            .await
    }

    /// [`Self::patch_entered`] for an operation that already holds `guard`,
    /// as [`Self::set_under`]: a guard that does not hold every fence of
    /// [`Self::admission_fences`] is [`EnteredConfigWriteError::NotWritten`].
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn patch_entered_under(
        &self,
        guard: &Arc<AdmissionGuard>,
        delta: ConfigDelta,
        expected_generation: Option<u64>,
        entry: &dyn crate::AdministrationEntry,
    ) -> Result<ConfigSnapshot, EnteredConfigWriteError> {
        self.require_covered(guard)
            .map_err(EnteredConfigWriteError::NotWritten)?;
        let process = Arc::clone(&self.process_lock).lock_owned().await;
        self.patch_entered_held(
            process,
            Arc::clone(guard),
            delta,
            expected_generation,
            entry,
        )
        .await
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn patch_entered_held(
        &self,
        process: OwnedMutexGuard<()>,
        guard: Arc<AdmissionGuard>,
        delta: ConfigDelta,
        expected_generation: Option<u64>,
        entry: &dyn crate::AdministrationEntry,
    ) -> Result<ConfigSnapshot, EnteredConfigWriteError> {
        let custody = self
            .take_custody(process, expected_generation)
            .await
            .map_err(EnteredConfigWriteError::NotWritten)?;
        let next = custody.current.saturating_add(1);
        // The record names the store's realm as a realm id; a store that
        // names none, or a name that is no realm id, names no realm.
        let realm = self
            .store
            .metadata()
            .and_then(|metadata| metadata.realm_id)
            .and_then(|realm| crate::connection::RealmId::parse(realm).ok());
        let entered = entry
            .enter()
            .map_err(EnteredConfigWriteError::NotAdmitted)?
            .for_change(crate::AdministeredChange::ConfigPatch {
                realm,
                generation: next,
            });
        // No await between the admission and handing the custody to its
        // settling owner.
        self.settle(custody, guard, DocumentWrite::Patch(delta), Some(entered))
            .await
            .map(|(snapshot, _)| snapshot)
            .map_err(EnteredConfigWriteError::OutcomeUnknown)
    }

    /// The admission fences a write of this runtime takes
    /// ([`crate::realm_admission`]): the fence of each file it writes. That is
    /// the fence of its store's document ([`ConfigStore::admission_fence`])
    /// and, when its generation sidecar lies in another directory, that
    /// directory's fence too. A store with no document (in memory) has only
    /// its sidecar's. A sidecar directory whose name is a realm id is named
    /// by kind, as the realm fence R of that realm with the directory's
    /// parent as the state root, and paired with the document's fence in the
    /// global order: a host's runtime of the `global` realm is such a pair,
    /// the user document fence of its user-global document and R of the
    /// `global` realm's own directory, where its sidecar lies. A sidecar in
    /// any other directory has only the fence beside it, which cannot share
    /// a set, so such a write refuses as outside the global order.
    pub fn admission_fences(&self) -> Vec<AdmissionFence> {
        let sidecar = AdmissionFence::beside(&self.state_path);
        match self.store.admission_fence() {
            None => vec![sidecar],
            Some(document) if document.path() == sidecar.path() => vec![document],
            Some(document) => {
                let realm = realm_directory_fence(sidecar.directory())
                    .filter(|realm| realm.path() == sidecar.path());
                vec![document, realm.unwrap_or(sidecar)]
            }
        }
    }

    /// Take this runtime's admission fences, waiting up to the interactive
    /// bound for an admission or another fenced write.
    async fn acquire_fences(&self) -> Result<Arc<AdmissionGuard>, ConfigRuntimeError> {
        Ok(AdmissionGuard::acquire(self.admission_fences(), INTERACTIVE_FENCE_WAIT).await?)
    }

    /// Refuse a guard that does not hold every fence of this runtime's
    /// writes, before anything is locked or written.
    fn require_covered(&self, guard: &AdmissionGuard) -> Result<(), ConfigRuntimeError> {
        for fence in self.admission_fences() {
            guard.covers(&fence)?;
        }
        Ok(())
    }

    /// The document's config custody after the process lock, and the
    /// generation check under it.
    async fn take_custody(
        &self,
        process: OwnedMutexGuard<()>,
        expected_generation: Option<u64>,
    ) -> Result<WriteCustody, ConfigRuntimeError> {
        let file = self.acquire_file_lock().await?;
        let current = read_generation_at(&self.state_path).await?;
        if let Some(expected) = expected_generation
            && expected != current
        {
            return Err(ConfigRuntimeError::GenerationConflict { expected, current });
        }
        Ok(WriteCustody {
            _process: process,
            _file: file,
            current,
        })
    }

    /// Settle `write` on an owned task that owns `custody`, `guard` and the
    /// entered admission: the document write, then the generation
    /// publication, and only then their release. A caller that stops
    /// waiting releases nothing before both returned. The task states the
    /// write's outcome on the entered admission, committed or unknown,
    /// before it releases it.
    async fn settle(
        &self,
        custody: WriteCustody,
        guard: Arc<AdmissionGuard>,
        write: DocumentWrite,
        entered: Option<crate::EnteredAdministration>,
    ) -> Result<(ConfigSnapshot, Vec<ConfigWarning>), ConfigRuntimeError> {
        let store = Arc::clone(&self.store);
        let state_path = self.state_path.clone();
        let next = custody.current.saturating_add(1);
        // A patch that names a key of the WorkGraph attention ledger says
        // so once it is written (below). Read here, before the write takes
        // the delta.
        let attention_key = match &write {
            DocumentWrite::Patch(delta) | DocumentWrite::PatchWithWarnings(delta) => {
                crate::WorkGraphAttentionHostKeys::named_in_json(&delta.0)
            }
            DocumentWrite::Set(_) => None,
        };
        let held = Arc::clone(&guard);
        let settled = crate::realm_admission::settle_entered(guard, async move {
            let mut custody = (custody, entered);
            let written = async {
                // A marker the write carries in place of a stored secret
                // value is resolved here, under the write's custody and
                // before the store's own checks and its write: against the
                // document as it is stored now, whatever a preview saw.
                let written = match write {
                    DocumentWrite::Set(mut config) => {
                        if crate::config_secrets::replace_reads_stored(&config)? {
                            let stored = store.get().await?;
                            crate::config_secrets::resolve_written_config(&mut config, &stored)?;
                        }
                        store.set_held(&held, config.clone()).await?;
                        (config, Vec::new())
                    }
                    DocumentWrite::Patch(mut delta) => {
                        resolve_patch_markers(store.as_ref(), &mut delta).await?;
                        (store.patch_held(&held, delta).await?, Vec::new())
                    }
                    DocumentWrite::PatchWithWarnings(mut delta) => {
                        resolve_patch_markers(store.as_ref(), &mut delta).await?;
                        store.patch_held_with_warnings(&held, delta).await?
                    }
                };
                write_generation_at(&held, &state_path, next).await?;
                Ok::<_, ConfigRuntimeError>(written)
            }
            .await;
            if let Some(entered) = custody.1.as_mut() {
                entered.settle(if written.is_ok() {
                    crate::AdministrationOutcome::Committed
                } else {
                    crate::AdministrationOutcome::Unknown
                });
            }
            written
        })
        .await
        .map_err(|lost| ConfigRuntimeError::Io(std::io::Error::other(lost.to_string())))?;
        let (config, warnings) = settled?;
        if let Some(key) = attention_key {
            // The write's answer does not show the two keys, and a host
            // that is running goes on as it started: the write says once,
            // where it is made, when it is obeyed.
            tracing::info!(
                key,
                "{}",
                crate::WorkGraphAttentionHostKeys::next_start_note(key)
            );
        }
        Ok((
            ConfigSnapshot {
                config,
                generation: next,
                metadata: self.store.metadata(),
            },
            warnings,
        ))
    }

    async fn read_generation(&self) -> Result<u64, ConfigRuntimeError> {
        read_generation_at(&self.state_path).await
    }

    async fn acquire_file_lock(&self) -> Result<ConfigWriterLock, ConfigRuntimeError> {
        ConfigWriterLock::acquire(&self.lock_path).await
    }
}

/// Resolve the markers `delta` carries in place of stored secret values
/// ([`crate::config_secrets`]) against the document `store` holds now, in
/// `delta` itself; a patch that carries none reads nothing.
async fn resolve_patch_markers(
    store: &dyn ConfigStore,
    delta: &mut ConfigDelta,
) -> Result<(), ConfigRuntimeError> {
    if !crate::config_secrets::patch_reads_stored(&delta.0) {
        return Ok(());
    }
    let (mut preview, _) = store.patch_preview(delta).await?;
    let stored = store.get().await?;
    crate::config_secrets::resolve_written_patch(&mut delta.0, &mut preview, &stored)?;
    Ok(())
}

/// What a write of the document does.
enum DocumentWrite {
    Set(Config),
    Patch(ConfigDelta),
    /// A patch whose typed load warnings go back to the caller rather than
    /// to the store's own report.
    PatchWithWarnings(ConfigDelta),
}

/// The custody a write holds from before its generation check until it has
/// settled: the runtime's in-process lock, the document's config custody,
/// and the generation read under them.
struct WriteCustody {
    _process: OwnedMutexGuard<()>,
    _file: ConfigWriterLock,
    current: u64,
}

/// The realm fence, by kind, of `directory` when it is a realm's own
/// directory under its parent, the state root: its name is a realm id.
fn realm_directory_fence(directory: &Path) -> Option<AdmissionFence> {
    let state_root = directory.parent()?;
    let realm = crate::connection::RealmId::parse(directory.file_name()?.to_str()?).ok()?;
    AdmissionFence::realm(state_root, &realm).ok()
}

/// The generation the sidecar at `state_path` publishes; 0 when there is
/// none.
pub(crate) async fn read_generation_at(state_path: &Path) -> Result<u64, ConfigRuntimeError> {
    if !tokio::fs::try_exists(state_path).await? {
        return Ok(0);
    }
    let raw = tokio::fs::read_to_string(state_path).await?;
    let state: RuntimeState = serde_json::from_str(&raw)?;
    Ok(state.generation)
}

/// Publish `generation` to the sidecar at `state_path` (a temporary file
/// renamed over it, created with a config document's mode: owner-only on
/// Unix, whatever the umask; removed again when the write fails), under
/// `guard`, which must hold the admission fence of the sidecar's directory:
/// a guard that does not is refused with nothing written.
pub(crate) async fn write_generation_at(
    guard: &AdmissionGuard,
    state_path: &Path,
    generation: u64,
) -> Result<(), ConfigRuntimeError> {
    guard.covers(&AdmissionFence::beside(state_path))?;
    if let Some(parent) = state_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let state = RuntimeState { generation };
    let body = serde_json::to_string_pretty(&state)?;
    let parent = state_path
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let tmp = parent.join(format!(
        ".config_state.tmp.{}",
        crate::time_compat::new_uuid_v7()
    ));
    crate::document_file::replace(&tmp, state_path, body.as_bytes()).await?;
    Ok(())
}

/// Custody of a config document: an OS advisory lock on the lock file beside
/// its generation sidecar. Writers hold it exclusively ([`ConfigWriterLock`])
/// across the document mutation and the generation publication; readers hold
/// it shared ([`ConfigReadLock`]), so a read excludes writers but not other
/// reads.
///
/// The lock file is created once and never unlinked, so every holder in every
/// process locks the same file. The convention requires every holder to
/// cooperate: none unlinks or replaces the file. Binaries using the earlier
/// create-new/unlink convention are incompatible with it and must not share a
/// config document with this one. After locking, a holder runs a post-lock
/// identity check that the file it locked is the one at the path, and
/// re-opens otherwise: the check sees only a pathname replacement that
/// happened before it ran, not an unlink or replacement after custody was
/// returned. The comparison is the physical
/// identity on Unix only; elsewhere it is unqualified (see `same_file`). The
/// OS releases a lock when its file closes, including when the holder's
/// process dies, so an abandoned lock needs no recovery and a lock file nobody
/// holds is no obstacle.
///
/// A holder releases its custody explicitly before its file closes
/// ([`release_custody`]): the lock belongs to the open file description, and
/// a process spawned meanwhile holds a copy of the holder's descriptor until
/// it executes its program, which would keep a custody released by the close
/// alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Custody {
    Shared,
    Exclusive,
}

/// Take `custody` of the lock file at `path` without waiting: `None` while it
/// is held incompatibly.
fn try_custody(path: &Path, custody: Custody) -> std::io::Result<Option<std::fs::File>> {
    for _ in 0..REOPEN_ATTEMPTS {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        let locked = match custody {
            Custody::Shared => file.try_lock_shared(),
            Custody::Exclusive => file.try_lock(),
        };
        match locked {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(std::fs::TryLockError::Error(error)) => return Err(error),
        }
        match locks_path(&file, path) {
            Ok(true) => return Ok(Some(file)),
            // Another file is at the path now: release this one, open again.
            Ok(false) => release_custody(&file),
            Err(error) => {
                release_custody(&file);
                return Err(error);
            }
        }
    }
    Ok(None)
}

/// Release the custody held through `file`, before it closes. The lock
/// belongs to the open file description, which every copy of the descriptor
/// shares; unlocking releases it for all of them, so a copy a process spawned
/// meanwhile still holds keeps nothing. Every custody opened its own
/// description ([`try_custody`]), so this releases no other holder's custody.
fn release_custody(file: &std::fs::File) {
    let _ = file.unlock();
}

/// Take `custody` of the lock file at `path`, waiting up to `timeout` for an
/// incompatible holder.
async fn acquire_custody(
    path: &Path,
    custody: Custody,
    timeout: Duration,
) -> Result<std::fs::File, ConfigRuntimeError> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Some(file) = try_custody(path, custody)? {
            return Ok(file);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(ConfigRuntimeError::LockTimeout);
        }
        tokio::time::sleep(LOCK_RETRY_DELAY).await;
    }
}

/// Whether `file` is still the file at `path`.
fn locks_path(file: &std::fs::File, path: &Path) -> std::io::Result<bool> {
    let held = file.metadata()?;
    match std::fs::metadata(path) {
        Ok(current) => Ok(same_file(&held, &current)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// A config document's exclusive (writer) custody; see `Custody`. Every
/// `ConfigRuntime` writer holds it across the document mutation and the
/// generation publication.
pub struct ConfigWriterLock {
    path: PathBuf,
    _file: std::fs::File,
}

impl std::fmt::Debug for ConfigWriterLock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfigWriterLock")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl Drop for ConfigWriterLock {
    fn drop(&mut self) {
        release_custody(&self._file);
    }
}

impl ConfigWriterLock {
    /// Take the exclusive custody at `path`, waiting up to the lock timeout
    /// for current holders.
    pub async fn acquire(path: &Path) -> Result<Self, ConfigRuntimeError> {
        Self::acquire_within(path, LOCK_TIMEOUT).await
    }

    async fn acquire_within(path: &Path, timeout: Duration) -> Result<Self, ConfigRuntimeError> {
        let file = acquire_custody(path, Custody::Exclusive, timeout).await?;
        Ok(Self {
            path: path.to_path_buf(),
            _file: file,
        })
    }

    /// Take the exclusive custody at `path` now; `None` while any reader or
    /// writer holds it.
    pub fn try_hold(path: &Path) -> std::io::Result<Option<Self>> {
        Ok(try_custody(path, Custody::Exclusive)?.map(|file| Self {
            path: path.to_path_buf(),
            _file: file,
        }))
    }
}

/// A config document's shared (reader) custody; see `Custody`. It excludes
/// writers for as long as it is held, and never other readers.
pub struct ConfigReadLock {
    path: PathBuf,
    _file: std::fs::File,
}

impl std::fmt::Debug for ConfigReadLock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfigReadLock")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl Drop for ConfigReadLock {
    fn drop(&mut self) {
        release_custody(&self._file);
    }
}

impl ConfigReadLock {
    /// Take the shared custody at `path`, waiting up to the lock timeout for
    /// a writer.
    pub async fn acquire(path: &Path) -> Result<Self, ConfigRuntimeError> {
        Self::acquire_within(path, LOCK_TIMEOUT).await
    }

    async fn acquire_within(path: &Path, timeout: Duration) -> Result<Self, ConfigRuntimeError> {
        let file = acquire_custody(path, Custody::Shared, timeout).await?;
        Ok(Self {
            path: path.to_path_buf(),
            _file: file,
        })
    }

    /// Take the shared custody at `path` now, never waiting; `None` while a
    /// writer holds it.
    pub fn try_hold(path: &Path) -> std::io::Result<Option<Self>> {
        Ok(try_custody(path, Custody::Shared)?.map(|file| Self {
            path: path.to_path_buf(),
            _file: file,
        }))
    }
}

/// Whether two metadata snapshots describe the same file. On Unix this is
/// the physical identity (device and inode). Elsewhere, including Windows,
/// stable std exposes no file identity, so this compares length and
/// timestamps: there it is an unqualified best effort, and the post-lock
/// identity check that custody is of the file at the lock path holds on Unix
/// only.
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        a.dev() == b.dev() && a.ino() == b.ino()
    }
    #[cfg(not(unix))]
    {
        a.len() == b.len()
            && a.modified().ok() == b.modified().ok()
            && a.created().ok() == b.created().ok()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::{Config, ConfigDelta, MemoryConfigStore};
    use serde_json::json;

    /// A full replace taken before the trusted host administered the
    /// governance section in the document loses to the committed section,
    /// even when its generation check passes (the host's own edit does not
    /// move the generation), and moves nothing.
    #[tokio::test]
    async fn a_stale_full_replace_loses_to_the_hosts_governance_change() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        let section = "[[governance.review.rules]]\n\
target = { kind = \"mcp_server\", server = \"mail\" }\n\
tier = \"r2\"\n";
        tokio::fs::write(&path, section).await.unwrap();
        let store = Arc::new(crate::config_store::FileConfigStore::new(
            path.clone(),
            *crate::model_profile::test_catalog::TEST_CATALOG,
        ));
        let runtime = ConfigRuntime::new(store, temp.path().join("state.json"));
        let snapshot = runtime.get().await.unwrap();

        let administered = section.replace(
            "tier = \"r2\"",
            "tier = \"r3\"\nconsent_assurance = \"person_authenticated\"",
        );
        tokio::fs::write(&path, &administered).await.unwrap();
        let mut stale = snapshot.config.clone();
        stale.max_tokens = Some(512);
        let refused = runtime
            .set(stale, Some(snapshot.generation))
            .await
            .unwrap_err();
        assert!(matches!(
            refused,
            ConfigRuntimeError::Config(ConfigError::GovernanceAdministration)
        ));
        assert_eq!(
            tokio::fs::read_to_string(&path).await.unwrap(),
            administered
        );
        let current = runtime.get().await.unwrap();
        assert_eq!(current.generation, snapshot.generation);
        assert_eq!(
            current.config.governance.expect("stated").review.rules[0].tier,
            crate::StockReviewTier::R3
        );
    }

    #[tokio::test]
    async fn generation_conflict_is_enforced() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(MemoryConfigStore::new(
            Config::default(),
            *crate::model_profile::test_catalog::TEST_CATALOG,
        ));
        let runtime = ConfigRuntime::new(store, temp.path().join("state.json"));

        let baseline = runtime.get().await.unwrap();
        assert_eq!(baseline.generation, 0);

        let mut updated = baseline.config.clone();
        updated.agent.max_tokens_per_turn = Some(777);
        let after = runtime.set(updated, Some(0)).await.unwrap();
        assert_eq!(after.generation, 1);

        let conflict = runtime
            .patch(
                ConfigDelta(json!({"agent": {"max_tokens_per_turn": 1000}})),
                Some(0),
            )
            .await
            .unwrap_err();
        assert!(matches!(
            conflict,
            ConfigRuntimeError::GenerationConflict {
                expected: 0,
                current: 1
            }
        ));
    }

    #[tokio::test]
    async fn concurrent_writes_with_same_expected_generation_conflict() {
        let temp = tempfile::tempdir().unwrap();
        let store: Arc<dyn ConfigStore> = Arc::new(MemoryConfigStore::new(
            Config::default(),
            *crate::model_profile::test_catalog::TEST_CATALOG,
        ));
        let runtime_a = Arc::new(ConfigRuntime::new(
            Arc::clone(&store),
            temp.path().join("state.json"),
        ));
        let runtime_b = Arc::new(ConfigRuntime::new(
            Arc::clone(&store),
            temp.path().join("state.json"),
        ));

        let task_a = {
            let runtime = Arc::clone(&runtime_a);
            tokio::spawn(async move {
                runtime
                    .patch(
                        ConfigDelta(json!({"agent": {"max_tokens_per_turn": 111}})),
                        Some(0),
                    )
                    .await
            })
        };
        let task_b = {
            let runtime = Arc::clone(&runtime_b);
            tokio::spawn(async move {
                runtime
                    .patch(
                        ConfigDelta(json!({"agent": {"max_tokens_per_turn": 222}})),
                        Some(0),
                    )
                    .await
            })
        };

        let res_a = task_a.await.unwrap();
        let res_b = task_b.await.unwrap();

        let ok_count = usize::from(res_a.is_ok()) + usize::from(res_b.is_ok());
        let known_failure_count = usize::from(matches!(
            res_a,
            Err(ConfigRuntimeError::GenerationConflict { .. } | ConfigRuntimeError::LockTimeout)
        )) + usize::from(matches!(
            res_b,
            Err(ConfigRuntimeError::GenerationConflict { .. } | ConfigRuntimeError::LockTimeout)
        ));
        assert!(ok_count <= 1);
        assert_eq!(known_failure_count + ok_count, 2);
    }

    #[tokio::test]
    async fn a_writer_excludes_writers_and_readers_and_never_unlinks() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config_state.lock");
        let held = ConfigWriterLock::acquire(&path).await.unwrap();
        let waiter = ConfigWriterLock::acquire_within(&path, Duration::from_millis(200)).await;
        assert!(matches!(waiter, Err(ConfigRuntimeError::LockTimeout)));
        assert!(ConfigWriterLock::try_hold(&path).unwrap().is_none());
        assert!(ConfigReadLock::try_hold(&path).unwrap().is_none());
        let reader = ConfigReadLock::acquire_within(&path, Duration::from_millis(200)).await;
        assert!(matches!(reader, Err(ConfigRuntimeError::LockTimeout)));
        drop(held);
        assert!(path.exists(), "the lock file keeps its identity");
        ConfigWriterLock::try_hold(&path)
            .unwrap()
            .expect("released custody is free");
    }

    #[tokio::test]
    async fn readers_share_custody_and_exclude_writers() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config_state.lock");
        let first = ConfigReadLock::acquire(&path).await.unwrap();
        let second = ConfigReadLock::try_hold(&path)
            .unwrap()
            .expect("a reader never excludes another reader");
        assert!(ConfigWriterLock::try_hold(&path).unwrap().is_none());
        drop(first);
        assert!(ConfigWriterLock::try_hold(&path).unwrap().is_none());
        drop(second);
        ConfigWriterLock::try_hold(&path)
            .unwrap()
            .expect("free once the last reader released");
    }

    /// Custody belongs to the open file description, which every copy of the
    /// holder's descriptor shares: one this process holds, and the one a
    /// process spawned meanwhile holds until it executes its program.
    /// Releasing custody unlocks it, so a released custody is free while such
    /// copies are still open, for writers and readers alike.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_released_custody_is_free_while_a_copy_of_its_descriptor_is_open() {
        use crate::process_isolation_tests::DescriptorCopy;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config_state.lock");

        let writer = ConfigWriterLock::acquire(&path).await.unwrap();
        let copy = writer._file.try_clone().unwrap();
        let spawned = DescriptorCopy::spawn(&writer._file);
        drop(writer);
        let writer = ConfigWriterLock::try_hold(&path)
            .unwrap()
            .expect("a released writer custody is free while copies of its descriptor are open");
        drop(writer);
        drop((copy, spawned));

        let reader = ConfigReadLock::acquire(&path).await.unwrap();
        let copy = reader._file.try_clone().unwrap();
        let spawned = DescriptorCopy::spawn(&reader._file);
        drop(reader);
        ConfigWriterLock::try_hold(&path)
            .unwrap()
            .expect("a released reader custody is free while copies of its descriptor are open");
        drop((copy, spawned));
    }

    #[tokio::test]
    async fn an_unheld_lock_file_is_no_obstacle() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config_state.lock");
        // A file nobody holds the OS lock on (its holder exited): custody is
        // free at once, with no age rule.
        std::fs::write(&path, b"left behind").unwrap();
        ConfigWriterLock::try_hold(&path)
            .unwrap()
            .expect("an unheld lock file is free");
    }

    #[tokio::test]
    async fn reads_overlap_and_wait_only_for_a_writer() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(MemoryConfigStore::new(
            Config::default(),
            *crate::model_profile::test_catalog::TEST_CATALOG,
        ));
        let state = temp.path().join("state.json");
        let runtime = ConfigRuntime::new(store, state.clone());
        let lock = state.with_extension("lock");

        let reader = ConfigReadLock::acquire(&lock).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), runtime.get())
            .await
            .expect("a read overlaps a held read")
            .unwrap();
        tokio::time::timeout(
            Duration::from_secs(2),
            runtime.patch_preview(&ConfigDelta(json!({}))),
        )
        .await
        .expect("a preview is a read")
        .unwrap();
        drop(reader);

        let writer = ConfigWriterLock::acquire(&lock).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(200), runtime.get())
                .await
                .is_err(),
            "a read waits for a held writer"
        );
        drop(writer);
        runtime
            .get()
            .await
            .expect("the read proceeds once released");
    }

    #[test]
    fn config_envelope_policy_controls_resolved_paths_exposure() {
        let snapshot = ConfigSnapshot {
            config: Config::default(),
            generation: 7,
            metadata: Some(ConfigStoreMetadata {
                realm_id: Some("team".to_string()),
                instance_id: Some("instance".to_string()),
                backend: Some("sqlite".to_string()),
                resolved_paths: Some(ConfigResolvedPaths {
                    root: "/tmp/root".to_string(),
                    manifest_path: "/tmp/root/realm_manifest.json".to_string(),
                    config_path: "/tmp/root/config.toml".to_string(),
                    sessions_sqlite_path: Some("/tmp/root/sessions.sqlite3".to_string()),
                    sessions_jsonl_dir: "/tmp/root/sessions_jsonl".to_string(),
                }),
            }),
        };

        let public = ConfigEnvelope::from_snapshot(snapshot.clone(), ConfigEnvelopePolicy::Public);
        assert!(public.resolved_paths.is_none());

        let diagnostic = ConfigEnvelope::from_snapshot(snapshot, ConfigEnvelopePolicy::Diagnostic);
        assert!(diagnostic.resolved_paths.is_some());
    }

    /// A file store whose patch publishes the document, reports that, and
    /// then waits for a release before it returns: its writer is held
    /// between the document and the generation.
    #[cfg(not(target_arch = "wasm32"))]
    struct HeldAfterPublish {
        inner: crate::config_store::FileConfigStore,
        published: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
        release: std::sync::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[async_trait::async_trait]
    impl ConfigStore for HeldAfterPublish {
        async fn get(&self) -> Result<Config, ConfigError> {
            self.inner.get().await
        }

        async fn set(&self, config: Config) -> Result<(), ConfigError> {
            self.inner.set(config).await
        }

        async fn patch(&self, delta: ConfigDelta) -> Result<Config, ConfigError> {
            self.inner.patch(delta).await
        }

        fn admission_fence(&self) -> Option<AdmissionFence> {
            self.inner.admission_fence()
        }

        async fn set_held(
            &self,
            guard: &AdmissionGuard,
            config: Config,
        ) -> Result<(), ConfigError> {
            self.inner.set_held(guard, config).await
        }

        async fn patch_held(
            &self,
            guard: &AdmissionGuard,
            delta: ConfigDelta,
        ) -> Result<Config, ConfigError> {
            let patched = self.inner.patch_held(guard, delta).await?;
            let published = self.published.lock().unwrap().take();
            if let Some(published) = published {
                let _ = published.send(());
            }
            let release = self.release.lock().unwrap().take();
            if let Some(release) = release {
                let _ = release.await;
            }
            Ok(patched)
        }
    }

    /// Admits, and is held while the write keeps its admission.
    #[cfg(not(target_arch = "wasm32"))]
    struct HeldAdmission(Arc<std::sync::atomic::AtomicBool>);

    #[cfg(not(target_arch = "wasm32"))]
    struct ReleasedOnDrop(Arc<std::sync::atomic::AtomicBool>);

    #[cfg(not(target_arch = "wasm32"))]
    impl Drop for ReleasedOnDrop {
        fn drop(&mut self) {
            self.0.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    impl crate::AdministrationEntry for HeldAdmission {
        fn enter(&self) -> Result<crate::EnteredAdministration, crate::AdministrationEntryRefusal> {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(crate::EnteredAdministration::holding(ReleasedOnDrop(
                Arc::clone(&self.0),
            )))
        }
    }

    /// An admitted write whose caller stops waiting after the document is
    /// published, before its generation settles, still settles both under
    /// its custody and admission, released only then; the next reader and
    /// writer see the settled document and generation together.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn an_abandoned_admitted_write_settles_its_document_and_generation_together() {
        let temp = tempfile::tempdir().unwrap();
        let lock_path = temp.path().join("config_state.lock");
        let (published, on_published) = tokio::sync::oneshot::channel();
        let (release, released) = tokio::sync::oneshot::channel();
        let store = Arc::new(HeldAfterPublish {
            inner: crate::config_store::FileConfigStore::new(
                temp.path().join("config.toml"),
                *crate::model_profile::test_catalog::TEST_CATALOG,
            ),
            published: std::sync::Mutex::new(Some(published)),
            release: std::sync::Mutex::new(Some(released)),
        });
        let runtime = Arc::new(ConfigRuntime::new(
            store,
            temp.path().join("config_state.json"),
        ));
        let held = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let caller = tokio::spawn({
            let runtime = Arc::clone(&runtime);
            let entry = HeldAdmission(Arc::clone(&held));
            async move {
                runtime
                    .patch_entered(ConfigDelta(json!({ "max_tokens": 512 })), Some(0), &entry)
                    .await
            }
        });

        // The document is published; the caller stops waiting before the
        // generation settles.
        on_published.await.unwrap();
        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());
        assert!(
            ConfigWriterLock::try_hold(&lock_path).unwrap().is_none(),
            "the abandoned write still holds the document's custody"
        );
        assert!(
            held.load(std::sync::atomic::Ordering::SeqCst),
            "the abandoned write still holds its admission"
        );

        // Released, it settles, and only then lets the custody go.
        let _ = release.send(());
        let custody = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(custody) = ConfigWriterLock::try_hold(&lock_path).unwrap() {
                    return custody;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the settled write releases the custody");
        assert!(!held.load(std::sync::atomic::Ordering::SeqCst));
        drop(custody);

        let settled = runtime.get().await.unwrap();
        assert_eq!(
            settled.generation, 1,
            "the generation settled with the document"
        );
        assert_eq!(settled.config.max_tokens, Some(512));
        let next = runtime
            .patch(ConfigDelta(json!({ "max_tokens": 1024 })), Some(1))
            .await
            .expect("the next writer is admitted at the settled generation");
        assert_eq!(next.generation, 2);
    }

    /// The records a host's administration recorder received.
    #[cfg(not(target_arch = "wasm32"))]
    #[derive(Default)]
    struct RecordedAdministrations(std::sync::Mutex<Vec<crate::AdministrationRecord>>);

    #[cfg(not(target_arch = "wasm32"))]
    impl RecordedAdministrations {
        fn take(&self) -> Vec<crate::AdministrationRecord> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    impl crate::AdministrationRecorder for RecordedAdministrations {
        fn record(&self, record: crate::AdministrationRecord) {
            self.0.lock().unwrap().push(record);
        }
    }

    /// The administrator a host authenticated, in its own trust domain.
    #[cfg(not(target_arch = "wasm32"))]
    fn administrator() -> crate::PrincipalRef {
        crate::PrincipalRef::in_domain(
            crate::PrincipalKind::Human,
            "admin-7",
            crate::TrustDomainId::new("example-idp").unwrap(),
        )
        .unwrap()
    }

    /// Admits its host's authenticated administrator, logged in at
    /// `login`, stating them on the admission with the host's recorder.
    #[cfg(not(target_arch = "wasm32"))]
    struct StatingAdmission {
        recorder: Arc<RecordedAdministrations>,
        login: &'static str,
    }

    #[cfg(not(target_arch = "wasm32"))]
    impl crate::AdministrationEntry for StatingAdmission {
        fn enter(&self) -> Result<crate::EnteredAdministration, crate::AdministrationEntryRefusal> {
            let administrator = crate::AdministeringPrincipal::new(administrator())
                .unwrap()
                .with_authentication_scope(
                    &crate::approval::consent::HostAuthenticationScope::new(self.login),
                );
            Ok(crate::EnteredAdministration::admitted().administered_by(
                administrator,
                Arc::clone(&self.recorder) as Arc<dyn crate::AdministrationRecorder>,
            ))
        }
    }

    /// An admitted config write settles one typed record to the recorder on
    /// its admission: the administrator, the digest of their login, the
    /// patch and the generation it published, committed. The patched values
    /// are not recorded.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn config_write_admission_settles_to_the_host_recorder() {
        let temp = tempfile::tempdir().unwrap();
        let runtime = ConfigRuntime::new(
            Arc::new(crate::config_store::FileConfigStore::new(
                temp.path().join("config.toml"),
                *crate::model_profile::test_catalog::TEST_CATALOG,
            )),
            temp.path().join("config_state.json"),
        );
        let recorder = Arc::new(RecordedAdministrations::default());
        let entry = StatingAdmission {
            recorder: Arc::clone(&recorder),
            login: "login-1",
        };

        let snapshot = runtime
            .patch_entered(ConfigDelta(json!({ "max_tokens": 4321 })), Some(0), &entry)
            .await
            .expect("admitted write");
        assert_eq!(snapshot.generation, 1);
        let records = recorder.take();
        assert_eq!(records.len(), 1, "one record per admission");
        let record = &records[0];
        assert_eq!(record.administrator, administrator());
        assert_eq!(
            record.authentication_scope_digest,
            Some(crate::approval::consent::HostAuthenticationScope::new("login-1").digest())
        );
        assert_eq!(
            record.change,
            Some(crate::AdministeredChange::ConfigPatch {
                realm: None,
                generation: 1,
            })
        );
        assert_eq!(record.outcome, crate::AdministrationOutcome::Committed);
        assert!(
            !serde_json::to_string(record).unwrap().contains("4321"),
            "the patched value is not recorded"
        );
    }

    /// An admitted write whose caller stops waiting before it settles still
    /// settles its record, once the write settles, committed.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn config_write_admission_settles_to_the_host_recorder_after_the_caller_stopped_waiting()
    {
        let temp = tempfile::tempdir().unwrap();
        let (published, on_published) = tokio::sync::oneshot::channel();
        let (release, released) = tokio::sync::oneshot::channel();
        let runtime = Arc::new(ConfigRuntime::new(
            Arc::new(HeldAfterPublish {
                inner: crate::config_store::FileConfigStore::new(
                    temp.path().join("config.toml"),
                    *crate::model_profile::test_catalog::TEST_CATALOG,
                ),
                published: std::sync::Mutex::new(Some(published)),
                release: std::sync::Mutex::new(Some(released)),
            }),
            temp.path().join("config_state.json"),
        ));
        let recorder = Arc::new(RecordedAdministrations::default());
        let caller = tokio::spawn({
            let runtime = Arc::clone(&runtime);
            let entry = StatingAdmission {
                recorder: Arc::clone(&recorder),
                login: "login-1",
            };
            async move {
                runtime
                    .patch_entered(ConfigDelta(json!({ "max_tokens": 512 })), Some(0), &entry)
                    .await
            }
        });

        on_published.await.unwrap();
        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());
        assert!(
            recorder.take().is_empty(),
            "nothing is recorded before the write settles"
        );

        let _ = release.send(());
        let records = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let records = recorder.take();
                if !records.is_empty() {
                    return records;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the settled write is recorded");
        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0].change,
            Some(crate::AdministeredChange::ConfigPatch {
                realm: None,
                generation: 1,
            })
        );
        assert_eq!(records[0].outcome, crate::AdministrationOutcome::Committed);
        assert_eq!(runtime.get().await.unwrap().generation, 1);
    }

    /// A config write's record names the realm its store's metadata names,
    /// as a realm id: a store that names a valid realm id names it, and a
    /// store that names none or an invalid one names no realm.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn config_write_record_names_the_store_realm_as_a_realm_id() {
        let temp = tempfile::tempdir().unwrap();
        let recorder = Arc::new(RecordedAdministrations::default());
        let entry = StatingAdmission {
            recorder: Arc::clone(&recorder),
            login: "login-1",
        };
        let cases = [
            (
                Some("team"),
                json!({ "kind": "config_patch", "realm": "team", "generation": 1 }),
            ),
            (
                Some("not a realm"),
                json!({ "kind": "config_patch", "generation": 1 }),
            ),
            (None, json!({ "kind": "config_patch", "generation": 1 })),
        ];
        for (index, (named, expected)) in cases.into_iter().enumerate() {
            let runtime = ConfigRuntime::new(
                Arc::new(crate::config_store::TaggedConfigStore::new(
                    Arc::new(crate::config_store::FileConfigStore::new(
                        temp.path().join(format!("config-{index}.toml")),
                        *crate::model_profile::test_catalog::TEST_CATALOG,
                    )),
                    ConfigStoreMetadata {
                        realm_id: named.map(str::to_owned),
                        instance_id: None,
                        backend: None,
                        resolved_paths: None,
                    },
                )),
                temp.path().join(format!("config_state-{index}.json")),
            );
            runtime
                .patch_entered(ConfigDelta(json!({ "max_tokens": 512 })), Some(0), &entry)
                .await
                .expect("admitted write");
            let records = recorder.take();
            assert_eq!(records.len(), 1, "one record per admission");
            assert_eq!(
                serde_json::to_value(&records[0].change).unwrap(),
                expected,
                "the store names {named:?}"
            );
        }
    }

    /// `fences` held SHARED by a holder in this process: a separate open
    /// description, as another process's hold would be.
    #[cfg(not(target_arch = "wasm32"))]
    fn hold(fences: Vec<AdmissionFence>) -> crate::realm_admission::AdmissionHold {
        for fence in &fences {
            fence.ensure_exists().unwrap();
        }
        crate::realm_admission::AdmissionHold::try_acquire(fences).unwrap()
    }

    /// While an admission holds the document's fence, every write entry
    /// refuses typed after its bounded wait, with nothing written: the
    /// runtime's full replace, patch and admitted patch (whose entry is never
    /// consulted), and the store's own public writes. Once the hold ends,
    /// the same write lands and moves the generation.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn document_writes_refuse_admission_in_progress_with_nothing_written() {
        let temp = tempfile::tempdir().unwrap();
        let document = temp.path().join("config.toml");
        tokio::fs::write(&document, "max_tokens = 100\n")
            .await
            .unwrap();
        let store = Arc::new(crate::config_store::FileConfigStore::new(
            document.clone(),
            *crate::model_profile::test_catalog::TEST_CATALOG,
        ));
        let runtime = ConfigRuntime::new(
            Arc::clone(&store) as Arc<dyn ConfigStore>,
            temp.path().join("config_state.json"),
        );
        let before = runtime.get().await.unwrap();
        let mut held = hold(runtime.admission_fences());

        let entered = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let entry = HeldAdmission(Arc::clone(&entered));
        let mut replaced = before.config.clone();
        replaced.max_tokens = Some(200);
        let (set, patch, admitted, store_set, store_patch) = tokio::join!(
            runtime.set(replaced.clone(), None),
            runtime.patch(ConfigDelta(json!({ "max_tokens": 300 })), None),
            runtime.patch_entered(ConfigDelta(json!({ "max_tokens": 400 })), None, &entry),
            store.set(replaced.clone()),
            store.patch(ConfigDelta(json!({ "max_tokens": 500 }))),
        );
        assert!(
            matches!(set, Err(ConfigRuntimeError::AdmissionInProgress)),
            "{set:?}"
        );
        assert!(
            matches!(patch, Err(ConfigRuntimeError::AdmissionInProgress)),
            "{patch:?}"
        );
        assert!(
            matches!(
                admitted,
                Err(EnteredConfigWriteError::NotWritten(
                    ConfigRuntimeError::AdmissionInProgress
                ))
            ),
            "{admitted:?}"
        );
        assert!(
            !entered.load(std::sync::atomic::Ordering::SeqCst),
            "the entry is never consulted"
        );
        assert!(
            matches!(store_set, Err(ConfigError::AdmissionInProgress)),
            "{store_set:?}"
        );
        assert!(
            matches!(store_patch, Err(ConfigError::AdmissionInProgress)),
            "{store_patch:?}"
        );
        assert_eq!(
            tokio::fs::read_to_string(&document).await.unwrap(),
            "max_tokens = 100\n"
        );
        assert_eq!(runtime.get().await.unwrap().generation, before.generation);

        held.release();
        let written = runtime
            .patch(
                ConfigDelta(json!({ "max_tokens": 300 })),
                Some(before.generation),
            )
            .await
            .unwrap();
        assert_eq!(written.generation, before.generation + 1);
        assert_eq!(written.config.max_tokens, Some(300));
    }

    /// A held fence stops writers only: the runtime's read and the store's
    /// read answer at once, with the current document.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn config_readers_are_not_blocked_by_a_held_fence() {
        let temp = tempfile::tempdir().unwrap();
        let document = temp.path().join("config.toml");
        tokio::fs::write(&document, "max_tokens = 100\n")
            .await
            .unwrap();
        let store = Arc::new(crate::config_store::FileConfigStore::new(
            document,
            *crate::model_profile::test_catalog::TEST_CATALOG,
        ));
        let runtime = ConfigRuntime::new(
            Arc::clone(&store) as Arc<dyn ConfigStore>,
            temp.path().join("config_state.json"),
        );
        let mut held = hold(runtime.admission_fences());
        let (from_runtime, from_store) = tokio::time::timeout(Duration::from_secs(1), async {
            (runtime.get().await, store.get().await)
        })
        .await
        .expect("a read never waits for a held fence");
        assert_eq!(from_runtime.unwrap().config.max_tokens, Some(100));
        assert_eq!(from_store.unwrap().max_tokens, Some(100));
        held.release();
    }

    /// The chain's other documents: none.
    #[cfg(not(target_arch = "wasm32"))]
    struct NoOtherDocuments;

    #[cfg(not(target_arch = "wasm32"))]
    #[async_trait::async_trait]
    impl crate::config_store::RealmConfigSource for NoOtherDocuments {
        async fn config_for_realm(
            &self,
            _realm: &crate::connection::RealmId,
        ) -> Result<Option<Config>, ConfigError> {
            Ok(None)
        }
    }

    /// A host's runtime of the `global` realm writes the user-global
    /// document and its own generation sidecar in the realm's directory, so
    /// a write holds both fences, named by kind and taken in the global
    /// order: the user document fence, then the realm's. The sidecar beside
    /// the user document is not this runtime's.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_global_realm_runtime_write_holds_the_user_document_and_global_realm_fences() {
        use crate::connection::RealmId;
        use crate::realm_admission::AdmissionHold;
        let temp = tempfile::tempdir().unwrap();
        let user_root = temp.path().join("home").join(".rkat");
        let state_root = temp.path().join("realms");
        std::fs::create_dir_all(&user_root).unwrap();
        let (published, on_published) = tokio::sync::oneshot::channel();
        let (release, released) = tokio::sync::oneshot::channel();
        let store = Arc::new(HeldAfterPublish {
            inner: crate::config_store::FileConfigStore::new(
                user_root.join("config.toml"),
                *crate::model_profile::test_catalog::TEST_CATALOG,
            )
            .with_realm_chain(RealmId::global(), Arc::new(NoOtherDocuments)),
            published: std::sync::Mutex::new(Some(published)),
            release: std::sync::Mutex::new(Some(released)),
        });
        let sidecar = state_root.join("global").join("config_state.json");
        let runtime = Arc::new(ConfigRuntime::new(store, sidecar.clone()));
        let user = AdmissionFence::user_document(&user_root);
        let realm = AdmissionFence::realm(&state_root, &RealmId::global()).unwrap();
        assert_eq!(
            runtime.admission_fences(),
            vec![user.clone(), realm.clone()]
        );

        let writer = tokio::spawn({
            let runtime = Arc::clone(&runtime);
            async move {
                runtime
                    .patch(ConfigDelta(json!({ "max_tokens": 512 })), None)
                    .await
            }
        });
        on_published.await.unwrap();
        for fence in [&user, &realm] {
            assert!(
                matches!(
                    AdmissionHold::try_acquire(vec![fence.clone()]),
                    Err(AdmissionRefusal::InProgress)
                ),
                "the write holds {}",
                fence.path().display()
            );
        }
        let _ = release.send(());
        let written = writer.await.unwrap().unwrap();
        assert_eq!(written.generation, 1);
        assert_eq!(read_generation_at(&sidecar).await.unwrap(), 1);
        assert!(
            !user_root.join("config_state.json").exists(),
            "the host's runtime moves its own sidecar only"
        );
        let mut free = AdmissionHold::try_acquire(vec![user, realm]).unwrap();
        free.release();
    }

    /// A guard that holds only part of a runtime's fence set is refused
    /// before anything is locked or written: a host's runtime of the
    /// `global` realm given a guard over the user document fence alone
    /// refuses `patch_under` and `set_under`, and the user document, the
    /// realm's sidecar and any sidecar beside the document are unchanged.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_guard_over_part_of_the_set_is_refused_before_anything_is_written() {
        use crate::connection::RealmId;
        let temp = tempfile::tempdir().unwrap();
        let user_root = temp.path().join("home").join(".rkat");
        let state_root = temp.path().join("realms");
        std::fs::create_dir_all(&user_root).unwrap();
        let document = user_root.join("config.toml");
        std::fs::write(&document, "max_tokens = 100\n").unwrap();
        let store = Arc::new(
            crate::config_store::FileConfigStore::new(
                document.clone(),
                *crate::model_profile::test_catalog::TEST_CATALOG,
            )
            .with_realm_chain(RealmId::global(), Arc::new(NoOtherDocuments)),
        );
        let sidecar = state_root.join("global").join("config_state.json");
        let runtime = ConfigRuntime::new(store, sidecar.clone());
        let partial = crate::realm_admission::AdmissionGuard::try_acquire(vec![
            AdmissionFence::user_document(&user_root),
        ])
        .unwrap();
        let before = std::fs::read(&document).unwrap();

        let patched = runtime
            .patch_under(&partial, ConfigDelta(json!({ "max_tokens": 200 })), None)
            .await;
        assert!(
            matches!(
                patched,
                Err(ConfigRuntimeError::AdmissionFenceUnavailable(_))
            ),
            "{patched:?}"
        );
        let set = runtime
            .set_under(
                &partial,
                Config {
                    max_tokens: Some(300),
                    ..Config::default()
                },
                None,
            )
            .await;
        assert!(
            matches!(set, Err(ConfigRuntimeError::AdmissionFenceUnavailable(_))),
            "{set:?}"
        );

        assert_eq!(
            std::fs::read(&document).unwrap(),
            before,
            "the document is unchanged"
        );
        assert!(!sidecar.exists(), "no generation was published");
        assert!(!user_root.join("config_state.json").exists());
    }

    /// A stored secret value of the rows below: plain synthetic words, put
    /// together at run time.
    fn stored_secret(n: u8) -> String {
        format!("synthetic stored value {n:02}")
    }

    /// A document that holds a header value of an HTTP MCP server and an
    /// auth profile's inline secret.
    fn document_with_secrets(header: &str, secret: &str) -> String {
        format!(
            "[[tools.mcp_servers]]\nname = \"remote\"\nurl = \"http://synthetic.invalid/mcp\"\n\
             headers = {{ X-Synthetic = \"{header}\" }}\n\n\
             [realm.team.auth.inline]\nprovider = \"openai\"\nauth_method = \"api_key\"\n\
             source = {{ kind = \"inline_secret\", secret = \"{secret}\" }}\n"
        )
    }

    /// A runtime over a document file that holds the two secret values.
    async fn runtime_with_secrets(directory: &Path) -> (ConfigRuntime, PathBuf) {
        let path = directory.join("config.toml");
        tokio::fs::write(
            &path,
            document_with_secrets(&stored_secret(1), &stored_secret(2)),
        )
        .await
        .unwrap();
        let store = Arc::new(crate::config_store::FileConfigStore::new(
            path.clone(),
            *crate::model_profile::test_catalog::TEST_CATALOG,
        ));
        (
            ConfigRuntime::new(store, directory.join("state.json")),
            path,
        )
    }

    /// The header value and the inline secret `config` holds.
    fn secrets_of(config: &Config) -> (String, String) {
        let document = serde_json::to_value(config).unwrap();
        let text = |pointer: &str| {
            document
                .pointer(pointer)
                .and_then(serde_json::Value::as_str)
                .expect("the document holds the place")
                .to_string()
        };
        (
            text("/tools/mcp_servers/0/headers/X-Synthetic"),
            text("/realm/team/auth/inline/source/secret"),
        )
    }

    /// The patch that restates the server list with the marker in place of
    /// the header value.
    fn patch_with_marker() -> ConfigDelta {
        ConfigDelta(json!({"max_tokens": 1024, "tools": {"mcp_servers": [{
            "name": "remote",
            "url": "http://synthetic.invalid/mcp",
            "headers": {"X-Synthetic": crate::CONFIG_SECRET_MARKER},
        }]}}))
    }

    /// A write that carries the marker in place of a stored secret value
    /// commits the stored value: the snapshot it answers holds it, and so
    /// does the document; the marker text is never written. By a full
    /// replace and by a patch.
    #[tokio::test]
    async fn a_write_resolves_the_secret_marker_to_the_stored_value() {
        let temp = tempfile::tempdir().unwrap();
        let (runtime, path) = runtime_with_secrets(temp.path()).await;
        let stored = runtime.get().await.unwrap();
        let expected = (stored_secret(1), stored_secret(2));
        assert_eq!(secrets_of(&stored.config), expected);

        let mut shown = stored.config.clone();
        crate::config_secrets::mask_config_secrets(&mut shown);
        assert_eq!(
            secrets_of(&shown),
            (
                crate::CONFIG_SECRET_MARKER.to_string(),
                crate::CONFIG_SECRET_MARKER.to_string()
            )
        );
        shown.max_tokens = Some(512);
        let after_set = runtime.set(shown, Some(stored.generation)).await.unwrap();
        assert_eq!(after_set.generation, stored.generation + 1);
        assert_eq!(after_set.config.max_tokens, Some(512));
        assert_eq!(secrets_of(&after_set.config), expected);

        let after_patch = runtime.patch(patch_with_marker(), None).await.unwrap();
        assert_eq!(after_patch.config.max_tokens, Some(1024));
        assert_eq!(secrets_of(&after_patch.config), expected);

        assert_eq!(secrets_of(&runtime.get().await.unwrap().config), expected);
        let written = tokio::fs::read_to_string(&path).await.unwrap();
        assert!(written.contains(&stored_secret(1)) && written.contains(&stored_secret(2)));
        assert!(!written.contains(crate::CONFIG_SECRET_MARKER));
    }

    /// The same over a store with no document.
    #[tokio::test]
    async fn a_write_resolves_the_secret_marker_in_a_store_with_no_document() {
        let temp = tempfile::tempdir().unwrap();
        let config: Config =
            toml::from_str(&document_with_secrets(&stored_secret(1), &stored_secret(2))).unwrap();
        let store = Arc::new(MemoryConfigStore::new(
            config,
            *crate::model_profile::test_catalog::TEST_CATALOG,
        ));
        let runtime = ConfigRuntime::new(store, temp.path().join("state.json"));
        let expected = (stored_secret(1), stored_secret(2));
        let mut shown = runtime.get().await.unwrap().config;
        crate::config_secrets::mask_config_secrets(&mut shown);
        let after_set = runtime.set(shown, None).await.unwrap();
        assert_eq!(secrets_of(&after_set.config), expected);
        let after_patch = runtime.patch(patch_with_marker(), None).await.unwrap();
        assert_eq!(secrets_of(&after_patch.config), expected);
        assert_eq!(secrets_of(&runtime.get().await.unwrap().config), expected);
    }

    /// The write resolves the marker against the document as it is stored
    /// when the write commits, under its custody, not as a preview saw it:
    /// a value the host changes in the document after the preview is the
    /// one the write keeps. By a full replace and by a patch.
    #[tokio::test]
    async fn a_write_resolves_the_secret_marker_against_the_document_at_its_commit() {
        let temp = tempfile::tempdir().unwrap();
        let (runtime, path) = runtime_with_secrets(temp.path()).await;
        let mut shown = runtime.get().await.unwrap().config;
        crate::config_secrets::mask_config_secrets(&mut shown);

        let preview = runtime.set_preview(&shown).await.unwrap();
        assert_eq!(
            secrets_of(&preview),
            (stored_secret(1), stored_secret(2)),
            "the preview holds the stored values"
        );
        tokio::fs::write(
            &path,
            document_with_secrets(&stored_secret(3), &stored_secret(4)),
        )
        .await
        .unwrap();
        let after_set = runtime.set(shown, None).await.unwrap();
        assert_eq!(
            secrets_of(&after_set.config),
            (stored_secret(3), stored_secret(4))
        );

        let preview = runtime.patch_preview(&patch_with_marker()).await.unwrap();
        assert_eq!(secrets_of(&preview).0, stored_secret(3));
        let changed = tokio::fs::read_to_string(&path)
            .await
            .unwrap()
            .replace(&stored_secret(3), &stored_secret(5));
        tokio::fs::write(&path, changed).await.unwrap();
        let after_patch = runtime.patch(patch_with_marker(), None).await.unwrap();
        assert_eq!(
            secrets_of(&after_patch.config),
            (stored_secret(5), stored_secret(4))
        );
        let written = tokio::fs::read_to_string(&path).await.unwrap();
        assert!(written.contains(&stored_secret(5)) && !written.contains(&stored_secret(3)));
        assert!(!written.contains(crate::CONFIG_SECRET_MARKER));
    }

    /// A write that carries the marker where the document holds no value
    /// it can stand for is refused as invalid, by the write and by its
    /// preview alike, and moves nothing: the document's bytes and the
    /// generation are as before. By a full replace and by a patch.
    #[tokio::test]
    async fn a_secret_marker_with_no_stored_value_refuses_the_write_and_moves_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let (runtime, path) = runtime_with_secrets(temp.path()).await;
        let before = tokio::fs::read(&path).await.unwrap();
        let stored = runtime.get().await.unwrap();
        let added = json!({
            "name": "added",
            "url": "http://added.synthetic.invalid/mcp",
            "headers": {"X-Synthetic": crate::CONFIG_SECRET_MARKER},
        });
        let mut with_added = stored.config.clone();
        with_added
            .tools
            .mcp_servers
            .push(serde_json::from_value(added.clone()).unwrap());
        let delta = ConfigDelta(json!({"tools": {"mcp_servers": [added]}}));
        let refusals = [
            runtime.set_preview(&with_added).await.map(|_| ()),
            runtime.set(with_added, None).await.map(|_| ()),
            runtime.patch_preview(&delta).await.map(|_| ()),
            runtime.patch(delta, None).await.map(|_| ()),
        ];
        for refusal in refusals {
            let refusal = refusal.expect_err("the marker stands for nothing stored");
            assert!(
                matches!(
                    &refusal,
                    ConfigRuntimeError::Config(ConfigError::Validation(text))
                        if text.contains("the MCP server `added`")
                            && text.contains(crate::CONFIG_SECRET_MARKER)
                ),
                "{refusal}"
            );
        }
        assert_eq!(tokio::fs::read(&path).await.unwrap(), before);
        assert_eq!(
            runtime.get().await.unwrap().generation,
            stored.generation,
            "no generation was published"
        );
    }

    /// The document of the rows above with its inline secret's table left
    /// open: a document that does not parse, broken on the line that holds
    /// a stored value.
    fn document_broken_on_a_secrets_line() -> String {
        let whole = document_with_secrets(&stored_secret(1), &stored_secret(2));
        let broken = whole.replace(
            &format!("secret = \"{}\" }}", stored_secret(2)),
            &format!("secret = \"{}\"", stored_secret(2)),
        );
        assert_ne!(broken, whole);
        broken
    }

    /// What the text of an error about a document must be: it says where
    /// (line and column) and holds no stored value.
    fn assert_names_the_place_and_no_value(text: &str) {
        assert!(
            text.contains("line ") && text.contains(", column "),
            "the error says where: {text}"
        );
        assert!(
            !text.contains("synthetic stored value"),
            "the error holds a stored value"
        );
    }

    /// A stored document that does not parse is refused with an error that
    /// says where the document is broken and what is wrong, and holds no
    /// value of the document, in its text and in its `Debug` form alike:
    /// neither the line the error sits on nor the document. The TOML
    /// reader's own display quotes that line, which is why it is not used.
    #[tokio::test]
    async fn a_stored_document_that_does_not_parse_is_refused_without_its_text() {
        let broken = document_broken_on_a_secrets_line();
        let readers_own = toml::from_str::<Config>(&broken).unwrap_err();
        assert!(
            readers_own.to_string().contains(&stored_secret(2)),
            "the reader's own display quotes the line"
        );
        assert_names_the_place_and_no_value(&crate::redact::toml_error_text(&readers_own));

        for error in [
            ConfigError::from(readers_own),
            Config::from_persisted_toml(&broken).unwrap_err(),
            Config::default().merge_toml_str(&broken).unwrap_err(),
        ] {
            assert!(matches!(error, ConfigError::Parse(_)), "{error}");
            assert_names_the_place_and_no_value(&error.to_string());
            assert!(
                !format!("{error:?}").contains("synthetic stored value"),
                "the error's Debug form holds the document"
            );
        }

        // Through a runtime over the broken document file.
        let temp = tempfile::tempdir().unwrap();
        let (runtime, path) = runtime_with_secrets(temp.path()).await;
        tokio::fs::write(&path, &broken).await.unwrap();
        let refused = runtime.get().await.unwrap_err();
        assert_names_the_place_and_no_value(&refused.to_string());
        assert!(!format!("{refused:?}").contains("synthetic stored value"));

        // The editing reader's error over the same text.
        let editing = broken
            .parse::<toml_edit::DocumentMut>()
            .expect_err("the editing reader refuses it too");
        assert!(editing.to_string().contains(&stored_secret(2)));
        assert_names_the_place_and_no_value(&crate::config_document::edit_error_text(
            &editing, &broken,
        ));
    }

    /// A patch whose document would no longer load is refused with an
    /// error that says where and what, and holds no value of the stored
    /// document: an unknown kind of source written beside a stored inline
    /// secret, on the secret's line. By the preview and by the write;
    /// nothing is written.
    #[tokio::test]
    async fn a_patch_whose_document_does_not_load_is_refused_without_a_stored_value() {
        let temp = tempfile::tempdir().unwrap();
        let (runtime, path) = runtime_with_secrets(temp.path()).await;
        let before = tokio::fs::read(&path).await.unwrap();
        let delta = ConfigDelta(json!({"realm": {"team": {"auth": {"inline": {
            "source": {"kind": "no_such_kind"},
        }}}}}));
        for refused in [
            runtime.patch_preview(&delta).await.map(|_| ()),
            runtime.patch(delta, None).await.map(|_| ()),
        ] {
            let refused = refused.expect_err("the patched document does not load");
            assert!(
                matches!(&refused, ConfigRuntimeError::Config(ConfigError::Json(_))),
                "{refused}"
            );
            let text = refused.to_string();
            assert_names_the_place_and_no_value(&text);
            assert!(
                text.contains("unknown variant, expected") && !text.contains("no_such_kind"),
                "the error says what, without the value: {text}"
            );
        }
        assert_eq!(tokio::fs::read(&path).await.unwrap(), before);
    }

    /// An error about a document renders no unexpected value: where a
    /// value has another type than the schema expects, or is no variant,
    /// the error keeps the kind of the value and what was expected, and
    /// holds no byte of the value. A string where a table is expected, a
    /// string where a number is expected and a string as an unknown
    /// variant; in a stored document and in the document a patch would
    /// write. The name of an unknown field is still named.
    #[tokio::test]
    async fn an_error_about_a_document_renders_no_unexpected_value() {
        let value = stored_secret(7);
        let profile = |source: &str| {
            format!(
                "[realm.team.auth.inline]\nprovider = \"openai\"\nauth_method = \"api_key\"\n\
                 source = {source}\n"
            )
        };
        let no_byte_of_the_value = |text: &str, says: &str| {
            assert!(text.contains(says), "`{says}` is not in: {text}");
            assert!(
                text.contains("line ") && text.contains(", column "),
                "the error says where: {text}"
            );
            assert!(
                !text.contains("synthetic") && !text.contains("stored value"),
                "the error holds the value"
            );
        };
        for (document, says) in [
            (
                profile(&format!("\"{value}\"")),
                "invalid type: string, expected",
            ),
            (
                profile(&format!(
                    "{{ kind = \"command\", program = \"/usr/bin/true\", \
                     timeout_ms = \"{value}\" }}"
                )),
                "invalid type: string, expected",
            ),
            (
                profile(&format!("{{ kind = \"{value}\" }}")),
                "unknown variant, expected",
            ),
        ] {
            let error = Config::from_persisted_toml(&document).unwrap_err();
            no_byte_of_the_value(&error.to_string(), says);
            assert!(!format!("{error:?}").contains("stored value"));
        }

        let temp = tempfile::tempdir().unwrap();
        let (runtime, _path) = runtime_with_secrets(temp.path()).await;
        for (source, says) in [
            (json!(value), "invalid type: string, expected"),
            (
                json!({"kind": "command", "program": "/usr/bin/true", "timeout_ms": value}),
                "invalid type: string, expected",
            ),
            (json!({"kind": value}), "unknown variant, expected"),
        ] {
            let delta = ConfigDelta(json!({"realm": {"team": {"auth": {"inline": {
                "source": source,
            }}}}}));
            let refused = runtime.patch_preview(&delta).await.unwrap_err();
            no_byte_of_the_value(&refused.to_string(), says);
        }

        // A key's name is what the caller needs: it stays.
        let unknown_field = Config::from_persisted_toml(
            "[self_hosted.servers.local]\nbearer_token_env = \"OLLAMA_TOKEN\"\n",
        )
        .unwrap_err();
        assert!(
            unknown_field.to_string().contains("bearer_token_env"),
            "{unknown_field}"
        );
    }

    /// The text of a config parse error, word for word, for a document
    /// with a string where a number is expected: one line with the line and
    /// column, the path of keys, the kind of the value and what was
    /// expected. The parser's own display, which the text used to carry,
    /// holds the document's line and the value.
    #[test]
    fn the_text_of_a_config_parse_error_is_one_line_with_the_place() {
        let own = toml::from_str::<Config>("[agent]\nmax_turns = \"ten\"\n").unwrap_err();
        assert_eq!(
            own.to_string(),
            "TOML parse error at line 2, column 13\n  |\n2 | max_turns = \"ten\"\n  |             \
             ^^^^^\ninvalid type: string \"ten\", expected u32\n"
        );
        assert_eq!(
            crate::config_document::invalid_patched_document(&own).to_string(),
            "JSON error: the patched config document is invalid: line 2, column 13, in \
             `agent.max_turns`: invalid type: string, expected u32"
        );
        assert_eq!(
            ConfigError::from(own).to_string(),
            "Parse error: line 2, column 13, in `agent.max_turns`: invalid type: string, \
             expected u32"
        );
    }

    /// The envelope a configuration API answers shows the marker in place
    /// of every stored secret value; the snapshot it is made from keeps the
    /// values for the callers in the process.
    #[tokio::test]
    async fn the_envelope_shows_the_marker_and_the_snapshot_keeps_the_values() {
        let temp = tempfile::tempdir().unwrap();
        let (runtime, _path) = runtime_with_secrets(temp.path()).await;
        let snapshot = runtime.get().await.unwrap();
        assert_eq!(
            secrets_of(&snapshot.config),
            (stored_secret(1), stored_secret(2))
        );
        for envelope in [
            ConfigEnvelope::from_snapshot(snapshot.clone(), ConfigEnvelopePolicy::Public),
            ConfigEnvelope::from_snapshot(snapshot.clone(), ConfigEnvelopePolicy::Diagnostic),
            ConfigEnvelope::from(snapshot),
        ] {
            assert_eq!(
                secrets_of(&envelope.config),
                (
                    crate::CONFIG_SECRET_MARKER.to_string(),
                    crate::CONFIG_SECRET_MARKER.to_string()
                )
            );
            assert!(
                !serde_json::to_string(&envelope)
                    .unwrap()
                    .contains("synthetic stored value")
            );
        }
    }
}
