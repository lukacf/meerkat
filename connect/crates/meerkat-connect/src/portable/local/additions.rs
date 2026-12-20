//! Ordered file pins for one team selection. Previewing the pins requires no
//! claim. Startup checks them again under Meta's claim. A pin grants no access.

use super::{ContentDigest, DeclarationError, Result};
use meerkat_mob::{MobDefinition, MobDefinitionSnapshot, MobStorage};
use meerkat_mobkit::{
    mob_composition_manifest::{
        MobStorageProvenance, persistent_mob_storage, verify_before_resume,
    },
    mob_handle_runtime::auto_mark_declared_resume_overrides,
    spec_update_ceremony::{SpecUpdateReceipt, commit_spec_update, propose_spec_update},
    storage_layout::EVENT_LOG_DB_FILE_NAME,
};
use std::collections::BTreeSet;
use std::{num::NonZeroU64, path::Path};
use toolkit_store::{
    AdmissionOutcome, AdmissionRequest, RecordData, StoreError, StoreKey, StoredRecord,
    ToolkitStore, Transition,
};
use uuid::Uuid;

const SCHEMA: &str = "portable-team-additions";
const INVALID: &str = "invalid stored destination file pins";
const CONFLICT: &str = "destination file pins changed during startup";
const UNKNOWN: &str =
    "destination pin write outcome is unknown. Inspect the selection store before retrying.";

fn key(generation: Uuid) -> StoreKey {
    StoreKey {
        realm: "local".into(),
        owner: SCHEMA.into(),
        id: generation.to_string(),
    }
}

fn encode(generation: Uuid, revision: u64, digests: &[ContentDigest]) -> RecordData {
    // Bind the store revision into the checksum. One append can add many
    // files, so the list length alone cannot detect a replayed record.
    RecordData {
        schema: SCHEMA.into(),
        version: 1,
        body: serde_json::json!({
            "generation": generation, "revision": revision, "digests": digests
        }),
    }
}

fn distinct(digests: &[ContentDigest]) -> bool {
    digests.iter().collect::<BTreeSet<_>>().len() == digests.len()
}

fn decode(generation: Uuid, record: &StoredRecord) -> Result<Vec<ContentDigest>> {
    let digests: Vec<ContentDigest> =
        serde_json::from_value(record.data.body["digests"].clone()).map_err(|_| INVALID)?;
    if record.key != key(generation)
        || record.revision == 0
        || record.revision > digests.len() as u64
        || !distinct(&digests)
        || record.data != encode(generation, record.revision, &digests)
        || record.data.digest().map_err(|_| INVALID)? != record.content_digest
    {
        return Err(INVALID.into());
    }
    Ok(digests)
}

fn write_error(error: StoreError) -> &'static str {
    match error {
        StoreError::Conflict | StoreError::AdmissionConflict | StoreError::AlreadyExists => {
            CONFLICT
        }
        _ => UNKNOWN,
    }
}

// Connect pins the exact input bytes. Only Meta's declared update can
// change a running team's definition. Verify the complete predecessor before
// accepting an append. An interruption after pinning leaves the same inputs
// eligible for explicit retry at the original epoch.
pub(super) struct Update {
    pub storage: MobStorage,
    pub provenance: MobStorageProvenance,
    pub receipt: SpecUpdateReceipt,
}

async fn snapshot(path: &Path) -> Result<Option<MobDefinitionSnapshot>> {
    if path.try_exists()? {
        Ok(MobStorage::read_definition_snapshot(path).await?)
    } else {
        Ok(None)
    }
}

fn desired_definition(supplied: &MobDefinition) -> MobDefinition {
    let mut desired = supplied.clone();
    auto_mark_declared_resume_overrides(&mut desired);
    desired
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReadMode {
    Fixed,
    #[cfg(feature = "colony-host")]
    Live,
    #[cfg(feature = "colony-host")]
    LiveAccounts,
}

impl ReadMode {
    // Never infer a mode from a tool name or the launcher. Compare the
    // complete declaration, including Meta's normal resume overrides.
    fn matching(
        stored: &MobDefinition,
        supplied: &MobDefinition,
        _team: &super::PortableTeam,
    ) -> Option<Self> {
        if stored == &desired_definition(supplied) {
            return Some(Self::Fixed);
        }
        #[cfg(feature = "colony-host")]
        {
            let mut reserved = supplied.clone();
            super::super::host::reserve_live(&mut reserved, &_team.roster).ok()?;
            if stored == &desired_definition(&reserved) {
                return Some(Self::Live);
            }
            super::super::host::reserve_accounts(&mut reserved, &_team.roster).ok()?;
            if stored == &desired_definition(&reserved) {
                return Some(Self::LiveAccounts);
            }
        }
        None
    }
}

/// Read-only assessment of the selected generation. A pinned addition that
/// did not reach Meta must be reviewed again before any later change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdditionReview {
    pub epoch: NonZeroU64,
    pub retry_last: bool,
    /// A live addition changes the available scopes without changing Meta's
    /// definition epoch. Compare both before staging reviewed software.
    #[cfg(feature = "colony-host")]
    pub live_revision: usize,
}

/// Keeps Meta's generation claim alive for a reviewed local operation.
/// Drop this guard before opening or declaring a deployment.
pub struct ClaimedAdditionReview {
    pub revision: AdditionReview,
    /// Validated bindings as of this claim. Keep private call arguments on
    /// the destination. Stopped review never exposes a writable catalog.
    #[cfg(feature = "colony-host")]
    pub live_reads: Vec<serde_json::Value>,
    _claim: Box<meerkat_mobkit::UnifiedRuntimeBuilder>,
}

impl super::LocalDeployment<'_> {
    // An interrupted declaration can leave a pin one file ahead of Meta.
    // In that case only its predecessor can establish the generation's mode.
    fn committed_mode(
        &self,
        stored: &MobDefinition,
        team: &super::PortableTeam,
        current: &MobDefinition,
        preview: Option<std::sync::Arc<dyn meerkat_mcp::McpAuthResolver>>,
    ) -> Result<(ReadMode, bool)> {
        if let Some(mode) = ReadMode::matching(stored, current, team) {
            return Ok((mode, false));
        }
        let prefix = self.additions.len().checked_sub(1).ok_or(CONFLICT)?;
        let prior = self.prefix_definition(prefix, preview, ReadMode::Fixed)?;
        let mode = ReadMode::matching(stored, &prior, team).ok_or(CONFLICT)?;
        Ok((mode, true))
    }

    pub(super) async fn read_mode(
        &self,
        state: &Path,
        team: &super::PortableTeam,
        current: &MobDefinition,
        preview: Option<std::sync::Arc<dyn meerkat_mcp::McpAuthResolver>>,
        resume: bool,
        requires_commit: bool,
    ) -> Result<ReadMode> {
        let Some(snapshot) = snapshot(&state.join(EVENT_LOG_DB_FILE_NAME)).await? else {
            if resume || requires_commit {
                return Err("no existing team definition at this destination".into());
            }
            return Ok(self.initial_mode);
        };
        let (mode, pending) = self.committed_mode(snapshot.definition(), team, current, preview)?;
        if pending && resume {
            return Err("selection lacks a matching committed team definition".into());
        }
        Ok(mode)
    }

    /// Observe a stopped team's stored definition under Meta's exclusive
    /// generation claim. No definition yet means the initial build is pending.
    /// This does not approve a change. Recheck the same selection and epoch
    /// at declaration through [super::Start::Append].
    pub async fn addition_review(
        &self,
        root: &Path,
        expected: &super::TeamSelection,
        preview: impl FnOnce() -> Result<std::sync::Arc<dyn meerkat_mcp::McpAuthResolver>>,
    ) -> Result<Option<AdditionReview>> {
        Ok(self
            .claim_addition_review(root, expected, preview)
            .await?
            .map(|claim| claim.revision))
    }

    /// Like [Self::addition_review], retaining exclusive access to the stopped
    /// generation while the caller stages reviewed software for it.
    pub async fn claim_addition_review(
        &self,
        root: &Path,
        expected: &super::TeamSelection,
        preview: impl FnOnce() -> Result<std::sync::Arc<dyn meerkat_mcp::McpAuthResolver>>,
    ) -> Result<Option<ClaimedAdditionReview>> {
        let directory = self.directory(root);
        let store = super::selected_store(&directory)?.ok_or(CONFLICT)?;
        let selector = super::TeamSelector::new(&store, "local", self.project)?;
        if &expected.active != self.team.digest
            || selector.current().await?.as_ref() != Some(expected)
        {
            return Err(CONFLICT.into());
        }
        let state = directory.join(expected.generation.to_string());
        match state.symlink_metadata() {
            Ok(meta) if meta.is_dir() => (),
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound && self.additions.is_empty() =>
            {
                return Ok(None);
            }
            _ => return Err("invalid selected generation directory".into()),
        }
        let state = std::fs::canonicalize(state)?;
        let _claim = super::UnifiedRuntime::builder()
            .session_identity_config_root(&state)
            .persistent_state(&state)
            .continuity_from_state_dir(&state)
            .await?;
        let pins = self
            .additions
            .iter()
            .map(|file| file.digest.clone())
            .collect::<Vec<_>>();
        verify_pins(&store, expected.generation, &pins).await?;
        let Some(snapshot) = snapshot(&state.join(EVENT_LOG_DB_FILE_NAME)).await? else {
            if !pins.is_empty() {
                return Err("No committed team definition for the stored read additions.".into());
            }
            return Ok(None);
        };
        let preview = (!self.records.http_reads().is_empty())
            .then(preview)
            .transpose()?;
        let team = self.prefix(pins.len())?.0;
        let current = self.prefix_definition(pins.len(), preview.clone(), ReadMode::Fixed)?;
        let (_mode, retry_last) =
            self.committed_mode(snapshot.definition(), &team, &current, preview)?;
        #[cfg(feature = "colony-host")]
        let (live_revision, live_reads) = match _mode {
            ReadMode::Fixed => (0, Vec::new()),
            ReadMode::Live | ReadMode::LiveAccounts => {
                let live = self
                    .open_live(&store, expected.generation, &team, _mode)
                    .await?;
                (live.revision(), live.rows())
            }
        };
        if selector.current().await?.as_ref() != Some(expected) {
            return Err(CONFLICT.into());
        }
        Ok(Some(ClaimedAdditionReview {
            revision: AdditionReview {
                epoch: NonZeroU64::new(snapshot.epoch()).ok_or(CONFLICT)?,
                retry_last,
                #[cfg(feature = "colony-host")]
                live_revision,
            },
            #[cfg(feature = "colony-host")]
            live_reads,
            _claim: Box::new(_claim),
        }))
    }
}

// Selection can precede the first Meta build, even with no additions. Resume
// must neither finish that first build nor retry a pending declaration.
pub(super) async fn verify_resume(state: &Path, supplied: &MobDefinition) -> Result<()> {
    let path = state.join(EVENT_LOG_DB_FILE_NAME);
    match snapshot(&path).await? {
        Some(stored) if stored.definition() == &desired_definition(supplied) => Ok(()),
        _ => Err("selection lacks a matching committed team definition".into()),
    }
}

pub(super) enum Change {
    Open,
    Reopen,
    Append(NonZeroU64),
}

impl Change {
    pub(super) fn new(apply_at: Option<NonZeroU64>, extended: bool) -> Self {
        match apply_at {
            Some(epoch) => Self::Append(epoch),
            None if extended => Self::Reopen,
            None => Self::Open,
        }
    }
}

pub(super) async fn configure(
    store: &dyn ToolkitStore,
    generation: Uuid,
    digests: &[ContentDigest],
    state: &Path,
    supplied: &MobDefinition,
    change: Change,
    previous: impl FnOnce(usize) -> Result<MobDefinition>,
) -> Result<Option<Update>> {
    let pins = existing(store, generation, digests).await?;
    let old_len = pins.as_ref().map_or(0, |(_, old)| old.len());
    if digests.is_empty() {
        return Ok(None);
    }
    let path = state.join(EVENT_LOG_DB_FILE_NAME);
    let Some(snapshot) = snapshot(&path).await? else {
        if !matches!(change, Change::Open) {
            return Err("no existing team definition at this destination".into());
        }
        pin(store, generation, digests).await?;
        return Ok(None);
    };
    let desired = desired_definition(supplied);
    if snapshot.definition() == &desired {
        if old_len != digests.len() {
            return Err("stored team already has these gates without matching file pins".into());
        }
        if matches!(change, Change::Append(_)) {
            return Err(DeclarationError::AlreadyApplied.into());
        }
        return Ok(None);
    }
    // One additional file may bind many reads in a single declaration.
    let prefix = digests.len() - 1;
    if old_len < prefix {
        return Err("append one file per definition update".into());
    }
    let mut prior = previous(prefix)?;
    auto_mark_declared_resume_overrides(&mut prior);
    verify_before_resume(&path, snapshot.definition(), &prior)?;
    let (storage, provenance) = persistent_mob_storage(path)?;
    let proposal = propose_spec_update(&storage, &desired).await?;
    let epoch = snapshot.epoch();
    if proposal.observed_revision() != epoch {
        return Err("the stored definition changed during review".into());
    }
    if !matches!(change, Change::Append(requested) if requested.get() == epoch) {
        return Err(DeclarationError::Review {
            fields: proposal.diverged_fields().to_vec(),
            epoch,
        }
        .into());
    }
    pin(store, generation, digests).await?;
    let receipt = commit_spec_update(&storage, proposal).await?;
    Ok(Some(Update {
        storage,
        provenance,
        receipt,
    }))
}

async fn read(
    store: &dyn ToolkitStore,
    generation: Uuid,
) -> Result<Option<(StoredRecord, Vec<ContentDigest>)>> {
    store.capabilities().require_durable_contract()?;
    if generation.is_nil() {
        return Err("missing team selection generation".into());
    }
    let Some(record) = store.get(&key(generation)).await? else {
        return Ok(None);
    };
    let prior = decode(generation, &record)?;
    Ok(Some((record, prior)))
}

pub(super) async fn pinned(
    store: &dyn ToolkitStore,
    generation: Uuid,
) -> Result<Vec<ContentDigest>> {
    Ok(read(store, generation)
        .await?
        .map(|(_, pins)| pins)
        .unwrap_or_default())
}

pub(super) async fn verify_pins(
    store: &dyn ToolkitStore,
    generation: Uuid,
    digests: &[ContentDigest],
) -> Result<()> {
    if pinned(store, generation).await? != digests {
        return Err(CONFLICT.into());
    }
    Ok(())
}

pub(super) async fn existing(
    store: &dyn ToolkitStore,
    generation: Uuid,
    digests: &[ContentDigest],
) -> Result<Option<(StoredRecord, Vec<ContentDigest>)>> {
    if !distinct(digests) {
        return Err("duplicate destination file digest".into());
    }
    let current = read(store, generation).await?;
    if current
        .as_ref()
        .is_some_and(|(_, prior)| !digests.starts_with(prior))
    {
        return Err("supply all previously pinned destination files unchanged and in order before new files".into());
    }
    Ok(current)
}

async fn pin(store: &dyn ToolkitStore, generation: Uuid, digests: &[ContentDigest]) -> Result<()> {
    let old = existing(store, generation, digests).await?;
    if digests.len() == old.as_ref().map_or(0, |(_, prior)| prior.len()) {
        return Ok(());
    }
    append(store, generation, old.map(|(record, _)| record), digests).await
}

async fn append(
    store: &dyn ToolkitStore,
    generation: Uuid,
    current: Option<StoredRecord>,
    digests: &[ContentDigest],
) -> Result<()> {
    let key = key(generation);
    let revision = current
        .as_ref()
        .map_or(0, |r| r.revision)
        .checked_add(1)
        .ok_or(INVALID)?;
    let data = encode(generation, revision, digests);
    data.validate()?;
    let written = if let Some(prior) = current {
        store
            .compare_and_swap(Transition {
                key,
                expected_revision: prior.revision,
                expected_digest: Some(prior.content_digest),
                claim: None,
                data,
                events: vec![],
                effects: vec![],
            })
            .await
            .map_err(write_error)?
    } else {
        match store
            .admit(AdmissionRequest {
                admission_key: key.id.clone(),
                key,
                data,
                events: vec![],
                effects: vec![],
            })
            .await
            .map_err(write_error)?
        {
            AdmissionOutcome::Created(record) => record,
            AdmissionOutcome::Existing(_) => return Err(CONFLICT.into()),
        }
    };
    if written.revision != revision || decode(generation, &written).ok().as_deref() != Some(digests)
    {
        return Err(UNKNOWN.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use toolkit_store::SqliteStore;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn addition_observation_separates_first_launch_from_an_interrupted_declaration()
    -> Result<()> {
        interrupted_declaration(ReadMode::Fixed).await
    }

    #[cfg(feature = "colony-host")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stopped_retry_preserves_live_gates_without_a_browser_flag() -> Result<()> {
        interrupted_declaration(ReadMode::Live).await
    }

    async fn interrupted_declaration(mode: ReadMode) -> Result<()> {
        use super::super::{LocalDeployment, ReviewedFile, Start};
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        // The supervisor name is process-wide. Concurrent profiles must
        // not share the same project even with independent stores.
        let project = if mode == ReadMode::Fixed {
            "observe-interrupted-service"
        } else {
            "observe-interrupted-live"
        };
        let data = [
            include_str!("../../../tests/fixtures/portable/team.json"),
            include_str!("../../../examples/portable_team/launch-brief.history.json"),
            include_str!("../../../examples/portable_team/launch-brief.decision.json"),
        ]
        .map(|text| text.replace("launch-brief", project));
        let [design, base, addition] = data.each_ref().map(String::as_bytes);
        let [team, history, extra] = [design, base, addition].map(ContentDigest::of_bytes);
        let deployment = |append: bool| {
            LocalDeployment::with_public_reads(
                project,
                ReviewedFile::new(design, &team).unwrap(),
                Some(ReviewedFile::new(base, &history).unwrap()),
                append.then(|| ReviewedFile::new(addition, &extra).unwrap()),
                |_, _| true,
                None,
            )
        };
        let local =
            Box::pin(deployment(false)?.prepare(root, Start::Open, |_| panic!("snapshot only")))
                .await?;
        let selected = local.selection.clone();
        drop(local);
        assert_eq!(
            Box::pin(
                deployment(false)?.addition_review(root, &selected, || panic!("snapshot only"))
            )
            .await?,
            None
        );
        let first = match mode {
            ReadMode::Fixed => deployment(false)?,
            #[cfg(feature = "colony-host")]
            ReadMode::Live => LocalDeployment::new(
                project,
                ReviewedFile::new(design, &team)?,
                Some(ReviewedFile::new(base, &history)?),
                [],
                |_, _| true,
            )?
            .with_live_reads(),
            #[cfg(feature = "colony-host")]
            ReadMode::LiveAccounts => unreachable!("snapshot-only fixture"),
        };
        let initial =
            Box::pin(first.open_reviewed(root, Some(&selected), |_| panic!("snapshot only")))
                .await?;
        #[cfg(feature = "colony-host")]
        assert!(initial.live_reads.is_none());
        let runtime = Box::pin(initial.prepared.builder.build()).await?;
        assert!(Box::pin(runtime.shutdown()).await.cleanup_completed());
        drop(runtime);
        let observed = Box::pin(
            deployment(false)?.addition_review(root, &selected, || panic!("snapshot only")),
        )
        .await?
        .unwrap();
        assert!(!observed.retry_last);
        let store = deployment(false)?.open_selection_store(root)?;
        pin(&store, selected.generation, std::slice::from_ref(&extra)).await?;
        assert!(
            Box::pin(
                deployment(false)?.addition_review(root, &selected, || panic!("snapshot only"))
            )
            .await
            .is_err()
        );
        let interrupted = Box::pin(
            deployment(true)?.addition_review(root, &selected, || panic!("snapshot only")),
        )
        .await?
        .unwrap();
        assert!(interrupted.retry_last);
        assert_eq!(interrupted.epoch, observed.epoch);
        assert!(
            Box::pin(
                deployment(true)?.resume_selected(root, &selected, |_| panic!("snapshot only"))
            )
            .await
            .is_err()
        );
        let retry = Start::Append {
            epoch: interrupted.epoch,
            expected: Some(&selected),
        };
        let applied =
            Box::pin(deployment(true)?.prepare(root, retry, |_| panic!("snapshot only"))).await?;
        assert!(applied.update.is_some());
        #[cfg(feature = "colony-host")]
        assert_eq!(applied.live_reads.is_some(), mode == ReadMode::Live);
        drop(applied);
        let current = Box::pin(
            deployment(true)?.addition_review(root, &selected, || panic!("snapshot only")),
        )
        .await?
        .unwrap();
        assert!(!current.retry_last);
        assert!(current.epoch > observed.epoch);
        let resumed = Box::pin(
            deployment(true)?.resume_selected(root, &selected, |_| panic!("snapshot only")),
        )
        .await?;
        #[cfg(feature = "colony-host")]
        assert_eq!(resumed.live_reads.is_some(), mode == ReadMode::Live);
        assert!(resumed.update.is_none());
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn extension_requires_a_stopped_committed_team_and_replays_exact_prefixes() -> Result<()>
    {
        use super::super::{LocalDeployment, ReviewedFile, Start, pinned_additions};
        use serde_json::{Value, json};

        let temp = tempfile::tempdir()?;
        let root = &temp.path().join("host");
        let project = "extend-stopped";
        let mut team: Value = serde_json::from_str(
            &include_str!("../../../tests/fixtures/portable/team.json")
                .replace("launch-brief", project),
        )?;
        // No startup sources or optional reads on the original deployment.
        team["requirements"]["needs"] = json!([]);
        team["requirements"]["may_request"] = json!([]);
        let design = serde_json::to_vec(&team)?;
        let digest = ContentDigest::of_bytes(&design);
        let files = ["one", "two"].map(|resource| {
            let scope = json!({"member":"researcher:main", "operation":"documents.read",
                "resource":resource, "purpose":"fact-check"});
            let mut row = scope.clone();
            row["operator_reviewed"] = json!(true);
            row["tool"] = json!(format!("read_{resource}"));
            row["description"] = json!("Verified text excerpt");
            row["data"] = json!({"text":"Reviewed data"});
            serde_json::to_vec(&json!({"local_read_v1":scope,
                "source":{"project":project,"snapshots":[row]}}))
            .unwrap()
        });
        let pins = files.each_ref().map(|bytes| ContentDigest::of_bytes(bytes));
        let deployment = |count: usize| {
            LocalDeployment::new(
                project,
                ReviewedFile::new(&design, &digest).unwrap(),
                None,
                files
                    .iter()
                    .zip(&pins)
                    .take(count)
                    .map(|(bytes, pin)| ReviewedFile::new(bytes, pin).unwrap()),
                |_, _| true,
            )
        };
        let open = |count| {
            deployment(count)
                .unwrap()
                .prepare(root, Start::Open, |_| panic!("snapshot only"))
        };
        assert!(Box::pin(open(1)).await.is_err());
        assert!(!root.exists());
        let pending = Box::pin(open(0)).await?;
        let selected = pending.selection.clone();
        let state = pending.generation_dir.clone();
        drop(pending);
        assert!(Box::pin(open(1)).await.is_err());
        let observed = || pinned_additions(root, project, &digest, None);
        assert_eq!(observed().await?, Some((selected.clone(), vec![])));

        let initial = Box::pin(open(0)).await?;
        let runtime = Box::pin(initial.prepared.builder.build()).await?;
        assert!(Box::pin(open(1)).await.is_err());
        assert!(Box::pin(runtime.shutdown()).await.cleanup_completed());
        drop(runtime);
        let review = async |count| {
            deployment(count)?
                .addition_review(root, &selected, || panic!("snapshot only"))
                .await
        };
        let epoch = Box::pin(review(0)).await?.unwrap().epoch;
        let append = |count, epoch| {
            deployment(count).unwrap().prepare(
                root,
                Start::Append {
                    epoch,
                    expected: Some(&selected),
                },
                |_| panic!("snapshot only"),
            )
        };
        assert!(Box::pin(append(2, epoch)).await.is_err());
        assert!(
            Box::pin(append(1, epoch.checked_add(1).unwrap()))
                .await
                .is_err()
        );
        assert!(Box::pin(open(1)).await.is_err());
        assert_eq!(observed().await?, Some((selected.clone(), vec![])));

        // Recover the exact wrapper after interruption between pin and commit.
        let store = deployment(0)?.open_selection_store(root)?;
        pin(&store, selected.generation, &pins[..1]).await?;
        let pending = Box::pin(review(1)).await?.unwrap();
        assert!(pending.retry_last);
        assert_eq!(pending.epoch, epoch);
        let first = Box::pin(append(1, epoch)).await?;
        assert!(first.update.is_some());
        assert_eq!(first.prepared.optional_reads.len(), 1);
        drop(first);
        let next = Box::pin(review(1)).await?.unwrap();
        assert!(!next.retry_last);
        assert!(next.epoch > epoch);
        assert!(Box::pin(append(2, epoch)).await.is_err());
        let second = Box::pin(append(2, next.epoch)).await?;
        assert!(second.update.is_some());
        assert_eq!(second.selection, selected);
        drop(second);
        assert_eq!(observed().await?, Some((selected.clone(), pins.to_vec())));
        assert!(Box::pin(open(1)).await.is_err());
        let resumed =
            Box::pin(deployment(2)?.resume_selected(root, &selected, |_| panic!("snapshot only")))
                .await?;
        assert_eq!(resumed.generation_dir, state);
        assert_eq!(resumed.selection.active, digest);
        assert_eq!(resumed.prepared.optional_reads.len(), 2);
        assert!(resumed.update.is_none());
        Ok(())
    }

    fn files() -> [ContentDigest; 3] {
        [b"a", b"b", b"c"].map(|bytes| ContentDigest::of_bytes(bytes))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pinned_inputs_after_interruption_require_the_original_definition_and_explicit_update()
    {
        use meerkat_mobkit::UnifiedRuntime;
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("team");
        let path = temp.path().join("selection.sqlite");
        let generation = Uuid::new_v4();
        let pins = &files()[..1];
        let prior = MobDefinition::from_toml(
            "[mob]\nid = \"brief\"\n[profiles.writer]\nmodel = \"gpt-5.4\"",
        )
        .unwrap();
        let mut desired = prior.clone();
        desired
            .profiles
            .values_mut()
            .next()
            .unwrap()
            .as_inline_mut()
            .unwrap()
            .tools
            .grant_gated
            .tools
            .insert("document");
        let runtime = Box::pin(
            UnifiedRuntime::builder()
                .definition(prior.clone())
                .persistent_state(&state)
                .build(),
        )
        .await
        .unwrap();
        assert!(Box::pin(runtime.shutdown()).await.cleanup_completed());
        drop(runtime);
        {
            let store = SqliteStore::open(&path).unwrap();
            // Simulate a process exit between accepting the bytes and declaring the update.
            pin(&store, generation, pins).await.unwrap();
        }
        let store = SqliteStore::open_existing(&path).unwrap();
        assert_eq!(pinned(&store, generation).await.unwrap(), pins);
        assert!(verify_resume(&state, &desired).await.is_err());
        let retry = |at, old: MobDefinition| {
            configure(
                &store,
                generation,
                pins,
                &state,
                &desired,
                Change::new(at, false),
                move |_| Ok(old),
            )
        };
        assert!(retry(None, prior.clone()).await.is_err());
        assert!(retry(NonZeroU64::new(2), prior.clone()).await.is_err());
        assert!(retry(NonZeroU64::new(1), desired.clone()).await.is_err());
        assert!(
            retry(NonZeroU64::new(1), prior.clone())
                .await
                .unwrap()
                .is_some()
        );
        assert!(retry(None, prior.clone()).await.unwrap().is_none());
        verify_resume(&state, &desired).await.unwrap();
        assert!(retry(NonZeroU64::new(1), prior).await.is_err());
        let snapshot = MobStorage::read_definition_snapshot(state.join(EVENT_LOG_DB_FILE_NAME))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(snapshot.epoch(), 2);
        auto_mark_declared_resume_overrides(&mut desired);
        assert_eq!(snapshot.definition(), &desired);
    }

    #[tokio::test]
    async fn reopen_allows_only_the_same_ordered_prefix_and_preserves_noops() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("selection.sqlite");
        let id = Uuid::new_v4();
        let pins = files();
        let first = {
            let store = SqliteStore::open(&path).unwrap();
            pin(&store, id, &[]).await.unwrap();
            assert!(pin(&store, Uuid::nil(), &pins).await.is_err());
            assert!(
                pin(&store, id, &[pins[0].clone(), pins[0].clone()])
                    .await
                    .is_err()
            );
            assert!(store.get(&key(id)).await.unwrap().is_none());
            pin(&store, id, &pins[..2]).await.unwrap();
            store.get(&key(id)).await.unwrap().unwrap()
        };
        let store = SqliteStore::open_existing(&path).unwrap();
        pin(&store, id, &pins[..2]).await.unwrap();
        verify_pins(&store, id, &pins[..2]).await.unwrap();
        assert!(verify_pins(&store, id, &pins).await.is_err());
        let reordered = [pins[1].clone(), pins[0].clone()];
        let changed = [pins[0].clone(), pins[2].clone()];
        for invalid in [&pins[..0], &pins[..1], &reordered, &changed] {
            assert!(verify_pins(&store, id, invalid).await.is_err());
            assert!(pin(&store, id, invalid).await.is_err());
        }
        assert_eq!(store.get(&key(id)).await.unwrap().unwrap(), first);
        pin(&store, id, &pins).await.unwrap();
        let other = Uuid::new_v4();
        pin(&store, other, &reordered).await.unwrap();
        assert_eq!(pinned(&store, other).await.unwrap(), reordered);
        assert_eq!(pinned(&store, id).await.unwrap(), pins);
        let saved = store.get(&key(id)).await.unwrap().unwrap();
        assert_eq!(saved.revision, 2);
        assert_eq!(decode(id, &saved).unwrap(), pins);
    }

    #[tokio::test]
    async fn stale_admissions_and_transitions_cannot_replace_a_winner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("selection.sqlite");
        let left = SqliteStore::open(&path).unwrap();
        let right = SqliteStore::open_existing(&path).unwrap();
        let id = Uuid::new_v4();
        let pins = files();
        pin(&left, id, &pins[..1]).await.unwrap();
        for attempted in [&pins[..1], &pins[..2]] {
            assert_eq!(
                append(&right, id, None, attempted)
                    .await
                    .unwrap_err()
                    .to_string(),
                CONFLICT
            );
        }
        let prior = right.get(&key(id)).await.unwrap();
        let mut wrong_digest = prior.clone().unwrap();
        wrong_digest.content_digest = pins[2].to_string();
        assert_eq!(
            append(&right, id, Some(wrong_digest), &pins[..2])
                .await
                .unwrap_err()
                .to_string(),
            CONFLICT
        );
        pin(&left, id, &pins[..2]).await.unwrap();
        let rival = [pins[0].clone(), pins[2].clone()];
        assert_eq!(
            append(&right, id, prior, &rival)
                .await
                .unwrap_err()
                .to_string(),
            CONFLICT
        );
        let winner = right.get(&key(id)).await.unwrap().unwrap();
        assert_eq!(decode(id, &winner).unwrap(), pins[..2]);
        right.release_custody().await.unwrap();
        assert_eq!(
            append(&right, id, Some(winner), &pins)
                .await
                .unwrap_err()
                .to_string(),
            UNKNOWN
        );
    }

    #[tokio::test]
    async fn corrupt_or_replayed_records_cannot_be_reused_or_extended() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::open(dir.path().join("selection.sqlite")).unwrap();
        let id = Uuid::new_v4();
        let pins = files();
        pin(&store, id, &pins[..2]).await.unwrap();
        let mut record = store.get(&key(id)).await.unwrap().unwrap();
        let original = record.clone();
        record.content_digest.clear();
        assert!(decode(id, &record).is_err());
        for field in ["generation", "digests", "unexpected"] {
            record.data.body[field] = serde_json::Value::Null;
            record.content_digest = record.data.digest().unwrap();
            assert!(decode(id, &record).is_err());
            record = original.clone();
        }
        record.data.version += 1;
        record.content_digest = record.data.digest().unwrap();
        assert!(decode(id, &record).is_err());
        record.data = encode(id, 1, &[pins[0].clone(), pins[0].clone()]);
        record.content_digest = record.data.digest().unwrap();
        assert!(decode(id, &record).is_err());
        store
            .compare_and_swap(Transition {
                key: key(id),
                expected_revision: original.revision,
                expected_digest: Some(original.content_digest),
                claim: None,
                data: original.data,
                events: vec![],
                effects: vec![],
            })
            .await
            .unwrap();
        assert!(pinned(&store, id).await.is_err());
        for list in [&pins[..2], &pins[..]] {
            assert_eq!(
                pin(&store, id, list).await.unwrap_err().to_string(),
                INVALID
            );
        }
    }
}
