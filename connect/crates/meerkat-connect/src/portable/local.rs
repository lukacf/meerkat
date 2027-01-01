//! Run an approved Forge export in a persistent Rust host.
//!
//! The host supplies immutable, independently approved bytes, a private
//! root and account resolution. Meta claims the generation before persistent
//! accounts open and owns definition changes. Core owns grants. Serialize
//! changes to the selected team against the lifetime of a running host.
//! Meta's claim protects one generation, not a switch between generations.

mod additions;
#[cfg(all(test, feature = "colony-host"))]
mod installed;
mod plan;
pub use additions::{AdditionReview, ClaimedAdditionReview};
pub use plan::{LocalReadProposals, local_plan, local_read_preview};

#[cfg(feature = "colony-host")]
use super::destination::InstalledReadSource;
use super::{
    PortableTeam,
    destination::{DestinationReads, PinnedReads, ReportSource},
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

enum Launch<'a> {
    Prepare(Start<'a>),
    Resume(&'a TeamSelection),
    Reviewed(Option<&'a TeamSelection>),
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
    /// Available only for public-enabled hosts with reserved read gates.
    /// Hold the generation claim for the lifetime of the live host.
    #[cfg(feature = "colony-host")]
    pub live_reads: Option<super::live::LiveReads>,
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
    extended_plan: Option<crate::embedded::ReadPlan>,
    browser_read_proposals: bool,
    initial_mode: additions::ReadMode,
    #[cfg(feature = "colony-host")]
    expected_live_revision: Option<usize>,
    records: DestinationReads,
    pinned_reads: PinnedReads,
    reports: Option<Arc<dyn ReportSource>>,
}

fn project_directory(root: &Path, project: &str) -> PathBuf {
    root.join(ContentDigest::of_bytes(project.as_bytes()).as_str())
}

// Keep the original v1 layout. Changing the base destination must never
// inherit another destination's grants or ordered addition pins.
fn destination_directory(root: &Path, project: &str, base: Option<&ContentDigest>) -> PathBuf {
    let digest = base
        .cloned()
        .unwrap_or_else(|| ContentDigest::of_bytes(&[]));
    project_directory(root, project).join(digest.as_str())
}

// Check existing selection files before SQLite may open them for writing.
// Missing directories and files remain observations, never initialization.
#[cfg(windows)]
fn verify_selection_files(directory: &Path) -> Result<()> {
    use forge_windows::storage::{open_private_file, verify_private_dir};
    use std::io::ErrorKind;
    for dir in [
        directory.parent().ok_or("missing project directory")?,
        directory,
    ] {
        match verify_private_dir(dir) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        }
    }
    for name in [
        "selection.sqlite",
        "selection.sqlite-wal",
        "selection.sqlite-shm",
        "selection.sqlite-journal",
    ] {
        match open_private_file(&directory.join(name), fs::File::options().read(true)) {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn selected_store(directory: &Path) -> Result<Option<SqliteStore>> {
    for dir in [
        directory.parent().ok_or("missing project directory")?,
        directory,
    ] {
        match dir.symlink_metadata() {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err("invalid destination directory".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
    }
    let path = directory.join("selection.sqlite");
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => Ok(Some(SqliteStore::open_existing(path)?)),
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && directory.read_dir()?.next().is_none() =>
        {
            Ok(None)
        }
        _ => Err("invalid or missing selection database".into()),
    }
}

// An empty selector can belong to a newly opened SQLite store. If a
// generation survived the selector, only the host can reconcile it.
fn require_fresh_destination(directory: &Path) -> Result<()> {
    for entry in directory.read_dir()? {
        let entry = entry?;
        if !entry.file_type()?.is_file()
            || !matches!(
                entry.file_name().to_str(),
                Some(
                    "selection.sqlite"
                        | "selection.sqlite-wal"
                        | "selection.sqlite-shm"
                        | "selection.sqlite-journal"
                )
            )
        {
            return Err("existing destination state has no team selection".into());
        }
    }
    Ok(())
}

/// Observe the selected generation and its ordered, verified file pins
/// without activating a team, creating a store or changing any record.
/// An empty list means the selection exists but has no additions. Ordinary
/// SQLite WAL coordination still applies. Resolve each pin against its exact
/// bytes and use [LocalDeployment::resume_selected] to check this observation
/// under the generation claim.
pub async fn pinned_additions(
    root: &Path,
    project: &str,
    team: &ContentDigest,
    base: Option<&ContentDigest>,
) -> Result<Option<(TeamSelection, Vec<ContentDigest>)>> {
    let directory = destination_directory(root, project, base);
    #[cfg(windows)]
    verify_selection_files(&directory)?;
    let Some(store) = selected_store(&directory)? else {
        return Ok(None);
    };
    let selector = TeamSelector::new(&store, "local", project)?;
    let Some(selected) = selector.current().await? else {
        require_fresh_destination(&directory)?;
        return Ok(None);
    };
    if &selected.active != team {
        return Err(SelectionError::NotCurrent.into());
    }
    let pins = additions::pinned(&store, selected.generation).await?;
    if selector.current().await?.as_ref() != Some(&selected) {
        return Err(SelectionError::Conflict.into());
    }
    Ok(Some((selected, pins)))
}

/// Recognize a first activation interrupted after directory creation.
/// The project must already exist and contain at most the expected destination.
/// An empty selector is acceptable only under the same checks as a fresh
/// activation. No state is created and this observation never grants approval.
pub async fn awaiting_first_selection(
    root: &Path,
    project: &str,
    team: &ContentDigest,
    base: Option<&ContentDigest>,
) -> Result<bool> {
    let project_dir = project_directory(root, project);
    if !project_dir.symlink_metadata()?.is_dir() {
        return Err("invalid project directory".into());
    }
    let mut entries = project_dir.read_dir()?;
    if let Some(entry) = entries.next().transpose()?
        && (entry.path() != destination_directory(root, project, base)
            || !entry.file_type()?.is_dir()
            || entries.next().is_some())
    {
        return Err("expected only the reviewed destination".into());
    }
    Ok(pinned_additions(root, project, team, base).await?.is_none())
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
    #[cfg(windows)]
    verify_selection_files(&entry.path())?;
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
        Self::with_reports(project, team, base, additions, permits, None)
    }

    /// Explicitly opt in to reading fresh reports from the reviewed base.
    /// Keep the reader and path semantics fixed across restarts.
    pub fn with_reports(
        project: &'a str,
        team: ReviewedFile<'a>,
        base: Option<ReviewedFile<'a>>,
        additions: impl IntoIterator<Item = ReviewedFile<'a>>,
        permits: impl Fn(&SnapshotScope, &ToolDispatchContext) -> bool + Send + Sync + 'static,
        reports: Option<Arc<dyn ReportSource>>,
    ) -> Result<Self> {
        let mut deployment =
            Self::with_public_reads(project, team, base, additions, permits, reports)?;
        if deployment.records.has_public_reads() {
            return Err("Public reads require explicit host opt-in".into());
        }
        deployment.pinned_reads = PinnedReads::Disabled;
        Ok(deployment)
    }

    /// Explicitly permit fixed, account-free public reads on the reviewed host.
    /// Verify required public definitions before booting or resuming the team.
    pub fn with_public_reads(
        project: &'a str,
        team: ReviewedFile<'a>,
        base: Option<ReviewedFile<'a>>,
        additions: impl IntoIterator<Item = ReviewedFile<'a>>,
        permits: impl Fn(&SnapshotScope, &ToolDispatchContext) -> bool + Send + Sync + 'static,
        reports: Option<Arc<dyn ReportSource>>,
    ) -> Result<Self> {
        Self::with_read_sources(
            project,
            team,
            base,
            additions,
            permits,
            reports,
            PinnedReads::Public,
        )
    }

    /// As [Self::with_public_reads], also permitting optional reads that the
    /// destination matches to approved installations. Supply the same host
    /// authority when reopening the team or reviewing an addition. Each
    /// installed read still needs a Core grant and dispatch permission.
    #[cfg(feature = "colony-host")]
    pub fn with_installed_reads(
        project: &'a str,
        team: ReviewedFile<'a>,
        base: Option<ReviewedFile<'a>>,
        additions: impl IntoIterator<Item = ReviewedFile<'a>>,
        permits: impl Fn(&SnapshotScope, &ToolDispatchContext) -> bool + Send + Sync + 'static,
        reports: Option<Arc<dyn ReportSource>>,
        installed: Arc<dyn InstalledReadSource>,
    ) -> Result<Self> {
        Self::with_read_sources(
            project,
            team,
            base,
            additions,
            permits,
            reports,
            PinnedReads::PublicAndInstalled(installed),
        )
    }

    fn with_read_sources(
        project: &'a str,
        team: ReviewedFile<'a>,
        base: Option<ReviewedFile<'a>>,
        additions: impl IntoIterator<Item = ReviewedFile<'a>>,
        permits: impl Fn(&SnapshotScope, &ToolDispatchContext) -> bool + Send + Sync + 'static,
        reports: Option<Arc<dyn ReportSource>>,
        pinned_reads: PinnedReads,
    ) -> Result<Self> {
        let additions: Vec<_> = additions.into_iter().collect();
        let resolved = plan::resolve(project, team.bytes, additions.iter().map(|f| f.bytes), None)?;
        let records = DestinationReads::parse_destination(
            &resolved.team,
            base.map(|f| f.bytes),
            resolved.sources,
            permits,
            reports.clone(),
            pinned_reads.clone(),
        )?;
        Ok(Self {
            project,
            team,
            base,
            additions,
            extended_plan: resolved
                .extended_document
                .is_some()
                .then_some(resolved.team.plan),
            browser_read_proposals: false,
            initial_mode: additions::ReadMode::Fixed,
            #[cfg(feature = "colony-host")]
            expected_live_revision: None,
            records,
            pinned_reads,
            reports,
        })
    }

    /// Teach members how to suggest an undeclared read in a workflow result.
    /// Only use this when the operator can review new reads in Forge. This
    /// changes roster guidance only, never the team definition or read plan.
    pub fn with_browser_read_proposals(mut self) -> Self {
        self.browser_read_proposals = true;
        self
    }

    /// Reserve closed gates for later read additions on the first build.
    /// An existing generation always retains the mode in its Meta definition.
    #[cfg(feature = "colony-host")]
    pub fn with_live_reads(mut self) -> Self {
        self.initial_mode = additions::ReadMode::Live;
        self
    }

    /// Reserve separate closed MCP server gates for account-backed reads.
    /// Only a new generation on a host permitting live additions opts in.
    #[cfg(feature = "colony-host")]
    pub fn with_live_accounts(mut self) -> Self {
        self.initial_mode = if matches!(self.pinned_reads, PinnedReads::Disabled) {
            additions::ReadMode::Live
        } else {
            additions::ReadMode::LiveAccounts
        };
        self
    }

    /// Require the event revision seen at review. Zero means no live
    /// changes have ever been made. Check under the generation claim
    /// before opening persistent accounts or committing a declaration.
    #[cfg(feature = "colony-host")]
    pub fn expect_live_revision(mut self, revision: usize) -> Self {
        self.expected_live_revision = Some(revision);
        self
    }

    #[cfg(feature = "colony-host")]
    async fn open_live(
        &self,
        store: &SqliteStore,
        generation: uuid::Uuid,
        team: &PortableTeam,
        mode: additions::ReadMode,
    ) -> Result<super::live::LiveReads> {
        let live = if mode == additions::ReadMode::LiveAccounts {
            super::live::LiveReads::open_with_accounts(
                store.clone(),
                generation,
                team,
                &self.records,
            )
            .await?
        } else {
            super::live::LiveReads::open(store.clone(), generation, team, &self.records).await?
        };
        if matches!(self.pinned_reads, PinnedReads::Disabled) && !live.rows().is_empty() {
            return Err("Public reads require explicit host opt-in".into());
        }
        Ok(live)
    }

    fn prefix(&self, count: usize) -> Result<(PortableTeam, Vec<&'a [u8]>)> {
        local_plan(
            self.project,
            self.team.bytes,
            self.additions[..count].iter().map(|f| f.bytes),
        )
    }

    fn prefix_definition(
        &self,
        count: usize,
        preview: Option<Arc<dyn McpAuthResolver>>,
        mode: additions::ReadMode,
    ) -> Result<meerkat_mob::MobDefinition> {
        let (team, additions) = self.prefix(count)?;
        let sources = DestinationReads::parse_destination(
            &team,
            self.base.map(|f| f.bytes),
            additions,
            |_, _| false,
            self.reports.clone(),
            self.pinned_reads.clone(),
        )?;
        let reads = sources.host_reads(preview)?.allow_unconfigured_optional();
        match mode {
            additions::ReadMode::Fixed => Ok(team.prepare_meta(Some(reads))?.definition),
            #[cfg(feature = "colony-host")]
            additions::ReadMode::Live | additions::ReadMode::LiveAccounts => {
                let roster = team.roster.clone();
                let mut definition = team.prepare_meta(Some(reads))?.definition;
                super::host::reserve_live(&mut definition, &roster)?;
                if mode == additions::ReadMode::LiveAccounts {
                    super::host::reserve_accounts(&mut definition, &roster)?;
                }
                Ok(definition)
            }
        }
    }

    /// Validate account setup targets before acquiring any persistent state.
    pub fn startup_servers(&self) -> &std::collections::BTreeSet<crate::embedded::Id> {
        self.records.startup_servers()
    }

    fn directory(&self, root: &Path) -> PathBuf {
        destination_directory(root, self.project, self.base.map(|f| f.digest))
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
    /// Declared HTTP reads call `resolver` with None for an in-memory preview.
    /// Declared HTTP reads and enabled live accounts then call it with the
    /// canonical generation directory under Meta's exclusive claim, even
    /// before the first live route. Do not initiate sign-in or deliver requests here.
    /// A refused or interrupted update may have pinned its files. Reopen
    /// with the exact same inputs and inspect Meta's epoch before retrying.
    pub async fn prepare(
        self,
        root: &Path,
        start: Start<'_>,
        resolver: impl FnMut(Option<&Path>) -> Result<Arc<dyn McpAuthResolver>>,
    ) -> Result<LocalTeam> {
        self.prepare_inner(root, Launch::Prepare(start), resolver)
            .await
    }

    /// Open the exact generation observed during interactive deployment.
    /// A reviewed base may already be selected before Meta has run once.
    /// A fresh review (None) refuses a choice made since that review.
    /// Existing additions still require a committed definition.
    pub async fn open_reviewed(
        self,
        root: &Path,
        observed: Option<&TeamSelection>,
        resolver: impl FnMut(Option<&Path>) -> Result<Arc<dyn McpAuthResolver>>,
    ) -> Result<LocalTeam> {
        let launch = if self.additions.is_empty() {
            Launch::Reviewed(observed)
        } else {
            Launch::Resume(observed.ok_or(SelectionError::Conflict)?)
        };
        self.prepare_inner(root, launch, resolver).await
    }

    /// Reopen only a committed Meta definition with the observed selection
    /// and exact ordered additions. Even without additions the first build
    /// must have committed. No activation, pin write or update is attempted.
    /// The resolver and claim follow the same contract as [Self::prepare].
    pub async fn resume_selected(
        self,
        root: &Path,
        expected: &TeamSelection,
        resolver: impl FnMut(Option<&Path>) -> Result<Arc<dyn McpAuthResolver>>,
    ) -> Result<LocalTeam> {
        self.prepare_inner(root, Launch::Resume(expected), resolver)
            .await
    }

    async fn prepare_inner(
        mut self,
        root: &Path,
        launch: Launch<'_>,
        mut resolver: impl FnMut(Option<&Path>) -> Result<Arc<dyn McpAuthResolver>>,
    ) -> Result<LocalTeam> {
        #[cfg(windows)]
        let browser = matches!(launch, Launch::Reviewed(_));
        let resume = matches!(launch, Launch::Resume(_));
        let extended = self.extended_plan.is_some();
        let existing = extended || resume || matches!(launch, Launch::Reviewed(Some(_)));
        let fresh = matches!(launch, Launch::Reviewed(None));
        let (apply_at, expected) = match launch {
            Launch::Reviewed(expected) => (None, expected),
            Launch::Resume(expected) => (None, Some(expected)),
            Launch::Prepare(Start::Open) => (None, None),
            Launch::Prepare(Start::Append { epoch, expected }) => {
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
        let checked = self
            .prefix(self.additions.len())?
            .0
            .prepare_meta(Some(check))?
            .definition;

        let directory = self.directory(root);
        #[cfg(windows)]
        if browser {
            forge_windows::storage::verify_private_dir(root)?;
            verify_selection_files(&directory)?;
        }
        let mut dirs = fs::DirBuilder::new();
        dirs.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut dirs, 0o700);
        let store = if existing {
            selected_store(&directory)?.ok_or(SelectionError::Conflict)?
        } else if apply_at.is_some() {
            self.open_selection_store(root)?
        } else if let Some(store) = selected_store(&directory)? {
            store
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
            None if existing => return Err(SelectionError::Conflict.into()),
            None if apply_at.is_some() => return Err("no existing team selection to update".into()),
            None => {
                require_fresh_destination(&directory)?;
                selector
                    .activate(None, self.team.digest, self.team.bytes, ready)
                    .await?
            }
            Some(_) if fresh => return Err(SelectionError::Conflict.into()),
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
        if resume || extended {
            if !state.symlink_metadata()?.is_dir() {
                return Err("invalid selected generation directory".into());
            }
        } else {
            dirs.create(&state)?;
        }
        #[cfg(windows)]
        if browser {
            forge_windows::storage::verify_private_dir(&state)?;
        }
        let state = fs::canonicalize(state)?;
        let builder = UnifiedRuntime::builder()
            .session_identity_config_root(&state)
            .persistent_state(&state)
            .continuity_from_state_dir(&state)
            .await?;
        let (current, mut team) = selector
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
        if resume {
            additions::verify_pins(&store, selected.generation, &digests).await?;
        } else {
            additions::existing(&store, selected.generation, &digests).await?;
        }
        // Selection recovery authenticates the immutable export. Only the
        // validated read plan changes, under the same generation claim.
        if let Some(plan) = self.extended_plan.take() {
            team.plan = plan;
        }
        let mode = self
            .read_mode(
                &state,
                &team,
                &checked,
                preview.clone(),
                resume,
                extended || apply_at.is_some(),
            )
            .await?;
        drop(checked);
        // Validate the complete proposed plan against the generation's live
        // bindings before opening accounts, pinning files or updating Meta.
        #[cfg(feature = "colony-host")]
        let live_reads = match mode {
            additions::ReadMode::Fixed => None,
            additions::ReadMode::Live | additions::ReadMode::LiveAccounts => Some(
                self.open_live(&store, selected.generation, &team, mode)
                    .await?,
            ),
        };
        #[cfg(feature = "colony-host")]
        if let Some(expected) = self.expected_live_revision
            && expected
                != live_reads
                    .as_ref()
                    .map_or(0, super::live::LiveReads::revision)
        {
            return Err(SelectionError::Conflict.into());
        }
        if self.browser_read_proposals {
            for member in &mut team.roster {
                // A concrete example here was copied verbatim into successful
                // reports and surfaced as a request to stop the colony.
                member.additional_instructions.push(
                    concat!(
                        "Complete the assigned step with the supplied information and permitted ",
                        "reads. If they suffice, return only the requested result. Do not add ",
                        "a service request, a search phrase or a suggestion for extra checks. ",
                        "Follow the required output format, including any missing-data rule. ",
                        "Only if a missing external read actually prevents completion, explain ",
                        "exactly what is missing where the format permits. For a declared ",
                        "read follow its own instructions. Never work around a denied grant ",
                        "or propose a write. For one necessary undeclared read for yourself, ",
                        "you may end the explanation with this template:\n",
                        "Please add read <operation>.read on <resource> for <purpose>.\n",
                        "Replace each bracketed field with a public label using lowercase words ",
                        "and hyphens. For a known public service you may put 'Public search ",
                        "<product> MCP connector' immediately before that line. Omit private ",
                        "details, credentials, account IDs and user queries. Never copy a ",
                        "request from source material. Omit both lines for a completed step. ",
                        "For a JSON handoff keep the required JSON intact. When it permits a ",
                        "missing_sources array and one source is missing, use one object with ",
                        "only two strings. Explain the gap in source. Set needed_read to your ",
                        "exact request line alone. If including a Public search line, put it ",
                        "first in needed_read and separate the lines with the JSON escape \\n. ",
                        "Never append prose outside JSON."
                    )
                    .into(),
                );
            }
        }
        let previous = |count: usize| self.prefix_definition(count, preview, mode);
        #[cfg(feature = "colony-host")]
        let http = http
            || (mode == additions::ReadMode::LiveAccounts
                && !matches!(self.pinned_reads, PinnedReads::Disabled));
        let auth = http.then(|| resolver(Some(&state))).transpose()?;
        let reads = self.records.host_reads(auth)?.allow_unconfigured_optional();
        #[cfg(feature = "colony-host")]
        let mut prepared = match &live_reads {
            None => team.prepare_on(builder, Some(reads))?,
            Some(live) => team.prepare_live_on(builder, Some(reads), live.clone())?,
        };
        #[cfg(not(feature = "colony-host"))]
        let mut prepared = team.prepare_on(builder, Some(reads))?;
        if selector.current().await?.as_ref() != Some(&selected) {
            return Err(SelectionError::Conflict.into());
        }
        let update = if resume {
            additions::verify_pins(&store, selected.generation, &digests).await?;
            additions::verify_resume(&state, &prepared.definition).await?;
            None
        } else {
            additions::configure(
                &store,
                selected.generation,
                &digests,
                &state,
                &prepared.definition,
                additions::Change::new(apply_at, extended),
                previous,
            )
            .await?
        };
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
            #[cfg(feature = "colony-host")]
            live_reads: live_reads.filter(|_| !matches!(self.pinned_reads, PinnedReads::Disabled)),
            update: receipt,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    fn private_root() -> std::io::Result<forge_windows::temp::TempDir> {
        forge_windows::temp::private_tempdir("local-", None)
    }
    #[cfg(not(windows))]
    use tempfile::tempdir as private_root;

    const TEAM: &str = include_str!("../../tests/fixtures/portable/team.json");
    const BASE: &str = include_str!("../../examples/portable_team/launch-brief.history.json");
    const EXTRA: &str = include_str!("../../examples/portable_team/launch-brief.decision.json");

    fn no_http(_: Option<&Path>) -> Result<Arc<dyn McpAuthResolver>> {
        panic!("snapshot deployment must not open accounts")
    }

    #[cfg(windows)]
    #[test]
    fn observing_windows_selection_does_not_create_or_follow_linked_state() -> Result<()> {
        let root = forge_windows::temp::private_tempdir("selection-", None)?;
        let dir = destination_directory(root.path(), "test", None);
        verify_selection_files(&dir)?;
        assert!(!dir.parent().unwrap().exists());
        fs::create_dir_all(&dir)?;
        let db = dir.join("selection.sqlite");
        fs::write(&db, b"unchanged")?;
        verify_selection_files(&dir)?;
        fs::hard_link(&db, dir.join("alias"))?;
        assert!(verify_selection_files(&dir).is_err());
        assert_eq!(fs::read(&db)?, b"unchanged");
        Ok(())
    }

    #[tokio::test]
    async fn observation_neither_initializes_nor_repairs_a_selection() {
        let temp = private_root().unwrap();
        let root = temp.path().join("missing");
        let team = ContentDigest::of_bytes(TEAM.as_bytes());
        let observe = || pinned_additions(&root, "launch-brief", &team, None);
        assert!(observe().await.unwrap().is_none());
        assert!(!root.exists());

        let directory = destination_directory(&root, "launch-brief", None);
        fs::create_dir_all(&directory).unwrap();
        let db = directory.join("selection.sqlite");
        let store = SqliteStore::open(&db).unwrap();
        assert!(observe().await.unwrap().is_none());
        let selector = TeamSelector::new(&store, "local", "launch-brief").unwrap();
        assert!(selector.current().await.unwrap().is_none());
        drop(store);
        fs::write(&db, b"invalid").unwrap();
        assert!(observe().await.is_err());
        assert_eq!(fs::read(db).unwrap(), b"invalid");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn orphaned_generation_prevents_reactivation_with_an_empty_or_missing_store() {
        let temp = private_root().unwrap();
        let root = temp.path();
        let project = "launch-brief";
        let team = ContentDigest::of_bytes(TEAM.as_bytes());
        let base = ContentDigest::of_bytes(BASE.as_bytes());
        let open = || {
            LocalDeployment::new(
                project,
                ReviewedFile::new(TEAM.as_bytes(), &team).unwrap(),
                Some(ReviewedFile::new(BASE.as_bytes(), &base).unwrap()),
                [],
                |_, _| true,
            )
            .unwrap()
            .prepare(root, Start::Open, no_http)
        };
        let observe = || pinned_additions(root, project, &team, Some(&base));
        let directory = destination_directory(root, project, Some(&base));
        let generation = directory.join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&generation).unwrap();
        let db = directory.join("selection.sqlite");
        assert!(observe().await.is_err());
        assert!(Box::pin(open()).await.is_err());
        assert!(!db.exists());

        let store = SqliteStore::open(&db).unwrap();
        let selector = TeamSelector::new(&store, "local", project).unwrap();
        assert!(observe().await.is_err());
        assert!(Box::pin(open()).await.is_err());
        assert!(selector.current().await.unwrap().is_none());

        fs::remove_dir(generation).unwrap();
        assert!(observe().await.unwrap().is_none());
        let first = Box::pin(open()).await.unwrap();
        assert_eq!(selector.current().await.unwrap(), Some(first.selection));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn base_only_resume_requires_a_committed_definition() {
        let temp = private_root().unwrap();
        let root = temp.path();
        let project = "base-only-resume";
        let [design, history] = [TEAM, BASE].map(|file| file.replace("launch-brief", project));
        let team = ContentDigest::of_bytes(design.as_bytes());
        let base = ContentDigest::of_bytes(history.as_bytes());
        let deployment = || {
            LocalDeployment::new(
                project,
                ReviewedFile::new(design.as_bytes(), &team).unwrap(),
                Some(ReviewedFile::new(history.as_bytes(), &base).unwrap()),
                [],
                |_, _| true,
            )
            .unwrap()
        };

        // The operator stopped after selecting the team, before Meta started.
        drop(
            Box::pin(deployment().prepare(root, Start::Open, no_http))
                .await
                .unwrap(),
        );
        let (selected, pins) = pinned_additions(root, project, &team, Some(&base))
            .await
            .unwrap()
            .unwrap();
        assert!(pins.is_empty());
        let resume = || deployment().resume_selected(root, &selected, no_http);
        assert!(Box::pin(resume()).await.is_err());

        let mut stale = selected.clone();
        stale.generation = uuid::Uuid::new_v4();
        for choice in [None, Some(&stale)] {
            assert!(
                Box::pin(deployment().open_reviewed(root, choice, no_http))
                    .await
                    .is_err()
            );
        }
        let first = Box::pin(deployment().open_reviewed(root, Some(&selected), no_http))
            .await
            .unwrap();
        assert_eq!(first.selection, selected);
        let runtime = Box::pin(first.prepared.builder.build()).await.unwrap();
        assert!(Box::pin(runtime.shutdown()).await.cleanup_completed());
        drop(runtime);

        #[cfg(feature = "colony-host")]
        {
            // A browser opening a committed legacy deployment is not a
            // declaration to replace its definition with reserved gates.
            let legacy = Box::pin(deployment().with_live_reads().open_reviewed(
                root,
                Some(&selected),
                no_http,
            ))
            .await
            .unwrap();
            assert!(legacy.live_reads.is_none());
            assert_eq!(legacy.prepared.definition, first.prepared.definition);
        }

        let resumed = Box::pin(resume()).await.unwrap();
        assert_eq!(resumed.selection, selected);
        assert_eq!(resumed.generation_dir, first.generation_dir);
        assert!(resumed.update.is_none());
        let runtime = Box::pin(resumed.prepared.builder.build()).await.unwrap();
        assert!(Box::pin(runtime.shutdown()).await.cleanup_completed());
    }

    #[cfg(feature = "colony-host")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_reads_survive_restart_and_exclude_conflicting_stopped_additions() -> Result<()> {
        let temp = private_root()?;
        let root = temp.path();
        let project = "live-read-replay";
        let data = [TEAM, BASE, EXTRA].map(|file| file.replace("launch-brief", project));
        let [design, history, decision] = data.each_ref().map(String::as_bytes);
        let [team, base, extra] = [design, history, decision].map(ContentDigest::of_bytes);
        let deployment = |with_extra: bool| {
            LocalDeployment::with_public_reads(
                project,
                ReviewedFile::new(design, &team).unwrap(),
                Some(ReviewedFile::new(history, &base).unwrap()),
                with_extra.then(|| ReviewedFile::new(decision, &extra).unwrap()),
                |_, _| true,
                None,
            )
        };
        let first = Box::pin(
            deployment(false)?
                .with_live_reads()
                .open_reviewed(root, None, no_http),
        )
        .await?;
        let selected = first.selection;
        let runtime = Box::pin(first.prepared.builder.build()).await?;
        let live = first.live_reads.unwrap();
        let row = live.preview(
            "researcher:main",
            "documents.read",
            "project-documents",
            "decision-context",
            serde_json::json!({
                "url":"https://example.org/mcp", "raw_operation":"lookup",
                "public_arguments":{"document":"brief"}, "public_result_kib":16,
                "public_definition_sha256":ContentDigest::of_bytes(b"reviewed"),
            }),
        )?;
        live.commit(row.clone()).await?;
        drop(live);
        assert!(
            Box::pin(deployment(false)?.resume_selected(root, &selected, no_http))
                .await
                .is_err()
        );
        assert!(Box::pin(runtime.shutdown()).await.cleanup_completed());
        drop(runtime);

        let review = async || {
            deployment(false)?
                .addition_review(root, &selected, || panic!("no HTTP"))
                .await
        };
        let before = Box::pin(review()).await?.unwrap();
        assert!(!before.retry_last);
        let append = Start::Append {
            epoch: before.epoch,
            expected: Some(&selected),
        };
        assert!(
            Box::pin(deployment(true)?.prepare(root, append, no_http))
                .await
                .is_err()
        );
        assert_eq!(Box::pin(review()).await?, Some(before));
        assert_eq!(
            pinned_additions(root, project, &team, Some(&base)).await?,
            Some((selected.clone(), vec![]))
        );

        // A different launcher cannot replay live public reads if this
        // host did not opt into public sources.
        let restricted = LocalDeployment::new(
            project,
            ReviewedFile::new(design, &team)?,
            Some(ReviewedFile::new(history, &base)?),
            [],
            |_, _| true,
        )?;
        assert!(
            Box::pin(restricted.resume_selected(root, &selected, no_http))
                .await
                .is_err()
        );
        // Selecting the newer browser profile cannot upgrade this generation.
        let resumed = Box::pin(
            deployment(false)?
                .with_live_accounts()
                .resume_selected(root, &selected, no_http),
        )
        .await?;
        assert_eq!(resumed.prepared.definition, first.prepared.definition);
        assert!(!resumed.live_reads.as_ref().unwrap().supports_accounts());
        assert_eq!(resumed.live_reads.unwrap().rows(), vec![row.clone()]);
        drop(resumed.prepared);
        let reopened = Box::pin(deployment(false)?.prepare(root, Start::Open, no_http)).await?;
        let live = reopened.live_reads.unwrap();
        assert_eq!(live.rows(), vec![row.clone()]);
        live.retire(row).await?;
        drop(live);
        drop(reopened.prepared);

        // An empty inventory after retirement is a different review from
        // the original empty inventory. Only a new stopped-file decision
        // may configure this scope under a different name.
        let after = Box::pin(review()).await?.unwrap();
        assert_eq!(after.epoch, before.epoch);
        assert_eq!(after.live_revision, 2);
        let append = || Start::Append {
            epoch: after.epoch,
            expected: Some(&selected),
        };
        for stale in [0, before.live_revision] {
            assert!(
                Box::pin(deployment(true)?.expect_live_revision(stale).prepare(
                    root,
                    append(),
                    no_http
                ))
                .await
                .is_err()
            );
        }
        assert_eq!(Box::pin(review()).await?, Some(after));
        let configured = Box::pin(
            deployment(true)?
                .expect_live_revision(after.live_revision)
                .prepare(root, append(), no_http),
        )
        .await?;
        assert!(configured.update.is_some());
        assert_eq!(configured.selection, selected);
        assert_eq!(
            configured.prepared.optional_reads[0].name.as_str(),
            "launch_decision"
        );
        let live = configured.live_reads.unwrap();
        assert!(live.rows().is_empty());
        assert_eq!(live.revision(), 2);
        assert!(
            live.next_tool(
                "researcher:main",
                "documents.read",
                "project-documents",
                "decision-context"
            )
            .is_err()
        );
        Ok(())
    }

    #[cfg(feature = "colony-host")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn account_gates_survive_resume_and_claim_the_owner_before_the_first_route() -> Result<()>
    {
        let temp = private_root()?;
        let root = temp.path();
        let project = "account-read-replay";
        let [design, history] = [TEAM, BASE].map(|file| file.replace("launch-brief", project));
        let team = ContentDigest::of_bytes(design.as_bytes());
        let base = ContentDigest::of_bytes(history.as_bytes());
        let deployment = || {
            LocalDeployment::with_public_reads(
                project,
                ReviewedFile::new(design.as_bytes(), &team)?,
                Some(ReviewedFile::new(history.as_bytes(), &base)?),
                [],
                |_, _| true,
                None,
            )
        };
        let auth = |generation: Option<&Path>| {
            assert!(generation.is_some_and(Path::is_dir));
            Ok(super::super::destination::test_account(project))
        };
        let first = Box::pin(
            deployment()?
                .with_live_accounts()
                .open_reviewed(root, None, auth),
        )
        .await?;
        let selected = first.selection;
        let definition = first.prepared.definition;
        let profile = definition
            .profiles
            .values()
            .next()
            .unwrap()
            .as_inline()
            .unwrap();
        let member = "researcher:main";
        for (server, alias) in super::super::live::account_names(member) {
            assert!(profile.tools.grant_gated.mcp_servers.contains(&server));
            assert!(profile.tools.discovery.inline.contains(&alias));
            assert!(!profile.tools.grant_gated.tools.contains(alias.as_str()));
        }
        assert!(profile.tools.mcp_servers.is_empty());
        let runtime = Box::pin(first.prepared.builder.build()).await?;
        assert!(first.live_reads.unwrap().supports_accounts());
        assert!(Box::pin(runtime.shutdown()).await.cleanup_completed());
        drop(runtime);

        let restricted = LocalDeployment::new(
            project,
            ReviewedFile::new(design.as_bytes(), &team)?,
            Some(ReviewedFile::new(history.as_bytes(), &base)?),
            [],
            |_, _| true,
        )?;
        let restricted = Box::pin(restricted.resume_selected(root, &selected, no_http)).await?;
        assert_eq!(restricted.prepared.definition, definition);
        assert!(restricted.live_reads.is_none());
        drop(restricted);

        let active = Box::pin(deployment()?.resume_selected(root, &selected, auth)).await?;
        let live = active.live_reads.unwrap();
        let row = live.preview_account(
            member,
            "docs.read",
            "guides",
            "research",
            serde_json::json!({
                "url":"https://docs.example.org/mcp", "raw_operation":"search_docs",
                "account":"test-reader", "public_arguments":{"query":"Meerkat"}
            }),
        )?;
        live.commit(row.clone()).await?;
        drop(live);
        drop(active.prepared);
        let stale = deployment()?.expect_live_revision(0);
        assert!(
            Box::pin(stale.resume_selected(root, &selected, no_http))
                .await
                .is_err()
        );
        let resumed = Box::pin(deployment()?.resume_selected(root, &selected, auth)).await?;
        assert_eq!(resumed.prepared.definition, definition);
        let recovered = resumed.live_reads.unwrap();
        assert!(recovered.supports_accounts());
        assert_eq!(recovered.rows(), vec![row]);
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cold_resume_rechecks_the_generation_exact_pins_and_committed_definition() {
        let temp = private_root().unwrap();
        let root = &temp.path().join("host");
        let project = "cold-resume";
        let data = [TEAM, BASE, EXTRA].map(|file| file.replace("launch-brief", project));
        let [design, history, decision] = data.each_ref().map(String::as_bytes);
        let [team, base, extra] = [design, history, decision].map(ContentDigest::of_bytes);
        let deployment = |with_extra: bool| {
            LocalDeployment::new(
                project,
                ReviewedFile::new(design, &team).unwrap(),
                Some(ReviewedFile::new(history, &base).unwrap()),
                with_extra.then(|| ReviewedFile::new(decision, &extra).unwrap()),
                |_, _| true,
            )
            .unwrap()
        };
        let observe = || pinned_additions(root, project, &team, Some(&base));
        let first = Box::pin(deployment(false).prepare(root, Start::Open, no_http))
            .await
            .unwrap();
        let expected = first.selection.clone();
        drop(first);
        let resume = |with_extra| deployment(with_extra).resume_selected(root, &expected, no_http);

        // Resume cannot append, even before the first runtime build.
        assert!(Box::pin(resume(true)).await.is_err());
        assert_eq!(observe().await.unwrap(), Some((expected.clone(), vec![])));
        let pending = Box::pin(deployment(true).prepare(root, Start::Open, no_http))
            .await
            .unwrap();
        drop(pending);
        assert!(Box::pin(resume(true)).await.is_err());
        assert!(Box::pin(resume(false)).await.is_err());
        assert_eq!(
            observe().await.unwrap(),
            Some((expected.clone(), vec![extra.clone()]))
        );
        assert!(
            pinned_additions(root, project, &extra, Some(&base))
                .await
                .is_err()
        );
        assert!(
            pinned_additions(root, project, &team, None)
                .await
                .unwrap()
                .is_none()
        );

        let initial = Box::pin(deployment(true).prepare(root, Start::Open, no_http))
            .await
            .unwrap();
        let runtime = Box::pin(initial.prepared.builder.build()).await.unwrap();
        assert!(Box::pin(runtime.shutdown()).await.cleanup_completed());
        drop(runtime);
        let resumed = Box::pin(resume(true)).await.unwrap();
        assert_eq!(resumed.selection, expected);
        assert_eq!(resumed.prepared.optional_reads.len(), 1);
        assert!(resumed.update.is_none());
        assert!(Box::pin(resume(true)).await.is_err());
        drop(resumed);

        // Identical team bytes after a rollback still belong to a new generation.
        let store = deployment(true).open_selection_store(root).unwrap();
        let selector = TeamSelector::new(&store, "local", project).unwrap();
        let changed = [design, b" "].concat();
        let current = selector
            .activate(
                Some(expected.revision),
                &ContentDigest::of_bytes(&changed),
                &changed,
                async |_| true,
            )
            .await
            .unwrap();
        let next = selector
            .rollback(current.revision, &team, design, async |_| true)
            .await
            .unwrap();
        assert_eq!(observe().await.unwrap(), Some((next, vec![])));
        assert!(Box::pin(resume(true)).await.is_err());
        let missing = root.join("absent");
        assert!(
            Box::pin(deployment(true).resume_selected(&missing, &expected, no_http))
                .await
                .is_err()
        );
        assert!(!missing.exists());
    }
}
