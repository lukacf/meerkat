//! Run an approved Forge export in a persistent Rust host.
//!
//! The host supplies immutable, independently approved bytes, a private
//! root and account resolution. Meta claims the generation before persistent
//! accounts open and owns definition changes. Core owns grants. Serialize
//! changes to the selected team against the lifetime of a running host.
//! Meta's claim protects one generation, not a switch between generations.

mod additions;

use super::{
    PortableTeam,
    destination::DestinationReads,
    host::PreparedMetaTeam,
    selection::{ContentDigest, SelectionError, TeamSelection, TeamSelector},
};
use crate::embedded::SnapshotScope;
use meerkat_core::ToolDispatchContext;
use meerkat_mcp::McpAuthResolver;
use meerkat_mobkit::{UnifiedRuntime, spec_update_ceremony::SpecUpdateReceipt};
use std::{
    fs,
    num::NonZeroU64,
    path::{Path, PathBuf},
    sync::Arc,
};
use toolkit_store::SqliteStore;

/// Startup preserves the original errors from the host, store and Meta.
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// A file whose exact bytes match a digest supplied by the trusted host.
/// Obtain the digest independently. Computing it does not grant approval.
#[derive(Clone, Copy)]
pub struct ReviewedFile<'a> {
    bytes: &'a [u8],
    digest: &'a ContentDigest,
}

impl<'a> ReviewedFile<'a> {
    pub fn new(bytes: &'a [u8], approved: &'a ContentDigest) -> Result<Self> {
        if &ContentDigest::of_bytes(bytes) != approved {
            return Err("file differs from its independently reviewed SHA-256".into());
        }
        Ok(Self {
            bytes,
            digest: approved,
        })
    }
}

/// A previously deployed definition cannot change implicitly on restart.
pub enum Start<'a> {
    /// Open the selected team, or select it if the destination is new.
    Open,
    /// Add one reviewed file to an existing definition. Pass the selection
    /// obtained before shutdown when rebuilding an already running team.
    Append {
        epoch: NonZeroU64,
        expected: Option<&'a TeamSelection>,
    },
}

/// A host can downcast a startup error to show a review or a resume action.
/// Never automatically approve a newly observed epoch.
#[derive(Debug, thiserror::Error)]
pub enum DeclarationError {
    #[error("review the proposed changes to {fields:?} at Meta epoch {epoch}")]
    Review { fields: Vec<String>, epoch: u64 },
    #[error("definition already matches. Restart without a declaration")]
    AlreadyApplied,
}

/// The same builder holds the Meta claim through startup. The host can
/// supply model settings and extensions. Keep the state paths, storage,
/// roster, hooks, definition, topology and MCP policy intact.
pub struct LocalTeam {
    /// Private state directory within the claimed generation. Open any
    /// host-owned stores only while this runtime holds its claim.
    pub generation_dir: std::path::PathBuf,
    pub prepared: PreparedMetaTeam,
    pub selection: TeamSelection,
    /// The live catalog used for this build. Withdrawals can only narrow
    /// access after the file-backed profile gates have been established.
    pub destination: DestinationReads,
    /// Meta's own receipt, present only on a successful update.
    pub update: Option<SpecUpdateReceipt>,
}

/// Reviewed inputs for a local deployment. Files and accounts stay at the
/// destination. No directory, account or runtime is opened by construction.
pub struct LocalDeployment<'a> {
    project: &'a str,
    team: ReviewedFile<'a>,
    base: Option<ReviewedFile<'a>>,
    additions: Vec<ReviewedFile<'a>>,
    records: DestinationReads,
}

fn project_directory(root: &Path, project: &str) -> PathBuf {
    root.join(ContentDigest::of_bytes(project.as_bytes()).as_str())
}

/// Recover a previously selected base pin for a single-destination operator.
/// A file in the workspace alone cannot supply this approval. If another
/// destination exists, require an independent choice of base from the host.
/// Serialize selection changes as for [LocalDeployment::prepare]. Recheck
/// the file against this digest before using it.
pub async fn sole_destination_pin(
    root: &Path,
    project: &str,
    team: &ContentDigest,
) -> Result<ContentDigest> {
    let mut entries = project_directory(root, project).read_dir()?;
    let entry = entries.next().ok_or("missing destination")??;
    if entries.next().is_some() || !entry.file_type()?.is_dir() {
        return Err("expected a single destination".into());
    }
    let pin = ContentDigest::parse(
        entry
            .file_name()
            .into_string()
            .map_err(|_| "invalid destination")?,
    )?;
    let store = SqliteStore::open_existing(entry.path().join("selection.sqlite"))?;
    let selected = TeamSelector::new(&store, "local", project)?
        .current()
        .await?;
    if selected.is_none_or(|selection| &selection.active != team) {
        return Err("team is not selected at this destination".into());
    }
    Ok(pin)
}

impl<'a> LocalDeployment<'a> {
    /// `permits` narrows live access to local snapshots at dispatch time.
    pub fn new(
        project: &'a str,
        team: ReviewedFile<'a>,
        base: Option<ReviewedFile<'a>>,
        additions: impl IntoIterator<Item = ReviewedFile<'a>>,
        permits: impl Fn(&SnapshotScope, &ToolDispatchContext) -> bool + Send + Sync + 'static,
    ) -> Result<Self> {
        let parsed = PortableTeam::parse(project, team.bytes)?;
        let additions: Vec<_> = additions.into_iter().collect();
        let records = DestinationReads::parse(
            &parsed,
            base.map(|f| f.bytes),
            additions.iter().map(|f| f.bytes),
            permits,
        )?;
        Ok(Self {
            project,
            team,
            base,
            additions,
            records,
        })
    }

    /// Validate account setup targets before acquiring any persistent state.
    pub fn startup_servers(&self) -> &std::collections::BTreeSet<crate::embedded::Id> {
        self.records.startup_servers()
    }

    // Keep the original v1 layout. Changing the base destination must
    // never inherit another destination's grants.
    fn directory(&self, root: &Path) -> PathBuf {
        let digest = self
            .base
            .map(|f| f.digest.clone())
            .unwrap_or_else(|| ContentDigest::of_bytes(&[]));
        project_directory(root, self.project).join(digest.as_str())
    }

    /// Open the existing selector's store without creating a deployment.
    /// Use [TeamSelector::new] with realm `local` and the approved project.
    /// Stop all hosts before switching or rolling back the selected team.
    /// Both operations create a fresh generation.
    pub fn open_selection_store(&self, root: &Path) -> Result<SqliteStore> {
        Ok(SqliteStore::open_existing(
            self.directory(root).join("selection.sqlite"),
        )?)
    }

    /// Preflight the complete roster and profile gates before opening state.
    /// The host must separately check model readiness and destination policy.
    /// For HTTP reads only, `resolver` is called with None for an in-memory
    /// preview and then with the canonical generation directory under Meta's
    /// exclusive claim. Do not initiate sign-in or deliver requests here.
    /// A refused or interrupted update may have pinned its files. Reopen
    /// with the exact same inputs and inspect Meta's epoch before retrying.
    pub async fn prepare(
        self,
        root: &Path,
        start: Start<'_>,
        mut resolver: impl FnMut(Option<&Path>) -> Result<Arc<dyn McpAuthResolver>>,
    ) -> Result<LocalTeam> {
        let (apply_at, expected) = match start {
            Start::Open => (None, None),
            Start::Append { epoch, expected } => {
                if self.additions.is_empty() {
                    return Err("an update requires a reviewed addition".into());
                }
                (Some(epoch), expected)
            }
        };
        let http = !self.records.http_reads().is_empty();
        let preview = http.then(|| resolver(None)).transpose()?;
        let check = self
            .records
            .host_reads(preview.clone())?
            .allow_unconfigured_optional();
        PortableTeam::parse(self.project, self.team.bytes)?.prepare_meta(Some(check))?;

        let directory = self.directory(root);
        let mut dirs = fs::DirBuilder::new();
        dirs.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut dirs, 0o700);
        let store = if apply_at.is_some() {
            self.open_selection_store(root)?
        } else {
            dirs.create(&directory)?;
            SqliteStore::open(directory.join("selection.sqlite"))?
        };
        let selector = TeamSelector::new(&store, "local", self.project)?;
        let ready = async |candidate: &PortableTeam| {
            candidate.plan.requirements().is_ok_and(|mut rows| {
                rows.all(|row| row.operator_reviewed || self.records.contains(&row))
            })
        };
        let selected = match selector.current().await? {
            None if apply_at.is_some() => return Err("no existing team selection to update".into()),
            None => {
                selector
                    .activate(None, self.team.digest, self.team.bytes, ready)
                    .await?
            }
            Some(current) => current,
        };
        if expected.is_some_and(|prior| prior != &selected) {
            return Err(SelectionError::Conflict.into());
        }
        let state = directory.join(selected.generation.to_string());
        if apply_at.is_some() && !state.is_dir() {
            return Err("no existing team state to update".into());
        }
        if &selected.active != self.team.digest {
            return Err(SelectionError::NotCurrent.into());
        }
        dirs.create(&state)?;
        let state = fs::canonicalize(state)?;
        let builder = UnifiedRuntime::builder()
            .session_identity_config_root(&state)
            .persistent_state(&state)
            .continuity_from_state_dir(&state)
            .await?;
        let (current, team) = selector
            .recover(selected.revision, self.team.digest, self.team.bytes, ready)
            .await?;
        if current != selected {
            return Err(SelectionError::Conflict.into());
        }

        let digests = self
            .additions
            .iter()
            .map(|f| f.digest.clone())
            .collect::<Vec<_>>();
        // Reject a stale prefix before opening a persistent account service.
        // The declaration checks again and fences its own write.
        additions::existing(&store, selected.generation, &digests).await?;
        let previous = |count: usize| -> Result<_> {
            let base_team = PortableTeam::parse(self.project, self.team.bytes)?;
            let sources = DestinationReads::parse(
                &base_team,
                self.base.map(|f| f.bytes),
                self.additions[..count].iter().map(|f| f.bytes),
                |_, _| false,
            )?;
            let reads = sources.host_reads(preview)?.allow_unconfigured_optional();
            Ok(base_team.prepare_meta(Some(reads))?.definition)
        };
        let auth = http.then(|| resolver(Some(&state))).transpose()?;
        let reads = self.records.host_reads(auth)?.allow_unconfigured_optional();
        let mut prepared = team.prepare_on(builder, Some(reads))?;
        if selector.current().await?.as_ref() != Some(&selected) {
            return Err(SelectionError::Conflict.into());
        }
        let update = additions::configure(
            &store,
            selected.generation,
            &digests,
            &state,
            &prepared.definition,
            apply_at,
            previous,
        )
        .await?;
        let receipt = if let Some(u) = update {
            prepared.builder = prepared.builder.mob_storage(u.storage, u.provenance);
            Some(u.receipt)
        } else {
            None
        };
        if selector.current().await?.as_ref() != Some(&selected) {
            return Err(SelectionError::Conflict.into());
        }
        Ok(LocalTeam {
            generation_dir: state,
            prepared,
            selection: selected,
            destination: self.records,
            update: receipt,
        })
    }
}
