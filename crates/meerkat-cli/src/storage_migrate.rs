//! `rkat storage migrate` / `rkat storage prune` orchestration (Phase 6 of
//! the storage unification arc).
//!
//! The reusable primitives (realm maintenance fence, backup naming, report
//! shapes, divergence computation) live in `meerkat_store::migrate`; this
//! module owns the disk-realm orchestration because only the CLI sits above
//! every store crate and can run each store's normal constructor.
//!
//! The migration cases:
//!
//! 1. **Ledger baseline (auto-safe):** under the realm's exclusive
//!    maintenance fence, each store is opened through its NORMAL constructor
//!    — the guarded schema-ledger migrations ARE the structural
//!    verification, admitting only fresh domains or exact released
//!    predecessors. Dry-run reads recorded versions only and reports row
//!    presence; it does not certify a missing row as fresh or promise a
//!    future stamp.
//!    `--bridge-pre-0-8-10` adds an explicit, fenced import before this
//!    normal strict path. The importer authenticates exact historical schema
//!    prefixes and refuses unknown or malformed state atomically.
//! 2. **State-root adoption (report-only):** the dual-root resolver already
//!    uses realms where they lie; the report states each realm's root.
//! 3. **Split-brain reconciliation (manual, fail-closed):** a realm id under
//!    2+ swept roots produces a per-domain divergence report and a typed
//!    refusal. With `--apply --adopt-root <path>` every copy is fenced, the
//!    divergence is recomputed under the held fences, the archive decision
//!    is gated on a conclusive comparison, and then one root is adopted
//!    where it lies while every other copy is archived read-only under the
//!    registered backup naming (its released fence lock files ride into the
//!    archive). No synthesis, no merging.
//! 4. **Deprecated leftovers (report-only):** doctor's artifact findings
//!    plus a legacy `<home>/.rkat/sessions` directory if present.
//!    Credential stores are never read, moved, or reported.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use meerkat_core::storage_diagnostics::{DiagnoseScope, FindingSeverity, StorageFinding};
use meerkat_store::migrate::{
    self as store_migrate, DivergenceStatus, LedgerBaselineAction, LedgerBaselineEntry,
    MigrateMode, MigrateReport, PruneAction, PruneReport, RealmDirEntry, RealmMigrateReport,
    SplitBrainReport, SplitBrainResolution,
};

/// Case-5 finding codes copied into the migrate report (deprecated
/// leftovers; report-only).
const LEFTOVER_FINDING_CODES: &[&str] = &[
    meerkat_store::doctor::FINDING_BACKUP_ARTIFACT,
    meerkat_store::doctor::FINDING_QUARANTINED_INDEX,
    meerkat_store::doctor::FINDING_ORPHANED_LEASE,
    meerkat_store::doctor::FINDING_UNPARSEABLE_LEASE,
    meerkat_store::doctor::FINDING_STALE_MANIFEST_LOCK,
];

/// Options for one `storage migrate` run. Roots are resolved by the caller
/// (explicit roots, or the CLI's dual-root candidates) — this module reads
/// nothing ambient.
pub(crate) struct MigrateOptions {
    pub roots: Vec<PathBuf>,
    pub realm_filter: Option<String>,
    pub apply: bool,
    /// Opt-in, fail-closed import for authenticated durable schemas from
    /// before the v0.8.10 compatibility floor. Ordinary migration never
    /// enables this bridge implicitly.
    pub bridge_pre_0_8_10: bool,
    pub adopt_root: Option<PathBuf>,
    pub fence_wait: Duration,
    /// Legacy pre-realm `<home>/.rkat/sessions` directory to probe
    /// (report-only), resolved by the caller's bootstrap.
    pub legacy_home_sessions: Option<PathBuf>,
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Enumerate realm directories across the swept roots, deduplicating roots
/// by canonical identity. A matching directory alone never selects a realm.
fn enumerate_realms(
    roots: &[PathBuf],
    realm_filter: Option<&str>,
) -> Result<Vec<RealmDirEntry>, String> {
    let mut seen_roots: Vec<PathBuf> = Vec::new();
    let mut realms = Vec::new();
    for root in roots {
        let root_canonical = canonical(root);
        if seen_roots.contains(&root_canonical) {
            continue;
        }
        seen_roots.push(root_canonical);
        for realm in store_migrate::list_realm_dirs(root).map_err(|error| {
            format!(
                "cannot establish realm membership under {}: {error}",
                root.display()
            )
        })? {
            if !realm.matches_scope(realm_filter).map_err(|error| {
                format!("cannot select realm at {}: {error}", realm.dir.display())
            })? {
                continue;
            }
            realms.push(realm);
        }
    }
    Ok(realms)
}

/// Group realms by id, deduplicating same-directory spellings so one realm
/// reached through two root spellings never fabricates a twin.
fn group_by_realm(
    realms: Vec<RealmDirEntry>,
    report: &mut MigrateReport,
) -> BTreeMap<String, Vec<RealmDirEntry>> {
    let mut groups: BTreeMap<String, Vec<RealmDirEntry>> = BTreeMap::new();
    let mut unresolved = BTreeMap::new();
    for realm in realms {
        // A bad declaration cannot remove a possible third copy from
        // another group's inventory. Quarantine only the affected slot.
        if let Some(slot) = realm.dir.file_name()
            && let Err(error) = realm.checked_manifest()
        {
            unresolved.insert(slot.to_owned(), (realm.realm_id.clone(), error));
        }
        let entry = groups.entry(realm.realm_id.clone()).or_default();
        let dir_canonical = canonical(&realm.dir);
        if !entry
            .iter()
            .any(|existing| canonical(&existing.dir) == dir_canonical)
        {
            entry.push(realm);
        }
    }
    groups.retain(|id, _| {
        let slot = meerkat_core::sanitize_realm_id(id);
        if let Some((declared, error)) = unresolved.get(std::ffi::OsStr::new(&slot))
            && declared != id
        {
            report.errors.push(format!(
                "cannot establish every copy of realm '{id}': {error}"
            ));
            return false;
        }
        // Each group's own failures are reported by its normal pin check.
        true
    });
    for copies in groups.values_mut() {
        copies.sort_by(|a, b| a.dir.cmp(&b.dir));
    }
    groups
}

/// Run `storage migrate` over the given options and produce the report.
/// The caller renders it and maps [`MigrateReport::has_errors`] to exit 1.
pub(crate) async fn run_storage_migrate(options: MigrateOptions) -> MigrateReport {
    let mode = if options.apply {
        MigrateMode::Apply
    } else {
        MigrateMode::DryRun
    };
    let mut report = MigrateReport::new(mode, options.roots.clone());

    let mut groups = match enumerate_realms(&options.roots, options.realm_filter.as_deref()) {
        Ok(realms) => group_by_realm(realms, &mut report),
        Err(error) => {
            report.errors.push(error);
            return report;
        }
    };

    // ── Case 3: split-brain reconciliation (fail-closed). ────────────────
    let twin_ids: Vec<String> = groups
        .iter()
        .filter(|(_, copies)| copies.len() > 1)
        .map(|(realm_id, _)| realm_id.clone())
        .collect();
    let resolving = options.apply && options.adopt_root.is_some();
    for realm_id in &twin_ids {
        let Some(copies) = groups.get(realm_id).cloned() else {
            continue;
        };
        if let (true, Some(adopt_root)) = (options.apply, options.adopt_root.as_deref()) {
            // Resolution path: divergence is computed and acted on under
            // held maintenance fences (see `resolve_split_brain`).
            let (split, adopted) = resolve_split_brain(
                realm_id,
                &copies,
                adopt_root,
                options.fence_wait,
                options.bridge_pre_0_8_10,
            )
            .await;
            match adopted {
                Some(adopted) => {
                    groups.insert(realm_id.clone(), vec![adopted]);
                }
                None => {
                    let reason = match &split.resolution {
                        SplitBrainResolution::Refused { reason }
                        | SplitBrainResolution::ArchiveFailed { reason, .. } => reason.clone(),
                        _ => "split-brain resolution did not complete".to_string(),
                    };
                    report
                        .errors
                        .push(format!("split-brain realm '{realm_id}': {reason}"));
                    groups.remove(realm_id);
                }
            }
            report.split_brain.push(split);
        } else {
            // Fail-closed refusal: the unfenced comparison is advisory (no
            // archive decision rests on it) and is the whole output.
            let locations: Vec<PathBuf> = copies.iter().map(|copy| copy.dir.clone()).collect();
            let divergence_realm = realm_id.clone();
            let divergence_locations = locations.clone();
            let split = tokio::task::spawn_blocking(move || {
                store_migrate::compute_split_brain_report(&divergence_realm, &divergence_locations)
            })
            .await
            .unwrap_or_else(|join_error| {
                let mut failed = SplitBrainReport::new(realm_id.clone(), locations);
                failed
                    .errors
                    .push(format!("divergence computation failed: {join_error}"));
                failed
            });
            report.errors.push(format!(
                "split-brain realm '{realm_id}' is materialized under multiple swept roots; \
                 fail-closed refusal — rerun with `--apply --adopt-root <path>` to adopt one \
                 root and archive the other copies read-only"
            ));
            report.split_brain.push(split);
        }
    }

    if !twin_ids.is_empty() && !resolving {
        // Fail-closed: the divergence report is the whole output.
        return report;
    }

    // ── Cases 1, 2, 4 per unique realm materialization. ──────────────────
    for copies in groups.values() {
        let Some(realm) = copies.first() else {
            continue;
        };
        if copies.len() > 1 {
            continue; // unresolved twin; already reported
        }
        report.realms.push(
            migrate_realm(
                realm,
                options.apply,
                options.bridge_pre_0_8_10,
                options.fence_wait,
            )
            .await,
        );
    }

    // ── Case 5: deprecated leftovers (report-only). ──────────────────────
    let mut scope = DiagnoseScope::new(options.roots.clone());
    if let Some(filter) = &options.realm_filter {
        scope = scope.with_realm(filter.clone());
    }
    let diagnosis = meerkat_store::diagnose_disk_roots(&scope).await;
    report.findings.extend(
        diagnosis
            .findings
            .into_iter()
            .filter(|finding| LEFTOVER_FINDING_CODES.contains(&finding.code.as_str())),
    );
    if let Some(legacy_dir) = &options.legacy_home_sessions
        && legacy_dir.is_dir()
    {
        report.findings.push(
            StorageFinding::new(
                FindingSeverity::Info,
                store_migrate::FINDING_LEGACY_HOME_SESSIONS_DIR,
                "legacy pre-realm sessions directory (report-only; migrate does not move it — \
                 realm-scoped storage supersedes it)",
            )
            .with_path(legacy_dir.clone()),
        );
    }

    report
}

/// Resolve one split-brain twin under held maintenance fences: verify the
/// adopted root is one of the twin's swept roots, fence EVERY copy, compute
/// the divergence report while the fences are held (the archive decision
/// rests on a quiesced snapshot), gate archiving on a conclusive
/// comparison, then archive the non-adopted copies read-only. Returns the
/// finished report plus the adopted copy when — and only when — every
/// archive completed.
async fn resolve_split_brain(
    realm_id: &str,
    copies: &[RealmDirEntry],
    adopt_root: &Path,
    fence_wait: Duration,
    bridge_pre_0_8_10: bool,
) -> (SplitBrainReport, Option<RealmDirEntry>) {
    let locations: Vec<PathBuf> = copies.iter().map(|copy| copy.dir.clone()).collect();
    let refused = |reason: String| {
        let mut split = SplitBrainReport::new(realm_id.to_string(), locations.clone());
        split.resolution = SplitBrainResolution::Refused { reason };
        (split, None)
    };

    let adopt_canonical = canonical(adopt_root);
    let Some(adopted) = copies
        .iter()
        .find(|copy| canonical(&copy.state_root) == adopt_canonical)
        .cloned()
    else {
        return refused(format!(
            "--adopt-root {} is not one of the swept roots materializing this realm \
             (candidates: {})",
            adopt_root.display(),
            copies
                .iter()
                .map(|copy| copy.state_root.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    };

    // Every copy must have a real disk owner before taking even an
    // admission lock. A discovery row may contain a directory-name fallback.
    let mut manifests = Vec::with_capacity(copies.len());
    for copy in copies {
        let manifest = match archive_manifest(copy, bridge_pre_0_8_10 && copy.dir == adopted.dir) {
            Ok(manifest) => manifest,
            Err(error) => return refused(error),
        };
        manifests.push(manifest);
    }
    let copies = copies.to_vec();
    let realm = realm_id.to_string();
    let adopted_dir = adopted.dir.clone();
    let copy_dirs: Vec<PathBuf> = copies.iter().map(|copy| copy.dir.clone()).collect();
    let task_locations = locations.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        // Each copy's admission fence first, EXCLUSIVE and without waiting,
        // before its maintenance fence, and held through the archive
        // renames: an admission's hold of any copy refuses the resolution,
        // and only the archive moves a live admission.lock, while it holds
        // it.
        let mut admission = Vec::with_capacity(copy_dirs.len());
        for (copy, manifest) in copies.iter().zip(&manifests) {
            match copy_admission_fence(copy, &manifest.realm) {
                Ok(guard) => admission.push(guard),
                Err(reason) => {
                    let mut split = SplitBrainReport::new(realm, task_locations);
                    split.resolution = SplitBrainResolution::Refused { reason };
                    return (split, None);
                }
            }
        }
        // Fence EVERY copy BEFORE the comparison and hold through the
        // archive renames; copies arrive sorted, so two racing migrators
        // acquire in the same global order.
        let mut fences = Vec::with_capacity(copy_dirs.len());
        for dir in &copy_dirs {
            match store_migrate::RealmMaintenanceFence::acquire(dir, fence_wait) {
                Ok(fence) => fences.push(Some(fence)),
                Err(error) => {
                    let mut split = SplitBrainReport::new(realm, task_locations);
                    split.resolution = SplitBrainResolution::Refused {
                        reason: format!(
                            "maintenance fence not acquirable for {}: {error}",
                            dir.display()
                        ),
                    };
                    return (split, None);
                }
            }
        }

        // The pin we fenced must still be the pin we inspected, including
        // provider, format and governance. No archive can precede this check.
        for (copy, expected) in copies.iter().zip(&manifests) {
            if let Err(error) = confirm_manifest(copy, expected) {
                let mut split = SplitBrainReport::new(realm, task_locations);
                split.resolution = SplitBrainResolution::Refused { reason: error };
                return (split, None);
            }
        }
        let mut split = store_migrate::compute_split_brain_report(&realm, &task_locations);
        if !split.comparison_is_conclusive() {
            // An unreadable side may hold the only copy of content the
            // report cannot account for; no archive decision may rest on it.
            split.resolution = SplitBrainResolution::Refused {
                reason: "divergence comparison is inconclusive (unreadable entries poisoned \
                         it); repair the read failures in the report and rerun"
                    .to_string(),
            };
            return (split, None);
        }

        // Successful archives accumulate here so a later failure keeps them
        // visible (`ArchiveFailed`) instead of discarding them.
        let mut archived: Vec<PathBuf> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        for (index, dir) in copy_dirs.iter().enumerate() {
            if *dir == adopted_dir {
                continue;
            }
            // Release this copy's fence right before the rename: the fence
            // holds open lock-file handles inside the directory, and a
            // directory with open handles cannot be renamed on Windows.
            // Quiescence is already established; the fences on the other
            // copies stay held until every archive completes. The released
            // lock files ride into the archive.
            fences[index] = None;
            match store_migrate::archive_path_read_only_reported(dir, "split-brain") {
                Ok(archive) => {
                    warnings.extend(archive.warnings);
                    archived.push(archive.archive);
                }
                Err(error) => {
                    split.errors.extend(warnings);
                    split.resolution = SplitBrainResolution::ArchiveFailed {
                        adopted: adopted_dir,
                        archived,
                        reason: format!("archive of {} failed: {error}", dir.display()),
                    };
                    return (split, None);
                }
            }
        }
        drop(fences);
        drop(admission);
        // Post-rename hardening/durability warnings are report-only; the
        // report has no separate warning slot, so they ride the split-brain
        // `errors` (which `MigrateReport::has_errors` does not count).
        split.errors.extend(warnings);
        split.resolution = SplitBrainResolution::Archived {
            adopted: adopted_dir,
            archived,
        };
        (split, Some(adopted))
    })
    .await;

    match outcome {
        Ok(result) => result,
        Err(join_error) => refused(format!("archive task failed: {join_error}")),
    }
}

fn archive_manifest(
    copy: &RealmDirEntry,
    require_sqlite: bool,
) -> Result<meerkat_store::RealmManifest, String> {
    let pin = copy
        .checked_manifest()
        .map_err(|error| format!("invalid realm copy {}: {error}", copy.dir.display()))?;
    #[cfg(feature = "session-store")]
    if let meerkat_store::RealmManifestPin::Builtin(manifest) = pin {
        use meerkat_store::RealmBackend;
        match manifest.backend {
            RealmBackend::Sqlite => return Ok(manifest),
            RealmBackend::Jsonl if !require_sqlite && cfg!(feature = "jsonl-store") => {
                return Ok(manifest);
            }
            _ => {}
        }
    }
    #[cfg(not(feature = "session-store"))]
    let _ = (pin, require_sqlite);
    Err(format!(
        "{} is not a disk realm supported by this migration",
        copy.dir.display()
    ))
}

fn confirm_manifest(
    copy: &RealmDirEntry,
    expected: &meerkat_store::RealmManifest,
) -> Result<(), String> {
    let current = copy
        .checked_manifest()
        .map_err(|error| format!("cannot recheck {}: {error}", copy.dir.display()))?;
    if current.as_builtin() != Some(expected) {
        return Err(format!(
            "realm manifest changed while fencing {}",
            copy.dir.display()
        ));
    }
    Ok(())
}

/// Take R for the identity the store verified, never for a name parsed
/// from the directory in which discovery found the copy.
fn copy_admission_fence(
    copy: &RealmDirEntry,
    realm: &meerkat_core::RealmId,
) -> Result<std::sync::Arc<meerkat_core::AdmissionGuard>, String> {
    let dir = &copy.dir;
    let state_root = &copy.state_root;
    let fence = meerkat_core::AdmissionFence::realm(state_root, realm)
        .map_err(|refusal| format!("admission fence of {}: {refusal}", dir.display()))?;
    if fence.directory() != dir {
        return Err(format!("admission fence does not cover {}", dir.display()));
    }
    meerkat_core::AdmissionGuard::try_acquire(vec![fence]).map_err(|refusal| {
        format!(
            "admission fence of {} not acquirable: {refusal}",
            dir.display()
        )
    })
}

/// Fold a read-only ledger baseline into the per-realm report: rows become
/// ledger entries under `action_of`, read failures become per-realm errors
/// (a corrupt database is never laundered into a missing ledger the report
/// could call missing-row), and future-versioned domains become refusals
/// exactly as `--apply`'s guarded constructors would refuse them
/// (`SchemaFromTheFuture`) — their rows report-only, never missing-row.
fn fold_ledger_baseline(
    baseline: &store_migrate::RealmLedgerBaseline,
    entry: &mut RealmMigrateReport,
    action_of: impl Fn(&store_migrate::LedgerDomainReading) -> LedgerBaselineAction,
) {
    entry.errors.extend(baseline.errors.iter().cloned());
    for future in &baseline.future {
        entry.errors.push(format!(
            "refusing domain '{}' in {}: schema is from the future (file has version {}, this \
             binary supports up to {})",
            future.domain,
            future.database.display(),
            future.found,
            future.supported
        ));
    }
    for row in &baseline.rows {
        let action = if baseline
            .future
            .iter()
            .any(|future| future.database == row.database && future.domain == row.domain)
        {
            LedgerBaselineAction::ReportOnly
        } else {
            action_of(row)
        };
        let mut ledger_entry =
            LedgerBaselineEntry::new(row.database.clone(), row.domain.clone(), action);
        ledger_entry.before = row.version;
        entry.ledger.push(ledger_entry);
    }
}

/// Report-only entries for per-mob databases (`mobs/*.db`): their ledger
/// versions are read, but v1 never opens mob stores offline — the owning
/// store converges each file on its next open.
fn mob_report_only_entries(realm_dir: &Path, entry: &mut RealmMigrateReport) {
    let inventory = store_migrate::enumerate_realm_sqlite_inventory(realm_dir);
    let mobs = realm_dir.join("mobs");
    let mut databases = inventory
        .files
        .into_iter()
        .filter(|path| path.starts_with(&mobs))
        .peekable();
    if databases.peek().is_none() {
        return;
    }
    for database in databases {
        let rows = match store_migrate::read_domain_versions(&database) {
            Ok(rows) => rows.unwrap_or_default(),
            Err(error) => {
                entry.errors.push(format!(
                    "ledger unreadable for {}: {error}",
                    database.display()
                ));
                continue;
            }
        };
        let version = rows
            .into_iter()
            .find(|(domain, _)| domain == "mob")
            .map(|(_, version)| version);
        let mut ledger_entry =
            LedgerBaselineEntry::new(database, "mob", LedgerBaselineAction::ReportOnly);
        ledger_entry.before = version;
        entry.ledger.push(ledger_entry);
    }
    entry.notes.push(
        "mob databases are report-only in v1; the owning mob store converges each file on its \
         next open"
            .to_string(),
    );
}

/// Cases 1 and 2 for one realm materialization.
async fn migrate_realm(
    realm: &RealmDirEntry,
    apply: bool,
    bridge_pre_0_8_10: bool,
    fence_wait: Duration,
) -> RealmMigrateReport {
    let mut entry = RealmMigrateReport::new(realm.realm_id.clone(), realm.dir.clone());
    entry.backend = realm.backend.clone();
    // Case 2: state-root adoption is report-only — the realm is used where
    // it lies (the phase-2 dual-root resolver's steady state).
    entry.notes.push(format!(
        "state-root adoption: realm is used where it lies (state root {})",
        realm.state_root.display()
    ));

    let pin = match realm.checked_manifest() {
        Ok(pin) => pin,
        Err(error) => {
            entry
                .errors
                .push(format!("cannot verify realm manifest: {error}"));
            return entry;
        }
    };
    let meerkat_store::RealmManifestPin::Builtin(manifest) = pin else {
        if bridge_pre_0_8_10 {
            entry
                .errors
                .push("--bridge-pre-0-8-10 requires a built-in SQLite realm".to_string());
            return entry;
        }
        entry
            .notes
            .push("external storage provider: report-only".to_string());
        return entry;
    };
    #[cfg(feature = "session-store")]
    {
        if bridge_pre_0_8_10 && manifest.backend != meerkat_store::RealmBackend::Sqlite {
            entry.errors.push(format!(
                "--bridge-pre-0-8-10 is supported only for realms whose manifest selects backend \
                 'sqlite'; realm '{}' selects backend '{}'",
                realm.realm_id,
                manifest.backend.as_str()
            ));
            return entry;
        }
        if manifest.backend == meerkat_store::RealmBackend::Memory {
            entry
                .notes
                .push("memory backend: no durable storage; nothing to migrate".to_string());
            return entry;
        }
    }

    if !apply {
        dry_run_realm(realm, &mut entry).await;
        mob_report_only_entries(&realm.dir, &mut entry);
        return entry;
    }

    apply_realm(realm, &manifest, bridge_pre_0_8_10, fence_wait, &mut entry).await;
    mob_report_only_entries(&realm.dir, &mut entry);
    entry
}

/// Case 1 dry-run: read-only ledger baseline. The database bytes are
/// untouched.
async fn dry_run_realm(realm: &RealmDirEntry, entry: &mut RealmMigrateReport) {
    let dir = realm.dir.clone();
    match tokio::task::spawn_blocking(move || store_migrate::read_realm_ledger_baseline(&dir)).await
    {
        Ok(baseline) => fold_ledger_baseline(&baseline, entry, |row| {
            if row.version.is_some() {
                LedgerBaselineAction::Recorded
            } else {
                LedgerBaselineAction::MissingRow
            }
        }),
        Err(join_error) => entry
            .errors
            .push(format!("ledger baseline read failed: {join_error}")),
    }
}

/// Apply: fence the realm, optionally run the explicit pre-floor importer,
/// then run every store's normal constructor. The guarded ledger migrations
/// are the structural verification.
#[cfg(feature = "session-store")]
async fn apply_realm(
    realm: &RealmDirEntry,
    manifest: &meerkat_store::RealmManifest,
    bridge_pre_0_8_10: bool,
    fence_wait: Duration,
    entry: &mut RealmMigrateReport,
) {
    // Exclusive maintenance fence over every database in the realm (waits
    // for in-flight per-operation guards to drain; foreign holders surface
    // typed).
    let fence_dir = realm.dir.clone();
    let fence = match tokio::task::spawn_blocking(move || {
        let fence = store_migrate::RealmMaintenanceFence::acquire(&fence_dir, fence_wait)?;
        store_migrate::enumerate_realm_sqlite_inventory(&fence_dir).require_complete()?;
        Ok::<_, meerkat_store::StoreError>(fence)
    })
    .await
    {
        Ok(Ok(fence)) => fence,
        Ok(Err(error)) => {
            entry
                .errors
                .push(format!("maintenance fence not acquirable: {error}"));
            return;
        }
        Err(join_error) => {
            entry
                .errors
                .push(format!("maintenance fence not acquirable: {join_error}"));
            return;
        }
    };

    if let Err(error) = confirm_manifest(realm, manifest) {
        entry.errors.push(error);
        return;
    }
    let before_dir = realm.dir.clone();
    let before = match tokio::task::spawn_blocking(move || {
        store_migrate::read_realm_ledger_baseline(&before_dir)
    })
    .await
    {
        Ok(baseline) => {
            // Read failures surface; the guarded constructors below own the
            // future-version refusals on apply.
            entry.errors.extend(baseline.errors.iter().cloned());
            baseline.rows
        }
        Err(join_error) => {
            entry
                .errors
                .push(format!("ledger baseline read failed: {join_error}"));
            Vec::new()
        }
    };

    let mut bridge_report = None;
    let fence = if bridge_pre_0_8_10 {
        let bridge_root = realm.state_root.clone();
        let bridge_realm = realm.realm_id.clone();
        let bridged = tokio::task::spawn_blocking(move || {
            let result =
                meerkat::bridge_pre_0_8_10_realm_storage_in(&bridge_root, &bridge_realm, &fence);
            (fence, result)
        })
        .await;
        match bridged {
            Ok((fence, Ok(report))) => {
                bridge_report = Some(report);
                fence
            }
            Ok((_fence, Err(error))) => {
                // Whole-realm preflight refusal: this fires before the first
                // domain write, so there is no per-domain progress to report.
                entry.errors.push(format!(
                    "pre-v0.8.10 bridge refused before any domain was written: {error}"
                ));
                return;
            }
            Err(join_error) => {
                entry
                    .errors
                    .push(format!("pre-v0.8.10 bridge task failed: {join_error}"));
                return;
            }
        }
    } else {
        fence
    };
    // Every domain that committed is reported even when a later domain
    // refused: each domain owns its own transaction, so durable progress
    // already landed and a caller who is told nothing happened would be
    // told a falsehood.
    let bridge_incomplete = bridge_report
        .as_ref()
        .is_some_and(|report| !report.is_complete());
    if let Some(bridge_report) = bridge_report.as_ref() {
        for database in &bridge_report.inactive_databases {
            entry.notes.push(format!(
                "pre-v0.8.10 bridge: skipped inactive database {} because the realm manifest's \
                 selected backend does not authorize it",
                database.display()
            ));
        }
        let mut changed = 0_usize;
        for domain in bridge_report.domains.iter().filter(|domain| {
            domain.ledger_established
                || domain.from_version != domain.to_version
                || domain.prepared_rows > 0
        }) {
            changed += 1;
            let prepared = if domain.prepared_rows == 0 {
                String::new()
            } else {
                format!(
                    " and rewrote {} legacy durable payload row(s)",
                    domain.prepared_rows
                )
            };
            if domain.ledger_established && domain.from_version == domain.to_version {
                entry.notes.push(format!(
                    "pre-v0.8.10 bridge: authenticated exact current version {} for domain '{}' \
                     in {} and established its missing ledger row{}",
                    domain.to_version,
                    domain.domain,
                    domain.database.display(),
                    prepared
                ));
            } else if domain.ledger_established {
                entry.notes.push(format!(
                    "pre-v0.8.10 bridge: authenticated and migrated domain '{}' in {} from \
                     version {} to {}, then established its ledger row{}",
                    domain.domain,
                    domain.database.display(),
                    domain.from_version,
                    domain.to_version,
                    prepared
                ));
            } else if domain.from_version != domain.to_version {
                entry.notes.push(format!(
                    "pre-v0.8.10 bridge: authenticated and migrated already-ledgered domain '{}' \
                     in {} from version {} to {}{}",
                    domain.domain,
                    domain.database.display(),
                    domain.from_version,
                    domain.to_version,
                    prepared
                ));
            } else {
                entry.notes.push(format!(
                    "pre-v0.8.10 bridge: rewrote {} legacy durable payload row(s) in \
                     already-current domain '{}' in {}",
                    domain.prepared_rows,
                    domain.domain,
                    domain.database.display()
                ));
            }
        }
        if changed == 0 && bridge_report.is_complete() {
            entry.notes.push(
                "pre-v0.8.10 bridge: no domain required pre-floor import; normal strict \
                 migration continued"
                    .to_string(),
            );
        }
        // Records left behind are surfaced individually, never summarised
        // away. The domain landed and the realm opens, but this is durable
        // state the binary now cannot read, and an operator told only "3
        // domains migrated" would never learn it existed.
        for (domain, refusal) in bridge_report.records_left_behind() {
            entry.notes.push(format!(
                "pre-v0.8.10 bridge: domain '{}' could not carry forward {}: {}. Its bytes are \
                 untouched on disk - nothing later in this bridge rewrites or retires a record \
                 it refused - so the realm opens without it and any session that depends on it \
                 may not resume",
                domain, refusal.record, refusal.reason
            ));
        }
        for failure in &bridge_report.failures {
            entry.errors.push(format!(
                "pre-v0.8.10 bridge: refused domain '{}' in {} ({}): {}",
                failure.domain,
                failure.database.display(),
                failure.refusal.as_str(),
                failure.detail
            ));
        }
        if bridge_incomplete && changed > 0 {
            entry.notes.push(format!(
                "pre-v0.8.10 bridge: {changed} domain(s) above committed durably and are not \
                 rolled back by the refusals below; re-running the bridge after the refusal is \
                 resolved resumes from that state"
            ));
        }
    }
    if bridge_incomplete {
        return;
    }

    // Case 1: normal constructors via the facade bundle (sessions, schedule,
    // runtime, workgraph, blobs) — plus the stores the bundle does not own.
    let opened =
        meerkat::open_realm_persistence_in(&realm.state_root, &realm.realm_id, None, None).await;
    let bundle = match opened {
        Ok((_manifest, bundle)) => bundle,
        Err(error) => {
            entry
                .errors
                .push(format!("realm store open failed: {error}"));
            drop(fence);
            return;
        }
    };

    let memory_db = realm.dir.join("memory").join("memory.sqlite3");
    if memory_db.is_file() {
        #[cfg(feature = "memory-store")]
        {
            let memory_dir = realm.dir.join("memory");
            match tokio::task::spawn_blocking(move || meerkat::HnswMemoryStore::open(&memory_dir))
                .await
            {
                Ok(Ok(_store)) => {}
                Ok(Err(error)) => entry
                    .errors
                    .push(format!("memory store open failed: {error}")),
                Err(join_error) => entry
                    .errors
                    .push(format!("memory store open failed: {join_error}")),
            }
        }
        #[cfg(not(feature = "memory-store"))]
        entry.notes.push(
            "memory database present but this build lacks the memory-store feature; report-only"
                .to_string(),
        );
    }
    let tasks_db = realm.dir.join("tasks.db");
    if tasks_db.is_file() {
        use meerkat::TaskStore as _;
        let task_store = meerkat::SqliteTaskStore::unscoped(&tasks_db);
        if let Err(error) = task_store.list().await {
            entry
                .errors
                .push(format!("task store open failed: {error}"));
        }
    }
    let index_db = realm
        .dir
        .join("sessions_jsonl")
        .join("session_index.sqlite3");
    if manifest.backend == meerkat_store::RealmBackend::Jsonl
        && index_db.is_file()
        && let Err(error) = tokio::task::spawn_blocking(move || {
            meerkat_store::index::SqliteSessionIndex::open(index_db)
        })
        .await
        .map_err(|join_error| meerkat_store::StoreError::Internal(join_error.to_string()))
        .and_then(|result| result.map(|_| ()))
    {
        entry
            .errors
            .push(format!("session index open failed: {error}"));
    }

    drop(bundle);

    // Ledger entries: before → after per database × domain.
    let after_dir = realm.dir.clone();
    let after = match tokio::task::spawn_blocking(move || {
        store_migrate::read_realm_ledger_baseline(&after_dir)
    })
    .await
    {
        Ok(baseline) => {
            // The before read already reported still-standing failures.
            for error in &baseline.errors {
                if !entry.errors.contains(error) {
                    entry.errors.push(error.clone());
                }
            }
            baseline.rows
        }
        Err(join_error) => {
            entry
                .errors
                .push(format!("ledger baseline read failed: {join_error}"));
            Vec::new()
        }
    };
    let before_of = |database: &Path, domain: &str| -> Option<i64> {
        before
            .iter()
            .find(|row| row.database == database && row.domain == domain)
            .and_then(|row| row.version)
    };
    for row in after {
        let before_version = before_of(&row.database, &row.domain);
        let action = if row.version == before_version {
            LedgerBaselineAction::AlreadyCurrent
        } else {
            LedgerBaselineAction::Stamped
        };
        let mut ledger_entry = LedgerBaselineEntry::new(row.database, row.domain, action);
        ledger_entry.before = before_version;
        ledger_entry.after = row.version;
        entry.ledger.push(ledger_entry);
    }

    drop(fence);
}

#[cfg(not(feature = "session-store"))]
async fn apply_realm(
    _realm: &RealmDirEntry,
    _manifest: &meerkat_store::RealmManifest,
    _bridge_pre_0_8_10: bool,
    _fence_wait: Duration,
    entry: &mut RealmMigrateReport,
) {
    entry.errors.push(
        "this rkat build lacks the session-store feature; `storage migrate --apply` is \
         unavailable"
            .to_string(),
    );
}

// ─────────────────────────────────────────────────────────────────────────
// `storage prune`
// ─────────────────────────────────────────────────────────────────────────

/// Options for one `storage prune` run.
pub(crate) struct PruneOptions {
    pub roots: Vec<PathBuf>,
    pub apply: bool,
    pub older_than_days: u64,
    /// `--realm` scope: only this realm's artifacts are eligible.
    pub realm_filter: Option<String>,
}

/// Run `storage prune`: enumerate registered maintenance artifacts
/// (`*.pre-*` backups and `*.corrupt-*` quarantines) under the swept roots;
/// with `--apply`, delete those at least `older_than_days` old. Nothing
/// outside the registered naming patterns is ever touched.
pub(crate) async fn run_storage_prune(options: PruneOptions) -> PruneReport {
    let roots = options.roots.clone();
    let realm_filter = options.realm_filter.clone();
    let mode = if options.apply {
        MigrateMode::Apply
    } else {
        MigrateMode::DryRun
    };
    let mut report = PruneReport::new(mode, options.roots, options.older_than_days);
    let mut artifacts = match tokio::task::spawn_blocking(move || {
        store_migrate::enumerate_maintenance_artifacts_filtered(&roots, realm_filter.as_deref())
    })
    .await
    {
        Ok(Ok(artifacts)) => artifacts,
        Ok(Err(error)) => {
            report
                .errors
                .push(format!("cannot enumerate maintenance artifacts: {error}"));
            return report;
        }
        Err(error) => {
            report
                .errors
                .push(format!("maintenance enumeration did not complete: {error}"));
            return report;
        }
    };

    for artifact in &mut artifacts {
        if artifact.age_days < options.older_than_days {
            artifact.action = PruneAction::Kept;
            continue;
        }
        if !options.apply {
            artifact.action = PruneAction::WouldDelete;
            continue;
        }
        let path = artifact.path.clone();
        match tokio::task::spawn_blocking(move || store_migrate::remove_maintenance_artifact(&path))
            .await
        {
            Ok(Ok(())) => artifact.action = PruneAction::Deleted,
            Ok(Err(error)) => {
                artifact.action = PruneAction::DeleteFailed;
                report.errors.push(format!(
                    "failed to delete {}: {error}",
                    artifact.path.display()
                ));
            }
            Err(join_error) => {
                artifact.action = PruneAction::DeleteFailed;
                report.errors.push(format!(
                    "failed to delete {}: {join_error}",
                    artifact.path.display()
                ));
            }
        }
    }
    report.artifacts = artifacts;
    report
}

// ─────────────────────────────────────────────────────────────────────────
// Text rendering (per-realm grouping; --json serializes the report types).
// ─────────────────────────────────────────────────────────────────────────

fn describe_status(status: &DivergenceStatus) -> String {
    match status {
        DivergenceStatus::Equal => "equal".to_string(),
        DivergenceStatus::Divergent => "divergent".to_string(),
        DivergenceStatus::OnlyIn { location } => format!("only in {}", location.display()),
        _ => "unknown".to_string(),
    }
}

fn describe_ledger_action(action: LedgerBaselineAction) -> &'static str {
    match action {
        LedgerBaselineAction::MissingRow => "missing-row",
        LedgerBaselineAction::Recorded => "recorded",
        LedgerBaselineAction::Stamped => "stamped",
        LedgerBaselineAction::AlreadyCurrent => "already-current",
        LedgerBaselineAction::ReportOnly => "report-only",
        _ => "unknown",
    }
}

fn describe_version(version: Option<i64>) -> String {
    version.map_or_else(|| "none".to_string(), |value| value.to_string())
}

/// Human-readable migrate report, grouped per realm.
pub(crate) fn print_migrate_report_text(report: &MigrateReport) {
    let mode = match report.mode {
        MigrateMode::Apply => "apply",
        _ => "dry-run",
    };
    println!(
        "Storage migrate ({mode}) over {} root(s):",
        report.swept_roots.len()
    );
    for root in &report.swept_roots {
        println!("  {}", root.display());
    }
    println!();

    for split in &report.split_brain {
        println!("Split-brain realm '{}':", split.realm);
        for location in &split.locations {
            println!("  copy: {}", location.display());
        }
        println!(
            "  sessions: {} equal across all copies",
            split.sessions_equal
        );
        for session in &split.sessions {
            println!(
                "    {}: {}",
                session.session_id,
                describe_status(&session.status)
            );
        }
        for file in &split.files {
            println!("  file {}: {}", file.file, describe_status(&file.status));
        }
        match &split.resolution {
            SplitBrainResolution::Refused { reason } => {
                println!("  resolution: REFUSED — {reason}");
            }
            SplitBrainResolution::Archived { adopted, archived } => {
                println!("  resolution: adopted {}", adopted.display());
                for archive in archived {
                    println!("    archived read-only: {}", archive.display());
                }
            }
            SplitBrainResolution::ArchiveFailed {
                adopted,
                archived,
                reason,
            } => {
                println!("  resolution: ARCHIVE FAILED — {reason}");
                println!("    adopted (untouched): {}", adopted.display());
                for archive in archived {
                    println!(
                        "    archived read-only before the failure: {}",
                        archive.display()
                    );
                }
            }
            _ => println!("  resolution: unknown"),
        }
        for error in &split.errors {
            println!("  error: {error}");
        }
        println!();
    }

    for realm in &report.realms {
        println!(
            "Realm '{}'  backend={}  at {}",
            realm.realm,
            realm.backend.as_deref().unwrap_or("unknown"),
            realm.root.display()
        );
        for entry in &realm.ledger {
            let database = entry
                .database
                .strip_prefix(&realm.root)
                .map(|relative| relative.display().to_string())
                .unwrap_or_else(|_| entry.database.display().to_string());
            println!(
                "  ledger {database} [{}]: {} -> {} ({})",
                entry.domain,
                describe_version(entry.before),
                describe_version(entry.after),
                describe_ledger_action(entry.action)
            );
        }
        for note in &realm.notes {
            println!("  note: {note}");
        }
        for error in &realm.errors {
            println!("  error: {error}");
        }
        println!();
    }

    if !report.findings.is_empty() {
        println!("Leftovers (report-only):");
        for finding in &report.findings {
            let path = finding
                .path
                .as_ref()
                .map(|path| format!(" at {}", path.display()))
                .unwrap_or_default();
            println!("  [{}] {}{path}", finding.code, finding.message);
        }
        println!();
    }

    let error_count = report.errors.len()
        + report
            .realms
            .iter()
            .map(|realm| realm.errors.len())
            .sum::<usize>();
    for error in &report.errors {
        println!("error: {error}");
    }
    println!("storage migrate: {error_count} error(s)");
}

/// Human-readable prune report.
pub(crate) fn print_prune_report_text(report: &PruneReport) {
    let mode = match report.mode {
        MigrateMode::Apply => "apply",
        _ => "dry-run",
    };
    println!(
        "Storage prune ({mode}, older than {} day(s)) over {} root(s):",
        report.older_than_days,
        report.swept_roots.len()
    );
    for root in &report.swept_roots {
        println!("  {}", root.display());
    }
    println!();
    if report.artifacts.is_empty() {
        println!("No registered maintenance artifacts found.");
    }
    for artifact in &report.artifacts {
        let action = match artifact.action {
            PruneAction::WouldDelete => "would delete",
            PruneAction::Deleted => "deleted",
            PruneAction::Kept => "kept (younger than threshold)",
            PruneAction::DeleteFailed => "DELETE FAILED",
            _ => "unknown",
        };
        println!(
            "  {}  {} bytes, {} day(s) old — {action}",
            artifact.path.display(),
            artifact.bytes,
            artifact.age_days
        );
    }
    for error in &report.errors {
        println!("error: {error}");
    }
    println!("storage prune: {} error(s)", report.errors.len());
}
