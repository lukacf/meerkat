//! Per-file schema migration ledger.
//!
//! Every SQLite file carries a `meerkat_schema(domain TEXT PRIMARY KEY,
//! version INTEGER NOT NULL)` table with exactly one row per schema domain.
//! Each store registers its ordered migrations, the exact released versions
//! it may upgrade, and every `main.sqlite_schema` object it owns.
//!
//! # The pinned transaction protocol
//!
//! Idempotent migration functions alone do not make concurrent opens safe,
//! so the runner pins a minimal protocol (consumed unchanged by downstream
//! adopters):
//!
//! 1. exactly one ledger row per domain;
//! 2. `BEGIN IMMEDIATE`;
//! 3. re-read the version *inside* that transaction;
//! 4. reject a future version before any mutation
//!    ([`SqliteStoreError::SchemaFromTheFuture`]);
//! 5. execute the pending migrations and the ledger update atomically in the
//!    same transaction — custody is verified with a runner-owned savepoint
//!    around each body, so a body that COMMITs or ROLLBACKs underneath the
//!    runner is refused ([`SqliteStoreError::MigrationBrokeTransaction`])
//!    even when it re-BEGINs a fresh transaction afterwards.
//!
//! A table merely *named* `meerkat_schema` is not trusted: before any read
//! the pinned column shape is validated against `main`'s catalog, versions
//! must be positive, and at most one row may exist per domain
//! ([`SqliteStoreError::LedgerMalformed`] otherwise). All ledger SQL is
//! `main.`-qualified, so a TEMP table shadowing the name can neither satisfy
//! nor bypass the ledger.
//!
//! Concurrent opens race safely: the loser's in-transaction re-read sees the
//! winner's committed version and applies nothing.
//! An already-current domain is verified in a read-only snapshot first;
//! it needs no writer reservation. If migration is needed, that snapshot is
//! dropped before BEGIN IMMEDIATE and eligibility is re-read from scratch.
//!
//! # Compatibility floor
//!
//! A missing domain row is accepted only when none of that domain's declared
//! objects exist. That is a fresh domain (possibly in a file containing
//! foreign co-tenant domains), so its dedicated `initialize_current`
//! function may build the current shape directly. A missing row plus an
//! owned table, index, trigger, or view is refused as
//! [`SqliteStoreError::UnledgeredDomainObjects`]; this runner never infers a
//! version from ambient DDL or stamps an unauthenticated historical shape.
//!
//! A present row may be current or one of the exact released predecessor
//! versions declared by the domain. Pre-floor versions and gaps are refused
//! as [`SqliteStoreError::UnsupportedSchemaPredecessor`]. Eligibility is
//! re-established under the same `BEGIN IMMEDIATE` transaction as the DDL
//! and ledger update. The ledger table itself is not created until after that
//! decision, so a refusal leaves both schema and ledger unchanged.
//!
//! Foreign domain rows (other stores co-tenanting the same file) are never
//! read or written; the ledger keys strictly by domain name.

use rusqlite::{Connection, OptionalExtension, Transaction};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

use crate::error::{BridgeEligibility, CurrentCatalogUnavailability, SqliteStoreError};

const CREATE_LEDGER_SQL: &str = "CREATE TABLE IF NOT EXISTS main.meerkat_schema (
    domain TEXT PRIMARY KEY,
    version INTEGER NOT NULL
)";

/// Custody marker established inside the runner's transaction immediately
/// before each migration body. A savepoint is discarded when its enclosing
/// transaction ends — by COMMIT or ROLLBACK alike — so it survives the body
/// exactly when the runner's transaction does.
const CUSTODY_SAVEPOINT_SQL: &str = "SAVEPOINT meerkat_migration_custody";
const CUSTODY_RELEASE_SQL: &str = "RELEASE SAVEPOINT meerkat_migration_custody";

/// One schema migration step for a domain.
#[derive(Debug)]
pub struct Migration {
    /// Target version this migration brings the domain to. Versions are
    /// contiguous and start at 1.
    pub version: i64,
    /// Stable human-readable name (shows up in errors and reports).
    pub name: &'static str,
    /// The migration body. Runs inside the runner's IMMEDIATE transaction;
    /// it must not end that transaction (nested savepoints of its own are
    /// fine). Bodies lifted from historical upgrade functions keep their
    /// internal idempotence guards.
    pub apply: fn(&Transaction<'_>) -> Result<(), rusqlite::Error>,
}

/// Frozen verifier for one released predecessor version.
#[derive(Debug)]
pub struct SchemaPredecessor {
    pub version: i64,
    pub verify: fn(&Connection) -> Result<(), String>,
}

/// SQLite catalog object kind owned by a schema domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaObjectKind {
    Table,
    Index,
    Trigger,
    View,
}

impl SchemaObjectKind {
    fn sqlite_name(self) -> &'static str {
        match self {
            Self::Table => "table",
            Self::Index => "index",
            Self::Trigger => "trigger",
            Self::View => "view",
        }
    }
}

/// One exact `main.sqlite_schema` object name owned by a domain.
///
/// Names are the eligibility boundary, not merely documentation: any object
/// using one of these names makes an unledgered domain non-fresh, including
/// an object of the wrong kind. The expected kind is retained for validation
/// and health-visible diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchemaObject {
    pub kind: SchemaObjectKind,
    pub name: &'static str,
}

/// A store's schema domain: its ledger name plus the ordered migration list.
#[derive(Debug)]
pub struct SchemaDomain {
    /// Ledger key. Kebab-case, stable forever (it is persisted in files).
    pub name: &'static str,
    /// Ordered migrations, versions contiguous from 1.
    pub migrations: &'static [Migration],
    /// Initialize a genuinely fresh domain directly at the current schema.
    ///
    /// This is intentionally separate from historical upgrades. A current
    /// base initializer may already contain objects that a released
    /// predecessor transition creates or rebuilds; replaying the transition
    /// on fresh state would either collide or weaken strict collision
    /// detection with idempotent DDL.
    pub initialize_current: fn(&Transaction<'_>) -> Result<(), rusqlite::Error>,
    /// Exact existing released versions that this binary may open. The
    /// current supported version is included for an explicit manifest even
    /// though it needs no migration.
    pub allowed_existing_versions: &'static [i64],
    /// Exact catalog verifiers for every allowed version below current.
    pub released_predecessors: &'static [SchemaPredecessor],
    /// Exact source versions the explicit offline bridge may infer for an
    /// unledgered file of this domain.
    ///
    /// This is an authority boundary, not a convenience: catalog equality
    /// alone cannot prove whether a data-only migration ran, so a version
    /// absent from this list is never inferred even when its DDL fingerprint
    /// matches. It lives on the domain rather than at the call site because
    /// two answers to "which release wrote this catalog" is exactly the defect
    /// this field exists to prevent: [`Self::bridge_eligibility`] decides what
    /// an operator is told, [`bridge_unledgered_domain`] decides what runs,
    /// and both read this one list.
    pub bridge_recoverable_versions: &'static [i64],
    /// Complete set of catalog objects owned by this domain across its
    /// current schema. Foreign co-tenant objects are deliberately absent.
    pub owned_objects: &'static [SchemaObject],
    /// Names owned by supported predecessors but intentionally absent from
    /// the current schema. They remain reserved for fresh-domain detection
    /// and predecessor fingerprints.
    pub retired_objects: &'static [SchemaObject],
}

impl SchemaDomain {
    /// Highest version this binary knows for the domain.
    pub fn supported_version(&self) -> i64 {
        self.migrations.last().map_or(0, |m| m.version)
    }

    fn validate(&self) -> Result<(), SqliteStoreError> {
        for (idx, migration) in self.migrations.iter().enumerate() {
            let expected = idx as i64 + 1;
            if migration.version != expected {
                return Err(SqliteStoreError::InvalidMigrationList {
                    domain: self.name.to_string(),
                    detail: format!(
                        "migration at position {idx} has version {}, expected {expected} \
                         (versions must be contiguous from 1)",
                        migration.version
                    ),
                });
            }
        }
        let supported = self.supported_version();
        let mut previous = None;
        for &version in self.allowed_existing_versions {
            if version <= 0 || version > supported {
                return Err(SqliteStoreError::InvalidMigrationList {
                    domain: self.name.to_string(),
                    detail: format!(
                        "allowed existing version {version} is outside 1..={supported}"
                    ),
                });
            }
            if previous.is_some_and(|value| value >= version) {
                return Err(SqliteStoreError::InvalidMigrationList {
                    domain: self.name.to_string(),
                    detail: "allowed existing versions must be strictly increasing".to_string(),
                });
            }
            previous = Some(version);
        }
        if !self.allowed_existing_versions.contains(&supported) {
            return Err(SqliteStoreError::InvalidMigrationList {
                domain: self.name.to_string(),
                detail: format!(
                    "allowed existing versions must explicitly include current version {supported}"
                ),
            });
        }
        for &version in self
            .allowed_existing_versions
            .iter()
            .filter(|&&version| version < supported)
        {
            let matches = self
                .released_predecessors
                .iter()
                .filter(|predecessor| predecessor.version == version)
                .count();
            if matches != 1 {
                return Err(SqliteStoreError::InvalidMigrationList {
                    domain: self.name.to_string(),
                    detail: format!(
                        "allowed predecessor version {version} must have exactly one frozen \
                         verifier, found {matches}"
                    ),
                });
            }
        }
        // The bridge's own source list is validated here, once, so that the
        // eligibility answer an operator is shown and the bridge that later
        // runs cannot be reading two differently-shaped lists. An empty list
        // is legal and load-bearing: it declares that no offline bridge
        // recovers this domain, and the eligibility oracle then says so
        // instead of naming a command that would never touch the file.
        // Membership in `allowed_existing_versions` is deliberately not
        // required: those are versions this binary may open from a *ledger*
        // row, while a bridged file has none and is identified from its
        // catalog, so a source below the oldest openable version is normal.
        validate_recoverable_source_versions(self, supported, self.bridge_recoverable_versions)?;
        for predecessor in self.released_predecessors {
            if predecessor.version >= supported
                || !self
                    .allowed_existing_versions
                    .contains(&predecessor.version)
            {
                return Err(SqliteStoreError::InvalidMigrationList {
                    domain: self.name.to_string(),
                    detail: format!(
                        "fingerprint verifier for version {} is not an allowed predecessor",
                        predecessor.version
                    ),
                });
            }
        }
        for (idx, object) in self
            .owned_objects
            .iter()
            .chain(self.retired_objects)
            .enumerate()
        {
            if object.name.is_empty() || object.name == "meerkat_schema" {
                return Err(SqliteStoreError::InvalidMigrationList {
                    domain: self.name.to_string(),
                    detail: format!(
                        "owned object at position {idx} has reserved or empty name `{}`",
                        object.name
                    ),
                });
            }
            if self
                .owned_objects
                .iter()
                .chain(self.retired_objects)
                .take(idx)
                .any(|prior| prior.name == object.name)
            {
                return Err(SqliteStoreError::InvalidMigrationList {
                    domain: self.name.to_string(),
                    detail: format!("owned object name `{}` is duplicated", object.name),
                });
            }
        }
        Ok(())
    }

    fn accepts_existing_version(&self, version: i64) -> bool {
        self.allowed_existing_versions.contains(&version)
    }

    /// The exact source version [`bridge_unledgered_domain`] would
    /// authenticate `conn`'s unledgered catalog as, if any.
    ///
    /// This asks the question through the very code the bridge asks it with
    /// (`authenticate_unledgered_source_version`), against the same
    /// caller-authorized source list ([`Self::bridge_recoverable_versions`]).
    /// Answering it a second, similar way is what produced the defect this
    /// replaces: an oracle that consulted only the frozen verifiers called a
    /// realm unrecoverable while the bridge, which also accepts an exact
    /// code-derived migration prefix, recovered it on the next command.
    ///
    /// SCOPE, because a remedy sentence is built from this: it answers about
    /// the file's **catalog shape only**. It does not read, decode, or admit a
    /// single durable record, so it can never promise that every record will
    /// be carried forward. An ambiguous or unmatched catalog answers `None`,
    /// exactly as the bridge refuses one.
    ///
    /// What makes the narrower answer safe to act on is the bridge's own
    /// contract: a preparation callback refuses **per record**
    /// ([`MaintenanceRecordRefusal`]) rather than per domain, so an
    /// authenticated catalog does land, and any record that could not come
    /// across is named in [`MaintenanceBridgeReport::refused`] instead of
    /// costing the operator the rest of the file.
    pub fn bridgeable_source_version(&self, conn: &Connection) -> Option<i64> {
        if self.validate().is_err() {
            return None;
        }
        authenticate_unledgered_source_version(
            conn,
            self,
            self.supported_version(),
            self.bridge_recoverable_versions,
            Vec::new,
        )
        .ok()
        .map(|matched| matched.version)
    }

    /// Whether the explicit offline bridge can authenticate `conn`'s catalog
    /// for this domain. Catalog shape only; see
    /// [`Self::bridgeable_source_version`] for what this deliberately does
    /// not check.
    pub fn bridge_eligibility(&self, conn: &Connection) -> BridgeEligibility {
        match self.bridgeable_source_version(conn) {
            Some(_) => BridgeEligibility::CatalogAuthenticated,
            None => BridgeEligibility::Unrecognized,
        }
    }

    /// Verify the catalog of a file whose ledger row stamps `version`. For the
    /// current version a mismatch is the typed
    /// [`SqliteStoreError::CurrentSchemaMismatch`] naming the differing
    /// objects (falling back to the fingerprint detail when no object-level
    /// difference explains it); predecessors are verified as usual.
    fn verify_stamped_version(
        &self,
        conn: &Connection,
        version: i64,
    ) -> Result<(), SqliteStoreError> {
        if version != self.supported_version() {
            return self.verify_predecessor(conn, version);
        }
        verify_current_schema_fingerprint(conn, self).map_err(|detail| {
            match current_catalog_diff(conn, self) {
                Ok(diff) if !diff.is_empty() => SqliteStoreError::CurrentSchemaMismatch {
                    domain: self.name.to_string(),
                    version,
                    missing_objects: diff.missing,
                    unexpected_objects: diff.unexpected,
                    changed_objects: diff.changed,
                },
                _ => SqliteStoreError::SchemaFingerprintMismatch {
                    domain: self.name.to_string(),
                    version,
                    detail,
                },
            }
        })
    }

    fn verify_predecessor(&self, conn: &Connection, version: i64) -> Result<(), SqliteStoreError> {
        if version == self.supported_version() {
            return verify_current_schema_fingerprint(conn, self).map_err(|detail| {
                SqliteStoreError::SchemaFingerprintMismatch {
                    domain: self.name.to_string(),
                    version,
                    detail,
                }
            });
        }
        let predecessor = self
            .released_predecessors
            .iter()
            .find(|predecessor| predecessor.version == version)
            .ok_or_else(|| unsupported_predecessor(self, version))?;
        (predecessor.verify)(conn).map_err(|detail| SqliteStoreError::SchemaFingerprintMismatch {
            domain: self.name.to_string(),
            version,
            detail,
        })
    }
}

/// Outcome of [`apply_domain_migrations`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedgerReport {
    /// Version found before this call (0 = no ledger row).
    pub from_version: i64,
    /// Version after this call.
    pub to_version: i64,
}

impl LedgerReport {
    /// True when this call applied at least one migration.
    pub fn migrated(&self) -> bool {
        self.to_version > self.from_version
    }
}

/// One durable record an explicit maintenance preparation could not carry
/// forward.
///
/// A refusal is per-record, never per-realm: the callback keeps the record's
/// bytes exactly as it found them, carries every record it can, and names
/// this one so the operator learns what did not come across and why. A
/// preparation that answers "this single record is unrepresentable" by
/// aborting the whole domain would cost the operator every other record in
/// the file, which is the failure this type exists to prevent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaintenanceRecordRefusal {
    /// Domain-scoped identity of the record, as its owning store names it.
    pub record: String,
    /// Why this record could not be carried forward.
    pub reason: String,
}

/// Result returned by an explicit maintenance preparation callback.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MaintenancePrepareReport {
    /// Number of durable records rewritten by the callback.
    pub changed: usize,
    /// Records the callback deliberately left untouched, each with the
    /// reason it could not be carried forward. Empty means every record the
    /// callback inspected came across.
    pub refused: Vec<MaintenanceRecordRefusal>,
}

impl MaintenancePrepareReport {
    /// Report `changed` rewritten records with nothing refused.
    pub fn rewrote(changed: usize) -> Self {
        Self {
            changed,
            refused: Vec::new(),
        }
    }
}

/// Outcome of [`bridge_unledgered_domain`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaintenanceBridgeReport {
    /// Authenticated schema version before maintenance.
    pub from_version: i64,
    /// Schema version after maintenance.
    pub to_version: i64,
    /// Number of records rewritten by the optional preparation callback.
    pub prepared: usize,
    /// Records the preparation callback left untouched, named with reasons.
    /// The domain still landed: these records were carried across the schema
    /// bridge in their existing bytes, not rewritten and not deleted.
    pub refused: Vec<MaintenanceRecordRefusal>,
}

impl MaintenanceBridgeReport {
    /// True when this call advanced the schema ledger.
    pub fn migrated(&self) -> bool {
        self.to_version > self.from_version
    }

    /// True when this call advanced the schema or rewrote durable records.
    pub fn changed(&self) -> bool {
        self.migrated() || self.prepared > 0
    }
}

/// Read a domain's ledger version without applying anything.
///
/// `Ok(None)` means the file has no ledger table or no row for the domain.
/// It says nothing about eligibility: an owning store separately proves that
/// the domain owns zero objects before treating it as fresh.
/// A ledger table that fails the pinned-shape or version validation yields
/// [`SqliteStoreError::LedgerMalformed`], never a healed reading.
///
/// To decide anything on the version, use [`preflight_domain_version`]: it
/// returns the version the schema eligibility check verified, read in the
/// same snapshot as the check.
pub fn domain_version(conn: &Connection, domain: &str) -> Result<Option<i64>, SqliteStoreError> {
    if !ledger_table_exists(conn)? {
        return Ok(None);
    }
    validate_ledger_shape(conn)?;
    read_version(conn, domain)
}

/// Run `read` with every read it makes in one snapshot of `conn`.
///
/// Outside a transaction the reads share one DEFERRED read transaction. In
/// WAL mode it keeps the snapshot its first read takes; in rollback-journal
/// mode it holds the SHARED lock until it ends. A schema change another
/// connection commits meanwhile is therefore seen whole or not at all. The
/// transaction only reads and has ended when this returns, before a caller's
/// mutating pragma. A caller already inside a transaction has its snapshot
/// already, so the reads run in that transaction and none is nested.
fn with_read_snapshot<T>(
    conn: &Connection,
    read: impl FnOnce(&Connection) -> Result<T, SqliteStoreError>,
) -> Result<T, SqliteStoreError> {
    if !conn.is_autocommit() {
        return read(conn);
    }
    let snapshot = conn.unchecked_transaction()?;
    let result = read(&snapshot);
    let ended = snapshot.rollback();
    let value = result?;
    ended?;
    Ok(value)
}

/// Establish read-only schema eligibility before a profile's mutating
/// pragmas: current and released predecessor rows must match their exact
/// catalog fingerprints; future, pre-floor, gap, and unledgered-owned shapes
/// are refused.
///
/// This is the [`crate::profile::OpenOptions::schema_preflight`] hook: the
/// Primary profile runs it before its mutating pragmas so an old binary
/// leaves an ineligible database's logical content unmodified. Reading the
/// ledger of a WAL-mode file over a read-write connection may still touch
/// its `-wal`/`-shm` sidecars
/// ([`crate::profile::WriteContact::ReadOnlyWalSidecars`]); the main
/// database file itself is not written. A missing row passes only when the
/// domain owns zero catalog objects; the pinned in-transaction re-check in
/// [`apply_domain_migrations`] remains the migration-time authority.
///
/// The ledger and the catalog it judges are read in one snapshot, so a
/// domain that another process creates meanwhile is seen whole (its row and
/// its objects) or not at all, never as objects without a row.
pub fn preflight_schema_eligibility(
    conn: &Connection,
    domain: &SchemaDomain,
) -> Result<(), SqliteStoreError> {
    preflight_domain_version(conn, domain).map(|_| ())
}

/// [`preflight_schema_eligibility`], returning the ledger version it found:
/// `Ok(None)` is a fresh domain (no ledger row and no owned objects).
///
/// A caller that decides on the version, for example whether a lazily
/// provisioned domain exists yet, decides on exactly what was checked,
/// never on a later read of a row the check did not see.
pub fn preflight_domain_version(
    conn: &Connection,
    domain: &SchemaDomain,
) -> Result<Option<i64>, SqliteStoreError> {
    domain.validate()?;
    let supported = domain.supported_version();
    with_read_snapshot(conn, |conn| {
        let found = domain_version(conn, domain.name)?;
        after_preflight_ledger_read();
        match found {
            Some(found) if found > supported => Err(SqliteStoreError::SchemaFromTheFuture {
                domain: domain.name.to_string(),
                found,
                supported,
            }),
            Some(found) if !domain.accepts_existing_version(found) => {
                Err(unsupported_predecessor(domain, found))
            }
            Some(found) => domain
                .verify_stamped_version(conn, found)
                .map(|()| Some(found)),
            None => {
                let objects = find_owned_objects(conn, domain)?;
                if objects.is_empty() {
                    Ok(None)
                } else {
                    Err(SqliteStoreError::UnledgeredDomainObjects {
                        domain: domain.name.to_string(),
                        objects,
                        bridgeable: domain.bridge_eligibility(conn),
                    })
                }
            }
        }
    })
}

#[cfg(any(test, feature = "test-support"))]
std::thread_local! {
    static PREFLIGHT_PROBE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Test support: run `probe` once, on this thread, at the next schema
/// preflight's point between its ledger read and the reads that follow it
/// (the owned-object scan or the stamped catalog's verification). A test
/// commits a concurrent schema change inside exactly that window.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn arm_preflight_probe_for_test(probe: impl FnOnce() + 'static) {
    PREFLIGHT_PROBE.with(|slot| *slot.borrow_mut() = Some(Box::new(probe)));
}

fn after_preflight_ledger_read() {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(probe) = PREFLIGHT_PROBE.with(|slot| slot.borrow_mut().take()) {
        probe();
    }
}

/// Check an already installed current schema against the expected catalog
/// this process prepared, without building it. Ordinary store open prepares
/// that immutable catalog; a catalog not prepared (or a poisoned cache) is
/// refused. The check waits for the expected-catalog cache mutex, a leaf
/// lock: no other lock is acquired while its guard is held, so callers may
/// already hold native custody or a BEGIN IMMEDIATE transaction outside it.
/// This administrative path never migrates or adopts older records. The
/// ledger version and the catalog are read in one snapshot: the caller's own
/// transaction when it holds one, otherwise a read transaction of its own.
pub fn try_preflight_current_schema(
    conn: &Connection,
    domain: &SchemaDomain,
) -> Result<(), SqliteStoreError> {
    domain.validate()?;
    let supported = domain.supported_version();
    with_read_snapshot(conn, |conn| {
        let found = domain_version(conn, domain.name)?;
        after_preflight_ledger_read();
        match found {
            Some(found) if found > supported => {
                return Err(SqliteStoreError::SchemaFromTheFuture {
                    domain: domain.name.to_string(),
                    found,
                    supported,
                });
            }
            Some(found) if found == supported => {}
            _ => {
                return Err(SqliteStoreError::OpenRefused {
                    path: std::path::PathBuf::from(conn.path().unwrap_or(":memory:")),
                    profile: "online-existing-writer",
                    detail: "administration requires the installed current schema".to_string(),
                });
            }
        }
        let expected = try_cached_current_catalog(
            EXPECTED_CURRENT_CATALOGS.get(),
            &current_catalog_cache_key(domain),
        )
        .map_err(|cause| SqliteStoreError::CurrentCatalogUnavailable {
            domain: domain.name.to_string(),
            cause,
        })?
        .map_err(|detail| SqliteStoreError::SchemaFingerprintMismatch {
            domain: domain.name.to_string(),
            version: supported,
            detail,
        })?;
        let actual = expected.observe(conn, domain);
        let expected = &expected.fingerprint;
        if actual.as_ref().is_ok_and(|actual| actual == expected) {
            return Ok(());
        }
        let detail = actual.map_or_else(
            |error| error,
            |actual| format!("current owned catalog differs: expected {expected}, found {actual}"),
        );
        // Preserve the canonical typed mismatch and its object-level diagnostics.
        // As in ordinary open, the private in-memory oracle runs only on refusal.
        Err(match current_catalog_diff(conn, domain) {
            Ok(diff) if !diff.is_empty() => SqliteStoreError::CurrentSchemaMismatch {
                domain: domain.name.to_string(),
                version: supported,
                missing_objects: diff.missing,
                unexpected_objects: diff.unexpected,
                changed_objects: diff.changed,
            },
            _ => SqliteStoreError::SchemaFingerprintMismatch {
                domain: domain.name.to_string(),
                version: supported,
                detail,
            },
        })
    })
}

/// Bring `domain` up to date in the file behind `conn`, per the pinned
/// protocol. Returns the version movement.
///
/// The current-version no-op is authenticated in one read-only snapshot.
/// Migration eligibility is re-established under one IMMEDIATE transaction;
/// the read snapshot is never upgraded to a writer. A future or unsupported
/// version is refused before any schema or ledger mutation.
pub fn apply_domain_migrations(
    conn: &mut Connection,
    domain: &SchemaDomain,
) -> Result<LedgerReport, SqliteStoreError> {
    domain.validate()?;
    let supported = domain.supported_version();

    {
        let read = conn.transaction()?;
        let is_current = domain_version(&read, domain.name)? == Some(supported);
        if is_current {
            domain.verify_stamped_version(&read, supported)?;
        }
        read.rollback()?;
        if is_current {
            return Ok(LedgerReport {
                from_version: supported,
                to_version: supported,
            });
        }
    }

    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    // Establish eligibility inside the write transaction. No ledger or
    // domain DDL has run yet.
    let current = if ledger_table_exists(&tx)? {
        validate_ledger_shape(&tx)?;
        read_version(&tx, domain.name)?
    } else {
        None
    };
    if let Some(found) = current {
        if found > supported {
            return Err(SqliteStoreError::SchemaFromTheFuture {
                domain: domain.name.to_string(),
                found,
                supported,
            });
        }
        if !domain.accepts_existing_version(found) {
            return Err(unsupported_predecessor(domain, found));
        }
        domain.verify_stamped_version(&tx, found)?;
    } else {
        let objects = find_owned_objects(&tx, domain)?;
        if !objects.is_empty() {
            return Err(SqliteStoreError::UnledgeredDomainObjects {
                domain: domain.name.to_string(),
                objects,
                bridgeable: domain.bridge_eligibility(&tx),
            });
        }
    }
    let current = current.unwrap_or(0);
    if current == supported {
        tx.rollback()?;
        return Ok(LedgerReport {
            from_version: current,
            to_version: current,
        });
    }

    // Eligibility is now pinned by the IMMEDIATE transaction. Only now may
    // the runner materialize its ledger table.
    if !ledger_table_exists(&tx)? {
        tx.execute_batch(CREATE_LEDGER_SQL)?;
        validate_ledger_shape(&tx)?;
    }

    if current == 0 {
        tx.execute_batch(CUSTODY_SAVEPOINT_SQL)?;
        (domain.initialize_current)(&tx).map_err(|source| SqliteStoreError::MigrationFailed {
            domain: domain.name.to_string(),
            version: supported,
            name: "initialize-current".to_string(),
            source,
        })?;
        if tx.is_autocommit() || tx.execute_batch(CUSTODY_RELEASE_SQL).is_err() {
            return Err(SqliteStoreError::MigrationBrokeTransaction {
                domain: domain.name.to_string(),
                version: supported,
                name: "initialize-current".to_string(),
            });
        }
    } else {
        for migration in domain.migrations.iter().filter(|m| m.version > current) {
            tx.execute_batch(CUSTODY_SAVEPOINT_SQL)?;
            (migration.apply)(&tx).map_err(|source| SqliteStoreError::MigrationFailed {
                domain: domain.name.to_string(),
                version: migration.version,
                name: migration.name.to_string(),
                source,
            })?;
            // The `&Transaction` handed to the body cannot type-prevent COMMIT /
            // ROLLBACK statements, so custody is verified instead. Autocommit
            // going true is the cheap first line, but it misses a body that
            // ended the transaction and then re-BEGAN one; the savepoint is the
            // authority: RELEASE fails exactly when the savepoint no longer
            // exists, i.e. the body ended the runner's transaction (COMMIT and
            // ROLLBACK both discard it), whether or not it opened a new one.
            // Stamping the ledger inside such a foreign transaction would commit
            // separately from — or after rollback of — the schema work.
            if tx.is_autocommit() || tx.execute_batch(CUSTODY_RELEASE_SQL).is_err() {
                return Err(SqliteStoreError::MigrationBrokeTransaction {
                    domain: domain.name.to_string(),
                    version: migration.version,
                    name: migration.name.to_string(),
                });
            }
        }
    }
    verify_current_schema_fingerprint(&tx, domain).map_err(|detail| {
        SqliteStoreError::SchemaFingerprintMismatch {
            domain: domain.name.to_string(),
            version: supported,
            detail,
        }
    })?;
    tx.execute(
        "INSERT INTO main.meerkat_schema (domain, version) VALUES (?1, ?2)
         ON CONFLICT(domain) DO UPDATE SET version = excluded.version",
        rusqlite::params![domain.name, supported],
    )?;
    verify_ledger_stamp(&tx, domain.name, supported)?;
    tx.commit()?;

    Ok(LedgerReport {
        from_version: current,
        to_version: supported,
    })
}

/// Steps above a domain's head that a store takes only when it first needs
/// them.
///
/// Every open brings a domain to its head (`domain.supported_version()`)
/// and no further. A store that needs what a lazy step marks raises itself
/// with [`raise_lazy_domain`], once, and from then on its ledger row says
/// the step's version. A binary that does not know the step knows the
/// domain only up to its head, so it refuses the raised store before it
/// reads or writes a row ([`SqliteStoreError::SchemaFromTheFuture`]); a
/// store that never took the step stays one it opens.
///
/// A lazy step may write rows. It may not change the domain's catalog: the
/// catalog of a raised store is verified exactly as the head's is, and a
/// step that leaves another catalog is refused and rolled back.
///
/// The entry points that know the steps are
/// [`preflight_lazy_domain_version`], [`apply_lazy_domain_migrations`],
/// [`raise_lazy_domain`] and [`crate::profile::open_with_lazy_steps`].
/// Every other entry point takes the domain alone and therefore refuses a
/// raised store as from the future: a call site that was not taught the
/// steps fails closed.
#[derive(Debug)]
pub struct LazySchemaSteps {
    /// The domain, as every open brings it up to date.
    pub domain: &'static SchemaDomain,
    /// The ordered lazy steps. Versions are contiguous and continue the
    /// domain's: the first is the domain's head plus one.
    pub steps: &'static [Migration],
}

impl LazySchemaSteps {
    /// The highest version this binary knows for the domain: its head, or
    /// its last lazy step.
    pub fn highest_version(&self) -> i64 {
        self.steps
            .last()
            .map_or_else(|| self.domain.supported_version(), |step| step.version)
    }

    fn validate(&self) -> Result<(), SqliteStoreError> {
        self.domain.validate()?;
        let head = self.domain.supported_version();
        for (idx, step) in self.steps.iter().enumerate() {
            let expected = head + idx as i64 + 1;
            if step.version != expected {
                return Err(SqliteStoreError::InvalidMigrationList {
                    domain: self.domain.name.to_string(),
                    detail: format!(
                        "lazy step at position {idx} has version {}, expected {expected} \
                         (lazy steps continue the domain's versions)",
                        step.version
                    ),
                });
            }
        }
        Ok(())
    }

    fn schema_from_the_future(&self, found: i64) -> SqliteStoreError {
        SqliteStoreError::SchemaFromTheFuture {
            domain: self.domain.name.to_string(),
            found,
            supported: self.highest_version(),
        }
    }

    /// The version of a store that stands on a lazy step this binary knows,
    /// its catalog verified as the head's; `None` for a store at or below
    /// the domain's head and for a domain with no row. A version above the
    /// last step is refused as from the future. The caller holds the
    /// snapshot the reads share.
    fn raised_version(&self, conn: &Connection) -> Result<Option<i64>, SqliteStoreError> {
        let head = self.domain.supported_version();
        match domain_version(conn, self.domain.name)? {
            Some(found) if found > self.highest_version() => {
                Err(self.schema_from_the_future(found))
            }
            Some(found) if found > head => self
                .domain
                .verify_stamped_version(conn, head)
                .map(|()| Some(found)),
            _ => Ok(None),
        }
    }
}

/// [`preflight_domain_version`] for a domain with lazy steps: a store that
/// stands on a lazy step this binary knows is eligible, and its version is
/// returned; a version above the last step is refused as from the future;
/// every other shape is judged exactly as [`preflight_domain_version`]
/// judges it. The ledger and the catalog are read in one snapshot.
pub fn preflight_lazy_domain_version(
    conn: &Connection,
    lazy: &LazySchemaSteps,
) -> Result<Option<i64>, SqliteStoreError> {
    lazy.validate()?;
    with_read_snapshot(conn, |conn| match lazy.raised_version(conn)? {
        Some(found) => Ok(Some(found)),
        None => preflight_domain_version(conn, lazy.domain),
    })
}

/// [`apply_domain_migrations`] for a domain with lazy steps: the domain is
/// brought to its head and no further. A store that already stands on a
/// lazy step is verified and left where it is. No lazy step runs here.
pub fn apply_lazy_domain_migrations(
    conn: &mut Connection,
    lazy: &LazySchemaSteps,
) -> Result<LedgerReport, SqliteStoreError> {
    lazy.validate()?;
    let standing = |conn: &Connection| with_read_snapshot(conn, |conn| lazy.raised_version(conn));
    if let Some(found) = standing(conn)? {
        return Ok(LedgerReport {
            from_version: found,
            to_version: found,
        });
    }
    match apply_domain_migrations(conn, lazy.domain) {
        // Another connection took a lazy step between the read above and
        // the migration's own read: the store is raised, not from the
        // future, when the step is one this binary knows.
        Err(SqliteStoreError::SchemaFromTheFuture {
            domain,
            found,
            supported,
        }) if found <= lazy.highest_version() => match standing(conn)? {
            Some(found) => Ok(LedgerReport {
                from_version: found,
                to_version: found,
            }),
            None => Err(SqliteStoreError::SchemaFromTheFuture {
                domain,
                found,
                supported,
            }),
        },
        other => other,
    }
}

/// The checks of a lazy raise that read no store: the steps are well formed
/// and `to` names one of them.
fn lazy_raise_target(lazy: &LazySchemaSteps, to: i64) -> Result<(), SqliteStoreError> {
    lazy.validate()?;
    let domain = lazy.domain;
    let head = domain.supported_version();
    let highest = lazy.highest_version();
    if to <= head || to > highest {
        return Err(SqliteStoreError::InvalidMigrationList {
            domain: domain.name.to_string(),
            detail: format!(
                "lazy step target {to} is outside the domain's lazy steps {}..={highest}",
                head + 1
            ),
        });
    }
    Ok(())
}

/// Take the lazy steps of a domain up to version `to`, per the pinned
/// protocol: one IMMEDIATE transaction, the version re-read inside it, a
/// future version refused before any mutation, the steps and the ledger
/// update committed together.
///
/// The store must stand at the domain's head or on an earlier lazy step: a
/// domain with no row, or one below its head, is refused
/// ([`SqliteStoreError::UnsupportedSchemaPredecessor`], `found` 0 for no
/// row) and must be opened first. A store already at `to` or above it (on a
/// step this binary knows) is left as it is, so the call is safe to repeat
/// and two connections that race take each step once.
pub fn raise_lazy_domain(
    conn: &mut Connection,
    lazy: &LazySchemaSteps,
    to: i64,
) -> Result<LedgerReport, SqliteStoreError> {
    lazy_raise_target(lazy, to)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let report = raise_lazy_domain_within(&tx, lazy, to)?;
    if report.from_version == report.to_version {
        tx.rollback()?;
    } else {
        tx.commit()?;
    }
    Ok(report)
}

/// [`raise_lazy_domain`] inside a transaction the caller already holds, so
/// that the step and the first write that needs it commit together or not
/// at all: a store never holds what the step marks below the step's
/// version, and a write that is refused or rolled back leaves the store
/// where it stood.
///
/// The transaction must be a writer's (BEGIN IMMEDIATE): the version is
/// read in it and the ledger row updated in it. A deferred transaction
/// whose snapshot another writer has passed is refused by SQLite at that
/// update. Nothing is committed here. After an error the caller rolls the
/// transaction back: a step that failed may have left it part way.
pub fn raise_lazy_domain_in(
    tx: &Transaction<'_>,
    lazy: &LazySchemaSteps,
    to: i64,
) -> Result<LedgerReport, SqliteStoreError> {
    lazy_raise_target(lazy, to)?;
    raise_lazy_domain_within(tx, lazy, to)
}

fn raise_lazy_domain_within(
    tx: &Transaction<'_>,
    lazy: &LazySchemaSteps,
    to: i64,
) -> Result<LedgerReport, SqliteStoreError> {
    let domain = lazy.domain;
    let head = domain.supported_version();
    let highest = lazy.highest_version();
    let current = if ledger_table_exists(tx)? {
        validate_ledger_shape(tx)?;
        read_version(tx, domain.name)?
    } else {
        None
    };
    let current = match current {
        Some(found) if found > highest => return Err(lazy.schema_from_the_future(found)),
        Some(found) if found >= head => found,
        other => {
            return Err(SqliteStoreError::UnsupportedSchemaPredecessor {
                domain: domain.name.to_string(),
                found: other.unwrap_or(0),
                supported: highest,
                allowed: (head..=highest).collect(),
            });
        }
    };
    domain.verify_stamped_version(tx, head)?;
    if current >= to {
        return Ok(LedgerReport {
            from_version: current,
            to_version: current,
        });
    }

    for step in lazy
        .steps
        .iter()
        .filter(|step| step.version > current && step.version <= to)
    {
        tx.execute_batch(CUSTODY_SAVEPOINT_SQL)?;
        (step.apply)(tx).map_err(|source| SqliteStoreError::MigrationFailed {
            domain: domain.name.to_string(),
            version: step.version,
            name: step.name.to_string(),
            source,
        })?;
        // Custody as in `apply_domain_migrations`: a step that ended the
        // runner's transaction is refused, whether or not it began another.
        if tx.is_autocommit() || tx.execute_batch(CUSTODY_RELEASE_SQL).is_err() {
            return Err(SqliteStoreError::MigrationBrokeTransaction {
                domain: domain.name.to_string(),
                version: step.version,
                name: step.name.to_string(),
            });
        }
    }
    // A lazy step changes no catalog object: the raised store's catalog is
    // the head's.
    verify_current_schema_fingerprint(tx, domain).map_err(|detail| {
        SqliteStoreError::SchemaFingerprintMismatch {
            domain: domain.name.to_string(),
            version: to,
            detail,
        }
    })?;
    tx.execute(
        "UPDATE main.meerkat_schema SET version = ?2 WHERE domain = ?1",
        rusqlite::params![domain.name, to],
    )?;
    verify_ledger_stamp(tx, domain.name, to)?;

    Ok(LedgerReport {
        from_version: current,
        to_version: to,
    })
}

/// Offline preparation callback retained under the ledger migration transaction.
pub type MaintenancePrepareFn =
    for<'connection> fn(
        &Transaction<'connection>,
    ) -> Result<MaintenancePrepareReport, rusqlite::Error>;

/// Explicitly authenticate and migrate an unledgered historical domain.
///
/// This is an offline maintenance bridge, not an ambient-open fallback.
/// Under one `BEGIN IMMEDIATE` transaction it identifies an owned catalog as
/// exactly one caller-authorized, code-derived migration prefix or frozen
/// released-predecessor catalog, runs `prepare` when supplied, applies the
/// remaining registered migrations, verifies both the exact target prefix
/// and the domain's ordinary target verifier, and only then creates and
/// stamps the ledger row. The callback and every migration retain transaction
/// custody.
///
/// `recoverable_source_versions` is an explicit authority boundary for
/// unledgered inference. Catalog equality alone cannot prove whether a
/// data-only migration ran, so prefixes absent from this list are never
/// inferred even when their DDL fingerprint matches. A registered frozen
/// predecessor verifier is an additional exact source oracle for its version;
/// a version that matches both its generated prefix and frozen verifier is
/// counted once. Existing eligible rows below the target are upgraded. A row
/// already at the target is a verified no-op when no preparation callback is
/// supplied; with a callback, its data preparation, target verification, and
/// unchanged ledger stamp are committed atomically. A missing row with no
/// owned objects is also a no-op so normal fresh-domain initialization remains
/// the sole owner of that case. Unknown and ambiguous catalogs are refused
/// without mutation.
pub fn bridge_unledgered_domain(
    conn: &mut Connection,
    domain: &SchemaDomain,
    target_version: i64,
    recoverable_source_versions: &[i64],
    prepare: Option<MaintenancePrepareFn>,
) -> Result<MaintenanceBridgeReport, SqliteStoreError> {
    domain.validate()?;
    let supported = domain.supported_version();
    if target_version > supported {
        return Err(SqliteStoreError::SchemaFromTheFuture {
            domain: domain.name.to_string(),
            found: target_version,
            supported,
        });
    }
    if !domain.accepts_existing_version(target_version) {
        return Err(unsupported_predecessor(domain, target_version));
    }
    validate_recoverable_source_versions(domain, target_version, recoverable_source_versions)?;

    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let current = if ledger_table_exists(&tx)? {
        validate_ledger_shape(&tx)?;
        read_version(&tx, domain.name)?
    } else {
        None
    };

    let mut inferred_oracles = None;
    let from_version = if let Some(found) = current {
        if found > target_version {
            return Err(SqliteStoreError::SchemaFromTheFuture {
                domain: domain.name.to_string(),
                found,
                supported: target_version,
            });
        }
        if !domain.accepts_existing_version(found) {
            return Err(unsupported_predecessor(domain, found));
        }
        domain.verify_stamped_version(&tx, found)?;
        if found == target_version && prepare.is_none() {
            return Ok(MaintenanceBridgeReport {
                from_version: found,
                to_version: found,
                prepared: 0,
                refused: Vec::new(),
            });
        }
        found
    } else {
        let objects = find_owned_objects(&tx, domain)?;
        if objects.is_empty() {
            return Ok(MaintenanceBridgeReport {
                from_version: 0,
                to_version: 0,
                prepared: 0,
                refused: Vec::new(),
            });
        }

        let matched = authenticate_unledgered_source_version(
            &tx,
            domain,
            target_version,
            recoverable_source_versions,
            || objects.clone(),
        )?;
        inferred_oracles = Some(matched.oracles);
        matched.version
    };

    let oracles = match inferred_oracles {
        Some(oracles) => oracles,
        None => build_migration_prefix_oracles(domain, target_version)?,
    };
    validate_domain_trigger_isolation(&tx, domain, from_version)?;

    let (prepared, refused) = match prepare {
        Some(prepare) => {
            let report =
                run_with_custody(&tx, domain, from_version, "maintenance-prepare", prepare)?;
            (report.changed, report.refused)
        }
        None => (0, Vec::new()),
    };
    for migration in domain
        .migrations
        .iter()
        .filter(|migration| migration.version > from_version && migration.version <= target_version)
    {
        run_with_custody(
            &tx,
            domain,
            migration.version,
            migration.name,
            migration.apply,
        )?;
    }

    let target = oracles
        .iter()
        .find_map(|(version, fingerprint)| (*version == target_version).then_some(fingerprint))
        .ok_or_else(|| SqliteStoreError::InvalidMigrationList {
            domain: domain.name.to_string(),
            detail: format!(
                "migration-prefix oracle did not produce requested target version {target_version}"
            ),
        })?;
    let converged = domain_catalog_fingerprint(&tx, domain).map_err(|detail| {
        SqliteStoreError::SchemaFingerprintMismatch {
            domain: domain.name.to_string(),
            version: target_version,
            detail,
        }
    })?;
    if &converged != target {
        return Err(SqliteStoreError::SchemaFingerprintMismatch {
            domain: domain.name.to_string(),
            version: target_version,
            detail: format!(
                "migration-prefix catalog differs: expected {target:?}, found {converged:?}"
            ),
        });
    }
    domain.verify_predecessor(&tx, target_version)?;

    if current != Some(target_version) {
        if !ledger_table_exists(&tx)? {
            tx.execute_batch(CREATE_LEDGER_SQL)?;
            validate_ledger_shape(&tx)?;
        }
        tx.execute(
            "INSERT INTO main.meerkat_schema (domain, version) VALUES (?1, ?2)
             ON CONFLICT(domain) DO UPDATE SET version = excluded.version",
            rusqlite::params![domain.name, target_version],
        )?;
    }
    verify_ledger_stamp(&tx, domain.name, target_version)?;
    tx.commit()?;

    Ok(MaintenanceBridgeReport {
        from_version,
        to_version: target_version,
        prepared,
        refused,
    })
}

/// [`bridge_unledgered_domain`] for a domain with lazy steps, to the
/// domain's head.
///
/// A store that stands on a lazy step this binary knows is no historical
/// store: an ordinary open brought it to the domain's head and a write of
/// its own took the step. Under one `BEGIN IMMEDIATE` transaction its
/// catalog is verified as the head's, `prepare` (when supplied) runs with
/// the custody it has for a store at the head, and the ledger row stays the
/// step's version: the bridge never takes a store back below a step. A
/// version above the last step is refused as from the future before any
/// mutation. Every other store is bridged exactly as
/// [`bridge_unledgered_domain`] bridges it to the head. No lazy step runs
/// here.
pub fn bridge_unledgered_lazy_domain(
    conn: &mut Connection,
    lazy: &LazySchemaSteps,
    recoverable_source_versions: &[i64],
    prepare: Option<MaintenancePrepareFn>,
) -> Result<MaintenanceBridgeReport, SqliteStoreError> {
    lazy.validate()?;
    let domain = lazy.domain;
    let head = domain.supported_version();
    validate_recoverable_source_versions(domain, head, recoverable_source_versions)?;
    {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current = if ledger_table_exists(&tx)? {
            validate_ledger_shape(&tx)?;
            read_version(&tx, domain.name)?
        } else {
            None
        };
        match current {
            Some(found) if found > lazy.highest_version() => {
                return Err(lazy.schema_from_the_future(found));
            }
            Some(found) if found > head => {
                domain.verify_stamped_version(&tx, head)?;
                validate_domain_trigger_isolation(&tx, domain, found)?;
                let (prepared, refused) = match prepare {
                    Some(prepare) => {
                        let report =
                            run_with_custody(&tx, domain, found, "maintenance-prepare", prepare)?;
                        (report.changed, report.refused)
                    }
                    None => (0, Vec::new()),
                };
                // The preparation changes no catalog object either: the
                // raised store's catalog is still the head's.
                verify_current_schema_fingerprint(&tx, domain).map_err(|detail| {
                    SqliteStoreError::SchemaFingerprintMismatch {
                        domain: domain.name.to_string(),
                        version: found,
                        detail,
                    }
                })?;
                verify_ledger_stamp(&tx, domain.name, found)?;
                tx.commit()?;
                return Ok(MaintenanceBridgeReport {
                    from_version: found,
                    to_version: found,
                    prepared,
                    refused,
                });
            }
            // At or below the head, or no row: the transaction is dropped
            // with nothing written and the domain's own bridge judges the
            // store under a transaction of its own.
            _ => {}
        }
    }
    bridge_unledgered_domain(conn, domain, head, recoverable_source_versions, prepare)
}

fn validate_recoverable_source_versions(
    domain: &SchemaDomain,
    target_version: i64,
    versions: &[i64],
) -> Result<(), SqliteStoreError> {
    let mut previous = None;
    for &version in versions {
        if version <= 0 || version > target_version {
            return Err(SqliteStoreError::InvalidMigrationList {
                domain: domain.name.to_string(),
                detail: format!(
                    "recoverable source version {version} is outside 1..={target_version}"
                ),
            });
        }
        if previous.is_some_and(|prior| prior >= version) {
            return Err(SqliteStoreError::InvalidMigrationList {
                domain: domain.name.to_string(),
                detail: "recoverable source versions must be strictly increasing".to_string(),
            });
        }
        previous = Some(version);
    }
    Ok(())
}

fn verify_ledger_stamp(
    conn: &Connection,
    domain: &str,
    expected: i64,
) -> Result<(), SqliteStoreError> {
    let found = read_version(conn, domain)?;
    if found != Some(expected) {
        return Err(malformed(format!(
            "domain `{domain}` stamp did not persist exact version {expected}; found {found:?}"
        )));
    }
    Ok(())
}

fn validate_domain_trigger_isolation(
    conn: &Connection,
    domain: &SchemaDomain,
    source_version: i64,
) -> Result<(), SqliteStoreError> {
    let all_objects = all_domain_objects(domain);
    let allowed_triggers = all_objects
        .iter()
        .filter(|object| object.kind == SchemaObjectKind::Trigger)
        .map(|object| object.name)
        .collect::<Vec<_>>();
    let mut statement = conn
        .prepare(
            "SELECT 'main', name FROM main.sqlite_schema
             WHERE type = 'trigger' AND tbl_name = ?1 COLLATE NOCASE
             UNION ALL
             SELECT 'temp', name FROM temp.sqlite_schema
             WHERE type = 'trigger' AND tbl_name = ?1 COLLATE NOCASE
             ORDER BY 1, 2",
        )
        .map_err(SqliteStoreError::Sqlite)?;
    let mut refused = Vec::new();
    for target in all_objects.iter().filter(|object| {
        matches!(
            object.kind,
            SchemaObjectKind::Table | SchemaObjectKind::View
        )
    }) {
        let rows = statement
            .query_map([target.name], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(SqliteStoreError::Sqlite)?;
        for row in rows {
            let (schema, trigger) = row.map_err(SqliteStoreError::Sqlite)?;
            let declared = schema == "main"
                && allowed_triggers
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(&trigger));
            if !declared {
                refused.push(format!("{schema}.{trigger} on {}", target.name));
            }
        }
    }
    refused.sort();
    refused.dedup();
    if !refused.is_empty() {
        return Err(SqliteStoreError::SchemaFingerprintMismatch {
            domain: domain.name.to_string(),
            version: source_version,
            detail: format!(
                "undeclared or TEMP triggers can intercept maintenance writes: {refused:?}"
            ),
        });
    }
    Ok(())
}

fn run_with_custody<T>(
    tx: &Transaction<'_>,
    domain: &SchemaDomain,
    version: i64,
    name: &str,
    body: fn(&Transaction<'_>) -> Result<T, rusqlite::Error>,
) -> Result<T, SqliteStoreError> {
    tx.execute_batch(CUSTODY_SAVEPOINT_SQL)?;
    let body_result = body(tx);
    if tx.is_autocommit() || tx.execute_batch(CUSTODY_RELEASE_SQL).is_err() {
        return Err(SqliteStoreError::MigrationBrokeTransaction {
            domain: domain.name.to_string(),
            version,
            name: name.to_string(),
        });
    }
    body_result.map_err(|source| SqliteStoreError::MigrationFailed {
        domain: domain.name.to_string(),
        version,
        name: name.to_string(),
        source,
    })
}

/// One unledgered catalog identified as exactly one authorized source version,
/// with the prefix oracles the identification was made against.
struct AuthenticatedUnledgeredSource {
    version: i64,
    oracles: Vec<(i64, DomainCatalogFingerprint)>,
}

/// Identify an unledgered catalog as exactly one caller-authorized source
/// version, or refuse it.
///
/// THIS IS THE ONLY ANSWER. Both the bridge that migrates the file and the
/// eligibility oracle that decides what an operator is told call it, because a
/// realm the bridge recovers being described to that operator as unrecoverable
/// (or the reverse) is a defect neither side can detect on its own. Two
/// evidence sources are accepted and must agree on a single version: an exact
/// code-derived migration-prefix fingerprint, and a registered frozen
/// predecessor verifier. Anything unmatched or ambiguous is refused, so the
/// message and the command fail together.
///
/// `objects` is called only to describe a refusal, so a caller that just wants
/// the yes/no answer pays nothing to obtain a list it will discard.
fn authenticate_unledgered_source_version(
    conn: &Connection,
    domain: &SchemaDomain,
    target_version: i64,
    recoverable_source_versions: &[i64],
    objects: impl FnOnce() -> Vec<String>,
) -> Result<AuthenticatedUnledgeredSource, SqliteStoreError> {
    if recoverable_source_versions.is_empty() {
        // A domain with no offline bridge is answered without replaying a
        // single migration, and the operator is told the bridge will not help
        // rather than being sent to a command that would never touch the file.
        return Err(SqliteStoreError::UnledgeredSchemaNoMatch {
            domain: domain.name.to_string(),
            target_version,
            objects: objects(),
        });
    }
    let oracles = build_migration_prefix_oracles(domain, target_version)?;
    let actual = domain_catalog_fingerprint(conn, domain).map_err(|detail| {
        SqliteStoreError::UnledgeredSchemaNoMatch {
            domain: domain.name.to_string(),
            target_version,
            objects: vec![detail],
        }
    })?;
    let mut matches = oracles
        .iter()
        .filter_map(|(version, fingerprint)| {
            (recoverable_source_versions.contains(version) && fingerprint == &actual)
                .then_some(*version)
        })
        .collect::<Vec<_>>();
    // A frozen predecessor verifier may intentionally authenticate more
    // than one exact released physical catalog for the same logical
    // version. This covers pre-ledger stores whose idempotent opener grew
    // new tables without a version marker. It remains fail-closed: only a
    // caller-authorized version with a registered frozen verifier can add
    // a match, and duplicate evidence for the same version is collapsed
    // before ambiguity is judged.
    for predecessor in domain.released_predecessors.iter().filter(|predecessor| {
        recoverable_source_versions.contains(&predecessor.version)
            && predecessor.version <= target_version
    }) {
        if (predecessor.verify)(conn).is_ok() && !matches.contains(&predecessor.version) {
            matches.push(predecessor.version);
        }
    }
    matches.sort_unstable();
    match matches.as_slice() {
        [version] => Ok(AuthenticatedUnledgeredSource {
            version: *version,
            oracles,
        }),
        [] => Err(SqliteStoreError::UnledgeredSchemaNoMatch {
            domain: domain.name.to_string(),
            target_version,
            objects: objects(),
        }),
        _ => Err(SqliteStoreError::UnledgeredSchemaAmbiguous {
            domain: domain.name.to_string(),
            target_version,
            matches,
        }),
    }
}

fn build_migration_prefix_oracles(
    domain: &SchemaDomain,
    target_version: i64,
) -> Result<Vec<(i64, DomainCatalogFingerprint)>, SqliteStoreError> {
    let mut expected = Connection::open_in_memory().map_err(SqliteStoreError::Sqlite)?;
    let tx = expected
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(SqliteStoreError::Sqlite)?;
    let mut oracles = Vec::with_capacity(target_version as usize);
    for migration in domain
        .migrations
        .iter()
        .filter(|migration| migration.version <= target_version)
    {
        (migration.apply)(&tx).map_err(|source| SqliteStoreError::MigrationFailed {
            domain: domain.name.to_string(),
            version: migration.version,
            name: format!("migration-prefix-oracle:{}", migration.name),
            source,
        })?;
        let fingerprint = domain_catalog_fingerprint(&tx, domain).map_err(|detail| {
            SqliteStoreError::InvalidMigrationList {
                domain: domain.name.to_string(),
                detail: format!(
                    "migration-prefix oracle version {} is inconsistent with ownership: {detail}",
                    migration.version
                ),
            }
        })?;
        oracles.push((migration.version, fingerprint));
    }
    Ok(oracles)
}

#[derive(Debug, PartialEq, Eq)]
struct DomainCatalogFingerprint {
    names: Vec<(String, String)>,
    objects: Vec<CatalogObjectFingerprint>,
}

fn domain_catalog_fingerprint(
    conn: &Connection,
    domain: &SchemaDomain,
) -> Result<DomainCatalogFingerprint, String> {
    let all_objects = all_domain_objects(domain);
    let names = catalog_names(conn, &all_objects).map_err(|error| error.to_string())?;
    let declared = all_objects
        .iter()
        .map(|object| (object.name, object))
        .collect::<BTreeMap<_, _>>();
    let mut objects = Vec::with_capacity(names.len());
    for (kind, name) in &names {
        let Some(object) = declared.get(name.as_str()) else {
            return Err(format!("undeclared owned object `{name}`"));
        };
        if kind != object.kind.sqlite_name() {
            return Err(format!(
                "owned object `{name}` has kind `{kind}`, expected `{}`",
                object.kind.sqlite_name()
            ));
        }
        objects.push(
            catalog_fingerprint(conn, object)
                .map_err(|error| format!("fingerprint object `{name}`: {error}"))?,
        );
    }
    Ok(DomainCatalogFingerprint { names, objects })
}

// Only SQL produced by the private initializer is retained. Never put
// statements from an observed database in this process-wide cache.
#[derive(Debug, PartialEq, Eq)]
struct ExpectedCatalog {
    fingerprint: String,
    normalized: BTreeMap<String, String>,
}

impl ExpectedCatalog {
    fn observe(&self, conn: &Connection, domain: &SchemaDomain) -> Result<String, String> {
        compact_catalog_fingerprint(conn, domain, |sql| {
            self.normalized
                .get(sql)
                .cloned()
                .unwrap_or_else(|| normalize_schema_sql(sql))
        })
    }
}

type CurrentCatalogCache = Mutex<BTreeMap<String, Result<Arc<ExpectedCatalog>, String>>>;

static EXPECTED_CURRENT_CATALOGS: OnceLock<CurrentCatalogCache> = OnceLock::new();

/// Read one prepared expected catalog, keeping absent preparation and poison
/// apart.
///
/// The cache mutex is a process-global leaf lock: it is held only for one map
/// lookup or insert (the expected catalog is built outside it) and no other
/// lock is acquired while its guard is held, so callers may already hold
/// native custody or a BEGIN IMMEDIATE transaction outside it. Waiting for it cannot invert a
/// lock order, while refusing on contention made online administration fail
/// whenever another store in the process was opening. It still refuses an
/// unbuilt or missing catalog.
fn try_cached_current_catalog(
    cache: Option<&CurrentCatalogCache>,
    key: &str,
) -> Result<Result<Arc<ExpectedCatalog>, String>, CurrentCatalogUnavailability> {
    let cache = cache.ok_or(CurrentCatalogUnavailability::NotPrepared)?;
    let entries = cache
        .lock()
        .map_err(|_| CurrentCatalogUnavailability::Poisoned)?;
    entries
        .get(key)
        .cloned()
        .ok_or(CurrentCatalogUnavailability::NotPrepared)
}

/// Verify a current row against the exact catalog built by the current
/// initializer. The expected side is process-global pure code-derived state;
/// every actual connection is still read and bound independently.
fn verify_current_schema_fingerprint(
    actual: &Connection,
    domain: &SchemaDomain,
) -> Result<(), String> {
    let expected = {
        let cache = EXPECTED_CURRENT_CATALOGS.get_or_init(|| Mutex::new(BTreeMap::new()));
        let key = current_catalog_cache_key(domain);
        let cached = cache
            .lock()
            .map_err(|_| "current catalog cache lock is poisoned".to_string())?
            .get(&key)
            .cloned();
        if let Some(cached) = cached {
            cached?
        } else {
            let built = build_current_catalog_fingerprint(domain);
            cache
                .lock()
                .map_err(|_| "current catalog cache lock is poisoned".to_string())?
                .insert(key, built.clone());
            built?
        }
    };
    let actual = expected.observe(actual, domain)?;
    let expected = &expected.fingerprint;
    if &actual != expected {
        return Err(format!(
            "current owned catalog differs: expected {expected}, found {actual}"
        ));
    }
    Ok(())
}

/// Bind the pure expected-catalog cache to the complete code-derived domain
/// identity. Name + version alone is insufficient: tests, embedders, or a
/// faulty registration can construct two manifests with the same persisted
/// identity but different initializer code or object ownership.
fn current_catalog_cache_key(domain: &SchemaDomain) -> String {
    let mut key = format!(
        "{}\u{1f}{}\u{1f}{:x}",
        domain.name,
        domain.supported_version(),
        domain.initialize_current as usize
    );
    for object in domain.owned_objects {
        key.push_str(&format!(
            "\u{1e}current:{}:{}",
            object.kind.sqlite_name(),
            object.name
        ));
    }
    for object in domain.retired_objects {
        key.push_str(&format!(
            "\u{1e}retired:{}:{}",
            object.kind.sqlite_name(),
            object.name
        ));
    }
    key
}

/// Object-level difference between a file's domain-owned catalog and the
/// domain's current schema, each object named `kind:name`.
#[derive(Debug, Default)]
struct CurrentCatalogDiff {
    missing: Vec<String>,
    unexpected: Vec<String>,
    changed: Vec<String>,
}

impl CurrentCatalogDiff {
    fn is_empty(&self) -> bool {
        self.missing.is_empty() && self.unexpected.is_empty() && self.changed.is_empty()
    }
}

/// Diagnose a current-version fingerprint mismatch. Runs only on the refusal
/// path: the expected side is the domain's own initializer in a private
/// in-memory database, compared entry by entry with the file's owned and
/// retired objects (normalized CREATE SQL, as in the fingerprint).
fn current_catalog_diff(
    actual: &Connection,
    domain: &SchemaDomain,
) -> Result<CurrentCatalogDiff, String> {
    let mut oracle =
        Connection::open_in_memory().map_err(|error| format!("open current oracle: {error}"))?;
    let tx = oracle
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|error| format!("begin current oracle: {error}"))?;
    (domain.initialize_current)(&tx).map_err(|error| format!("build current oracle: {error}"))?;
    tx.commit()
        .map_err(|error| format!("commit current oracle: {error}"))?;
    let expected = domain_catalog_entries(&oracle, domain)?;
    let found = domain_catalog_entries(actual, domain)?;
    let mut diff = CurrentCatalogDiff::default();
    for (object, entry) in &expected {
        match found.get(object) {
            None => diff.missing.push(object.clone()),
            Some(found_entry) if found_entry != entry => diff.changed.push(object.clone()),
            Some(_) => {}
        }
    }
    for object in found.keys() {
        if !expected.contains_key(object) {
            diff.unexpected.push(object.clone());
        }
    }
    Ok(diff)
}

/// `kind:name` -> normalized definition for every object in `conn` whose name
/// the domain owns now or owned in a supported predecessor.
fn domain_catalog_entries(
    conn: &Connection,
    domain: &SchemaDomain,
) -> Result<BTreeMap<String, String>, String> {
    let names = all_domain_objects(domain)
        .into_iter()
        .map(|object| object.name)
        .collect::<std::collections::BTreeSet<_>>();
    let mut statement = conn
        .prepare(
            "SELECT type, name, tbl_name, sql
             FROM main.sqlite_schema
             WHERE name NOT LIKE 'sqlite_%'
             ORDER BY type, name",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(|error| error.to_string())?;
    let mut entries = BTreeMap::new();
    for row in rows {
        let (kind, name, table_name, sql) = row.map_err(|error| error.to_string())?;
        if names.contains(name.as_str()) {
            entries.insert(
                format!("{kind}:{name}"),
                format!(
                    "{table_name}\u{1f}{}",
                    sql.map(|sql| normalize_schema_sql(&sql))
                        .unwrap_or_default()
                ),
            );
        }
    }
    Ok(entries)
}

fn build_current_catalog_fingerprint(
    domain: &SchemaDomain,
) -> Result<Arc<ExpectedCatalog>, String> {
    let mut expected =
        Connection::open_in_memory().map_err(|error| format!("open current oracle: {error}"))?;
    let tx = expected
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|error| format!("begin current oracle: {error}"))?;
    (domain.initialize_current)(&tx).map_err(|error| format!("build current oracle: {error}"))?;
    tx.commit()
        .map_err(|error| format!("commit current oracle: {error}"))?;
    let mut normalized = BTreeMap::new();
    let fingerprint = compact_catalog_fingerprint(&expected, domain, |sql| {
        let text = normalize_schema_sql(sql);
        normalized.insert(sql.to_owned(), text.clone());
        text
    })?;
    Ok(Arc::new(ExpectedCatalog {
        fingerprint,
        normalized,
    }))
}

fn compact_catalog_fingerprint(
    conn: &Connection,
    domain: &SchemaDomain,
    mut normalize: impl FnMut(&str) -> String,
) -> Result<String, String> {
    let expected_objects = domain.owned_objects;
    let all_objects = all_domain_objects(domain);
    let owned_by_name = all_objects
        .iter()
        .map(|object| (object.name, object))
        .collect::<BTreeMap<_, _>>();
    let current_by_name = expected_objects
        .iter()
        .map(|object| (object.name, object))
        .collect::<BTreeMap<_, _>>();
    let mut actual_names = Vec::new();
    let mut entries = Vec::with_capacity(expected_objects.len());
    let mut statement = conn
        .prepare(
            "SELECT type, name, tbl_name, sql
             FROM main.sqlite_schema
             WHERE name NOT LIKE 'sqlite_%'
             ORDER BY type, name",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(|error| error.to_string())?;
    for row in rows {
        let (kind, name, table_name, sql) = row.map_err(|error| error.to_string())?;
        if owned_by_name.contains_key(name.as_str()) {
            actual_names.push((kind.clone(), name.clone()));
        }
        if current_by_name.contains_key(name.as_str()) {
            entries.push(format!(
                "{kind}\u{1f}{name}\u{1f}{table_name}\u{1f}{}",
                sql.as_deref().map(&mut normalize).unwrap_or_default()
            ));
        }
    }
    actual_names.sort();
    let mut expected_names = expected_objects
        .iter()
        .map(|object| {
            (
                object.kind.sqlite_name().to_string(),
                object.name.to_string(),
            )
        })
        .collect::<Vec<_>>();
    expected_names.sort();
    if actual_names != expected_names {
        return Err(format!(
            "owned object set differs: expected {expected_names:?}, found {actual_names:?}"
        ));
    }

    entries.sort();
    Ok(entries.join("\u{1e}"))
}

fn all_domain_objects(domain: &SchemaDomain) -> Vec<SchemaObject> {
    domain
        .owned_objects
        .iter()
        .chain(domain.retired_objects)
        .copied()
        .collect()
}

/// Verify an on-disk predecessor against a frozen released schema builder.
///
/// The builder is run only in a private in-memory database. The comparison is
/// structured over `main.sqlite_schema`: exact owned object names/kinds,
/// normalized CREATE SQL, table xinfo and foreign keys, plus explicit-index
/// uniqueness/partial flags and xinfo. Foreign co-tenant objects are ignored.
///
/// Store crates use this from a [`SchemaPredecessor`] verifier, passing DDL
/// copied from the released tag rather than current initializer constants.
pub fn verify_released_schema_fingerprint(
    actual: &Connection,
    domain: &SchemaDomain,
    released_objects: &[SchemaObject],
    build_released: fn(&Transaction<'_>) -> Result<(), rusqlite::Error>,
) -> Result<(), String> {
    verify_released_schema(
        actual,
        domain,
        released_objects,
        build_released,
        ReleasedSchemaComparison::ExactText,
    )
}

/// Verify an on-disk predecessor against a frozen released schema builder by
/// exact physical structure, ignoring the stored CREATE text.
///
/// Same authority boundary as [`verify_released_schema_fingerprint`] (private
/// in-memory builder, exact owned object names/kinds, foreign co-tenant
/// objects ignored), but the normalized `sqlite_schema` SQL is deliberately
/// excluded from the comparison. Pre-ledger binaries re-issued their DDL
/// across releases, so lexical drift the whitespace normalizer keeps (for
/// example identifier quoting) is not release-stable evidence for those
/// catalogs.
/// Everything PRAGMA-visible remains exact: table xinfo (column order, names,
/// declared types, NOT NULL, defaults, primary-key positions), foreign keys,
/// and explicit-index uniqueness/partiality plus xinfo (column order,
/// direction, collation). Text-only clauses such as CHECK constraints are
/// invisible here; register this verifier only for released schemas that had
/// none.
pub fn verify_released_schema_structure(
    actual: &Connection,
    domain: &SchemaDomain,
    released_objects: &[SchemaObject],
    build_released: fn(&Transaction<'_>) -> Result<(), rusqlite::Error>,
) -> Result<(), String> {
    verify_released_schema(
        actual,
        domain,
        released_objects,
        build_released,
        ReleasedSchemaComparison::StructureOnly,
    )
}

/// How a frozen released catalog is compared against an on-disk one.
#[derive(Clone, Copy)]
enum ReleasedSchemaComparison {
    /// Structure plus the normalized `sqlite_schema` CREATE text.
    ExactText,
    /// Structure only; the stored CREATE text is not evidence.
    StructureOnly,
}

fn verify_released_schema(
    actual: &Connection,
    domain: &SchemaDomain,
    released_objects: &[SchemaObject],
    build_released: fn(&Transaction<'_>) -> Result<(), rusqlite::Error>,
    comparison: ReleasedSchemaComparison,
) -> Result<(), String> {
    let mut expected = Connection::open_in_memory()
        .map_err(|error| format!("open fingerprint oracle: {error}"))?;
    let tx = expected
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|error| format!("begin fingerprint oracle: {error}"))?;
    build_released(&tx).map_err(|error| format!("build fingerprint oracle: {error}"))?;
    tx.commit()
        .map_err(|error| format!("commit fingerprint oracle: {error}"))?;

    let expected_names = catalog_names(&expected, released_objects)
        .map_err(|error| format!("read fingerprint oracle: {error}"))?;
    let mut declared_expected = released_objects
        .iter()
        .map(|object| {
            (
                object.kind.sqlite_name().to_string(),
                object.name.to_string(),
            )
        })
        .collect::<Vec<_>>();
    declared_expected.sort();
    if expected_names != declared_expected {
        return Err(format!(
            "frozen builder produced {expected_names:?}, manifest declares {declared_expected:?}"
        ));
    }

    let actual_names = catalog_names(actual, &all_domain_objects(domain))
        .map_err(|error| format!("read actual catalog: {error}"))?;
    if actual_names != declared_expected {
        return Err(format!(
            "owned object set differs: expected {declared_expected:?}, found {actual_names:?}"
        ));
    }

    for object in released_objects {
        let mut wanted = catalog_fingerprint(&expected, object)
            .map_err(|error| format!("fingerprint oracle {}: {error}", object.name))?;
        let mut found = catalog_fingerprint(actual, object)
            .map_err(|error| format!("fingerprint actual {}: {error}", object.name))?;
        if matches!(comparison, ReleasedSchemaComparison::StructureOnly) {
            wanted.normalized_sql = None;
            found.normalized_sql = None;
        }
        if found != wanted {
            return Err(format!(
                "object `{}` differs: expected {wanted:?}, found {found:?}",
                object.name
            ));
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct CatalogObjectFingerprint {
    kind: String,
    name: String,
    table_name: String,
    normalized_sql: Option<String>,
    table_columns: Vec<TableColumnFingerprint>,
    foreign_keys: Vec<ForeignKeyFingerprint>,
    index: Option<IndexFingerprint>,
}

#[derive(Debug, PartialEq, Eq)]
struct TableColumnFingerprint {
    cid: i64,
    name: String,
    declared_type: String,
    not_null: bool,
    default_value: Option<String>,
    primary_key_position: i64,
    hidden: i64,
}

#[derive(Debug, PartialEq, Eq)]
struct ForeignKeyFingerprint {
    id: i64,
    sequence: i64,
    target_table: String,
    from_column: String,
    to_column: Option<String>,
    on_update: String,
    on_delete: String,
    match_clause: String,
}

#[derive(Debug, PartialEq, Eq)]
struct IndexFingerprint {
    unique: bool,
    origin: String,
    partial: bool,
    columns: Vec<IndexColumnFingerprint>,
}

#[derive(Debug, PartialEq, Eq)]
struct IndexColumnFingerprint {
    sequence: i64,
    column_id: i64,
    name: Option<String>,
    descending: bool,
    collation: Option<String>,
    key: bool,
}

fn catalog_names(
    conn: &Connection,
    objects: &[SchemaObject],
) -> Result<Vec<(String, String)>, rusqlite::Error> {
    let mut found = Vec::new();
    let mut statement = conn.prepare(
        "SELECT type, name FROM main.sqlite_schema
         WHERE name = ?1 AND name NOT LIKE 'sqlite_%'
         ORDER BY type, name",
    )?;
    for object in objects {
        let rows = statement.query_map([object.name], |row| Ok((row.get(0)?, row.get(1)?)))?;
        found.extend(rows.collect::<Result<Vec<_>, _>>()?);
    }
    found.sort();
    found.dedup();
    Ok(found)
}

fn catalog_fingerprint(
    conn: &Connection,
    object: &SchemaObject,
) -> Result<CatalogObjectFingerprint, rusqlite::Error> {
    let (kind, name, table_name, sql): (String, String, String, Option<String>) = conn.query_row(
        "SELECT type, name, tbl_name, sql FROM main.sqlite_schema WHERE name = ?1",
        [object.name],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    let (table_columns, foreign_keys) = if kind == "table" || kind == "view" {
        (
            table_columns(conn, object.name)?,
            foreign_keys(conn, object.name)?,
        )
    } else {
        (Vec::new(), Vec::new())
    };
    let index = if kind == "index" {
        Some(index_fingerprint(conn, &table_name, object.name)?)
    } else {
        None
    };
    Ok(CatalogObjectFingerprint {
        kind,
        name,
        table_name,
        normalized_sql: sql.map(|sql| normalize_schema_sql(&sql)),
        table_columns,
        foreign_keys,
        index,
    })
}

fn table_columns(
    conn: &Connection,
    table: &str,
) -> Result<Vec<TableColumnFingerprint>, rusqlite::Error> {
    let mut statement = conn.prepare(
        "SELECT cid, name, type, \"notnull\", dflt_value, pk, hidden
         FROM pragma_table_xinfo(?1, 'main')
         ORDER BY cid",
    )?;
    let rows = statement.query_map([table], |row| {
        Ok(TableColumnFingerprint {
            cid: row.get(0)?,
            name: row.get(1)?,
            declared_type: row.get(2)?,
            not_null: row.get(3)?,
            default_value: row.get(4)?,
            primary_key_position: row.get(5)?,
            hidden: row.get(6)?,
        })
    })?;
    rows.collect()
}

fn foreign_keys(
    conn: &Connection,
    table: &str,
) -> Result<Vec<ForeignKeyFingerprint>, rusqlite::Error> {
    let mut statement = conn.prepare(
        "SELECT id, seq, \"table\", \"from\", \"to\", on_update, on_delete, \"match\"
         FROM pragma_foreign_key_list(?1, 'main')
         ORDER BY id, seq",
    )?;
    let rows = statement.query_map([table], |row| {
        Ok(ForeignKeyFingerprint {
            id: row.get(0)?,
            sequence: row.get(1)?,
            target_table: row.get(2)?,
            from_column: row.get(3)?,
            to_column: row.get(4)?,
            on_update: row.get(5)?,
            on_delete: row.get(6)?,
            match_clause: row.get(7)?,
        })
    })?;
    rows.collect()
}

fn index_fingerprint(
    conn: &Connection,
    table: &str,
    index: &str,
) -> Result<IndexFingerprint, rusqlite::Error> {
    let (unique, origin, partial): (bool, String, bool) = conn.query_row(
        "SELECT \"unique\", origin, partial
         FROM pragma_index_list(?1, 'main')
         WHERE name = ?2",
        rusqlite::params![table, index],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    let mut statement = conn.prepare(
        "SELECT seqno, cid, name, desc, coll, key
         FROM pragma_index_xinfo(?1, 'main')
         ORDER BY seqno",
    )?;
    let columns = statement
        .query_map([index], |row| {
            Ok(IndexColumnFingerprint {
                sequence: row.get(0)?,
                column_id: row.get(1)?,
                name: row.get(2)?,
                descending: row.get(3)?,
                collation: row.get(4)?,
                key: row.get(5)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(IndexFingerprint {
        unique,
        origin,
        partial,
        columns,
    })
}

fn normalize_schema_sql(sql: &str) -> String {
    #[derive(Clone, Copy)]
    enum LexState {
        Normal,
        SingleQuoted,
        DoubleQuoted,
        BacktickQuoted,
        BracketQuoted,
        LineComment,
        BlockComment,
    }

    let bytes = sql.as_bytes();
    let mut collapsed = Vec::with_capacity(bytes.len());
    let mut state = LexState::Normal;
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        match state {
            LexState::Normal => {
                if byte.is_ascii_whitespace() {
                    if collapsed.last().is_some_and(|last| *last != b' ') {
                        collapsed.push(b' ');
                    }
                } else {
                    collapsed.push(byte);
                    state = match byte {
                        b'\'' => LexState::SingleQuoted,
                        b'"' => LexState::DoubleQuoted,
                        b'`' => LexState::BacktickQuoted,
                        b'[' => LexState::BracketQuoted,
                        b'-' if bytes.get(index + 1) == Some(&b'-') => LexState::LineComment,
                        b'/' if bytes.get(index + 1) == Some(&b'*') => LexState::BlockComment,
                        _ => LexState::Normal,
                    };
                }
            }
            LexState::SingleQuoted | LexState::DoubleQuoted | LexState::BacktickQuoted => {
                collapsed.push(byte);
                let delimiter = match state {
                    LexState::SingleQuoted => b'\'',
                    LexState::DoubleQuoted => b'"',
                    LexState::BacktickQuoted => b'`',
                    _ => unreachable!(),
                };
                if byte == delimiter {
                    if bytes.get(index + 1) == Some(&delimiter) {
                        index += 1;
                        collapsed.push(delimiter);
                    } else {
                        state = LexState::Normal;
                    }
                }
            }
            LexState::BracketQuoted => {
                collapsed.push(byte);
                if byte == b']' {
                    if bytes.get(index + 1) == Some(&b']') {
                        index += 1;
                        collapsed.push(b']');
                    } else {
                        state = LexState::Normal;
                    }
                }
            }
            LexState::LineComment => {
                collapsed.push(byte);
                if byte == b'\n' || byte == b'\r' {
                    state = LexState::Normal;
                }
            }
            LexState::BlockComment => {
                collapsed.push(byte);
                if byte == b'*' && bytes.get(index + 1) == Some(&b'/') {
                    index += 1;
                    collapsed.push(b'/');
                    state = LexState::Normal;
                }
            }
        }
        index += 1;
    }

    const IF_NOT_EXISTS: &[u8] = b"IF NOT EXISTS";
    let mut normalized = Vec::with_capacity(collapsed.len());
    let mut state = LexState::Normal;
    let mut index = 0;
    while index < collapsed.len() {
        let byte = collapsed[index];
        if matches!(state, LexState::Normal)
            && collapsed
                .get(index..index + IF_NOT_EXISTS.len())
                .is_some_and(|candidate| candidate.eq_ignore_ascii_case(IF_NOT_EXISTS))
            && (index == 0 || !is_sql_identifier_byte(collapsed[index - 1]))
            && collapsed
                .get(index + IF_NOT_EXISTS.len())
                .is_none_or(|after| !is_sql_identifier_byte(*after))
        {
            index += IF_NOT_EXISTS.len();
            if collapsed.get(index) == Some(&b' ') {
                index += 1;
            }
            continue;
        }
        normalized.push(byte);
        match state {
            LexState::Normal => {
                state = match byte {
                    b'\'' => LexState::SingleQuoted,
                    b'"' => LexState::DoubleQuoted,
                    b'`' => LexState::BacktickQuoted,
                    b'[' => LexState::BracketQuoted,
                    b'-' if collapsed.get(index + 1) == Some(&b'-') => LexState::LineComment,
                    b'/' if collapsed.get(index + 1) == Some(&b'*') => LexState::BlockComment,
                    _ => LexState::Normal,
                };
            }
            LexState::SingleQuoted | LexState::DoubleQuoted | LexState::BacktickQuoted => {
                let delimiter = match state {
                    LexState::SingleQuoted => b'\'',
                    LexState::DoubleQuoted => b'"',
                    LexState::BacktickQuoted => b'`',
                    _ => unreachable!(),
                };
                if byte == delimiter {
                    if collapsed.get(index + 1) == Some(&delimiter) {
                        index += 1;
                        normalized.push(delimiter);
                    } else {
                        state = LexState::Normal;
                    }
                }
            }
            LexState::BracketQuoted => {
                if byte == b']' {
                    if collapsed.get(index + 1) == Some(&b']') {
                        index += 1;
                        normalized.push(b']');
                    } else {
                        state = LexState::Normal;
                    }
                }
            }
            LexState::LineComment => {
                if byte == b'\n' || byte == b'\r' {
                    state = LexState::Normal;
                }
            }
            LexState::BlockComment => {
                if byte == b'*' && collapsed.get(index + 1) == Some(&b'/') {
                    index += 1;
                    normalized.push(b'/');
                    state = LexState::Normal;
                }
            }
        }
        index += 1;
    }
    String::from_utf8(normalized).unwrap_or_else(|_| sql.to_string())
}

fn is_sql_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn unsupported_predecessor(domain: &SchemaDomain, found: i64) -> SqliteStoreError {
    SqliteStoreError::UnsupportedSchemaPredecessor {
        domain: domain.name.to_string(),
        found,
        supported: domain.supported_version(),
        allowed: domain.allowed_existing_versions.to_vec(),
    }
}

/// Return owned catalog names already present in `main`.
///
/// A wrong-kind collision is included (and annotated with its actual kind)
/// because object names themselves are the ownership boundary.
fn find_owned_objects(
    conn: &Connection,
    domain: &SchemaDomain,
) -> Result<Vec<String>, SqliteStoreError> {
    let mut found = Vec::new();
    let mut stmt = conn.prepare(
        "SELECT type, name FROM main.sqlite_schema
         WHERE name = ?1 AND name NOT LIKE 'sqlite_%'
         ORDER BY type, name",
    )?;
    for expected in domain.owned_objects.iter().chain(domain.retired_objects) {
        let rows = stmt.query_map([expected.name], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (actual_kind, name) = row?;
            found.push(format!(
                "{actual_kind}:{name} (expected {})",
                expected.kind.sqlite_name()
            ));
        }
    }
    found.sort();
    found.dedup();
    Ok(found)
}

fn ledger_table_exists(conn: &Connection) -> Result<bool, SqliteStoreError> {
    let exists = conn
        .query_row(
            "SELECT 1 FROM main.sqlite_master WHERE type = 'table' AND name = 'meerkat_schema'",
            [],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    Ok(exists)
}

fn malformed(detail: String) -> SqliteStoreError {
    SqliteStoreError::LedgerMalformed { detail }
}

/// Validate the pinned ledger shape against `main`'s real catalog.
///
/// `domain` must be `TEXT` and the *sole* primary-key column (a composite
/// key would permit multiple rows per domain); `version` must be
/// `INTEGER NOT NULL`. Columns beyond the pinned pair are tolerated as long
/// as they carry no primary-key position, so a future ledger protocol can
/// extend the table compatibly. The schema-qualified `pragma_table_info`
/// resolves in `main`, so a TEMP shadow cannot satisfy this check.
fn validate_ledger_shape(conn: &Connection) -> Result<(), SqliteStoreError> {
    let mut stmt = conn.prepare(
        "SELECT name, type, \"notnull\", pk FROM pragma_table_info('meerkat_schema', 'main')",
    )?;
    let mut rows = stmt.query([])?;
    let mut domain_ok = false;
    let mut version_ok = false;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let decl_type: String = row.get(1)?;
        let notnull: bool = row.get(2)?;
        let pk: i64 = row.get(3)?;
        match name.as_str() {
            "domain" => {
                if !decl_type.eq_ignore_ascii_case("TEXT") || pk != 1 {
                    return Err(malformed(format!(
                        "column `domain` must be `TEXT PRIMARY KEY`, found type `{decl_type}` \
                         with pk position {pk}"
                    )));
                }
                domain_ok = true;
            }
            "version" => {
                if !decl_type.eq_ignore_ascii_case("INTEGER") || !notnull || pk != 0 {
                    return Err(malformed(format!(
                        "column `version` must be non-key `INTEGER NOT NULL`, found type \
                         `{decl_type}` notnull={notnull} pk position {pk}"
                    )));
                }
                version_ok = true;
            }
            other => {
                if pk != 0 {
                    return Err(malformed(format!(
                        "unexpected primary-key column `{other}`"
                    )));
                }
            }
        }
    }
    if !domain_ok || !version_ok {
        return Err(malformed(
            "table lacks the pinned `domain`/`version` columns".to_string(),
        ));
    }
    let mut trigger_stmt = conn.prepare(
        "SELECT 'main', name FROM main.sqlite_schema
         WHERE type = 'trigger' AND tbl_name = 'meerkat_schema' COLLATE NOCASE
         UNION ALL
         SELECT 'temp', name FROM temp.sqlite_schema
         WHERE type = 'trigger' AND tbl_name = 'meerkat_schema' COLLATE NOCASE
         ORDER BY 1, 2",
    )?;
    let triggers = trigger_stmt
        .query_map([], |row| {
            Ok(format!(
                "{}.{}",
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if !triggers.is_empty() {
        return Err(malformed(format!(
            "table has attached triggers {triggers:?}; ledger writes must be isolated"
        )));
    }
    Ok(())
}

/// Read one domain's version, refusing corrupt ledger state typed: more than
/// one row per domain (impossible under the validated single-column primary
/// key; kept as defense in depth) and non-positive versions (0 is the
/// implicit "no row" reading and negatives are meaningless — a stored
/// non-positive version is damage to refuse, not an old schema to re-migrate
/// over).
fn read_version(conn: &Connection, domain: &str) -> Result<Option<i64>, SqliteStoreError> {
    let mut stmt = conn.prepare("SELECT version FROM main.meerkat_schema WHERE domain = ?1")?;
    let mut rows = stmt.query([domain])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let version: i64 = row.get(0)?;
    if rows.next()?.is_some() {
        return Err(malformed(format!(
            "multiple ledger rows for domain `{domain}`"
        )));
    }
    if version <= 0 {
        return Err(malformed(format!(
            "domain `{domain}` records non-positive version {version}"
        )));
    }
    Ok(Some(version))
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::profile::{ConnectionProfile, open};

    #[test]
    fn catalog_lookup_keeps_unprepared_and_poisoned_apart() {
        assert_eq!(
            try_cached_current_catalog(None, "domain"),
            Err(CurrentCatalogUnavailability::NotPrepared)
        );
        let cache = CurrentCatalogCache::default();
        assert_eq!(
            try_cached_current_catalog(Some(&cache), "domain"),
            Err(CurrentCatalogUnavailability::NotPrepared)
        );
        let catalog = Arc::new(ExpectedCatalog {
            fingerprint: "catalog".to_string(),
            normalized: BTreeMap::new(),
        });
        cache
            .lock()
            .unwrap()
            .insert("domain".to_string(), Ok(Arc::clone(&catalog)));
        assert_eq!(
            try_cached_current_catalog(Some(&cache), "domain"),
            Ok(Ok(catalog))
        );
        let poisoned = std::sync::Arc::new(CurrentCatalogCache::default());
        let holder = std::sync::Arc::clone(&poisoned);
        let _ = std::thread::spawn(move || {
            let _held = holder.lock().unwrap();
            panic!("poison the catalog cache");
        })
        .join();
        assert_eq!(
            try_cached_current_catalog(Some(&poisoned), "domain"),
            Err(CurrentCatalogUnavailability::Poisoned)
        );
    }

    fn create_t1(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
        tx.execute_batch("CREATE TABLE IF NOT EXISTS t1 (x INTEGER)")
    }

    fn add_column_guarded(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
        let has_column = tx
            .prepare("PRAGMA table_info(t1)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?
            .iter()
            .any(|name| name == "y");
        if !has_column {
            tx.execute_batch("ALTER TABLE t1 ADD COLUMN y TEXT")?;
        }
        Ok(())
    }

    fn initialize_v2(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
        create_t1(tx)?;
        add_column_guarded(tx)
    }

    fn initialize_v2_alt(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
        tx.execute_batch("CREATE TABLE t1 (x INTEGER, z BLOB)")
    }

    const RELEASED_V1_OBJECTS: &[SchemaObject] = &[SchemaObject {
        kind: SchemaObjectKind::Table,
        name: "t1",
    }];

    fn verify_v1(conn: &Connection) -> Result<(), String> {
        verify_released_schema_fingerprint(conn, &DOMAIN_V2, RELEASED_V1_OBJECTS, create_t1)
    }

    const DOMAIN_V1: SchemaDomain = SchemaDomain {
        name: "test-domain",
        migrations: &[Migration {
            version: 1,
            name: "base",
            apply: create_t1,
        }],
        initialize_current: create_t1,
        allowed_existing_versions: &[1],
        bridge_recoverable_versions: &[1],
        released_predecessors: &[],
        owned_objects: &[SchemaObject {
            kind: SchemaObjectKind::Table,
            name: "t1",
        }],
        retired_objects: &[],
    };

    const DOMAIN_V2: SchemaDomain = SchemaDomain {
        name: "test-domain",
        migrations: &[
            Migration {
                version: 1,
                name: "base",
                apply: create_t1,
            },
            Migration {
                version: 2,
                name: "add-y",
                apply: add_column_guarded,
            },
        ],
        initialize_current: initialize_v2,
        allowed_existing_versions: &[1, 2],
        bridge_recoverable_versions: &[1],
        released_predecessors: &[SchemaPredecessor {
            version: 1,
            verify: verify_v1,
        }],
        owned_objects: &[SchemaObject {
            kind: SchemaObjectKind::Table,
            name: "t1",
        }],
        retired_objects: &[],
    };

    const DOMAIN_V2_ALT_INITIALIZER: SchemaDomain = SchemaDomain {
        name: "test-domain",
        migrations: &[
            Migration {
                version: 1,
                name: "base",
                apply: create_t1,
            },
            Migration {
                version: 2,
                name: "alt-current",
                apply: add_column_guarded,
            },
        ],
        initialize_current: initialize_v2_alt,
        allowed_existing_versions: &[2],
        bridge_recoverable_versions: &[1],
        released_predecessors: &[],
        owned_objects: &[SchemaObject {
            kind: SchemaObjectKind::Table,
            name: "t1",
        }],
        retired_objects: &[],
    };

    fn temp_conn(dir: &tempfile::TempDir) -> Connection {
        open(&dir.path().join("db.sqlite3"), ConnectionProfile::PRIMARY).expect("open")
    }

    #[test]
    fn structure_verifier_ignores_create_text_but_rejects_shape_drift() {
        const STRUCTURE_OBJECTS: &[SchemaObject] = &[
            SchemaObject {
                kind: SchemaObjectKind::Table,
                name: "t1",
            },
            SchemaObject {
                kind: SchemaObjectKind::Index,
                name: "t1_idx",
            },
        ];
        fn build_frozen(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS t1 (x INTEGER NOT NULL);
                 CREATE INDEX IF NOT EXISTS t1_idx ON t1(x DESC);",
            )
        }
        const STRUCTURE_DOMAIN: SchemaDomain = SchemaDomain {
            name: "structure-domain",
            migrations: &[Migration {
                version: 1,
                name: "base",
                apply: build_frozen,
            }],
            initialize_current: build_frozen,
            allowed_existing_versions: &[1],
            bridge_recoverable_versions: &[1],
            released_predecessors: &[],
            owned_objects: STRUCTURE_OBJECTS,
            retired_objects: &[],
        };
        let make = |ddl: &str| {
            let conn = Connection::open_in_memory().expect("in-memory fixture");
            conn.execute_batch(ddl).expect("fixture ddl");
            conn
        };

        // Identifier quoting survives in the stored CREATE text (unlike the
        // IF NOT EXISTS clause, which SQLite strips before storing), so this
        // catalog is lexically distinct but structurally identical.
        let quoted = make(
            "CREATE TABLE \"t1\" (x INTEGER NOT NULL);
             CREATE INDEX t1_idx ON t1(x DESC);",
        );
        verify_released_schema_structure(
            &quoted,
            &STRUCTURE_DOMAIN,
            STRUCTURE_OBJECTS,
            build_frozen,
        )
        .expect("CREATE-text drift alone must pass the structural verifier");
        verify_released_schema_fingerprint(
            &quoted,
            &STRUCTURE_DOMAIN,
            STRUCTURE_OBJECTS,
            build_frozen,
        )
        .expect_err("the exact-text verifier must still reject the same catalog");

        let wrong_type = make(
            "CREATE TABLE t1 (x TEXT NOT NULL);
             CREATE INDEX t1_idx ON t1(x DESC);",
        );
        verify_released_schema_structure(
            &wrong_type,
            &STRUCTURE_DOMAIN,
            STRUCTURE_OBJECTS,
            build_frozen,
        )
        .expect_err("column type drift must fail structurally");

        let wrong_index = make(
            "CREATE TABLE t1 (x INTEGER NOT NULL);
             CREATE INDEX t1_idx ON t1(x ASC);",
        );
        verify_released_schema_structure(
            &wrong_index,
            &STRUCTURE_DOMAIN,
            STRUCTURE_OBJECTS,
            build_frozen,
        )
        .expect_err("index direction drift must fail structurally");

        let missing_index = make("CREATE TABLE t1 (x INTEGER NOT NULL);");
        verify_released_schema_structure(
            &missing_index,
            &STRUCTURE_DOMAIN,
            STRUCTURE_OBJECTS,
            build_frozen,
        )
        .expect_err("a missing owned index must fail the object-set check");
    }

    #[test]
    fn fresh_file_initializes_current_and_stamps() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        let report = apply_domain_migrations(&mut conn, &DOMAIN_V2).expect("apply");
        assert_eq!(
            report,
            LedgerReport {
                from_version: 0,
                to_version: 2
            }
        );
        assert_eq!(domain_version(&conn, "test-domain").expect("read"), Some(2));
        conn.execute("INSERT INTO t1 (x, y) VALUES (1, 'a')", [])
            .expect("schema converged");
    }

    #[test]
    fn second_open_is_current_noop() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        apply_domain_migrations(&mut conn, &DOMAIN_V2).expect("first");
        let report = apply_domain_migrations(&mut conn, &DOMAIN_V2).expect("second");
        assert!(!report.migrated());
    }

    #[test]
    fn current_oracle_cache_binds_initializer_and_manifest_not_only_name_version() {
        let first_dir = tempfile::tempdir().expect("first tempdir");
        let mut first = temp_conn(&first_dir);
        apply_domain_migrations(&mut first, &DOMAIN_V2).expect("first current");

        let second_dir = tempfile::tempdir().expect("second tempdir");
        let mut second = temp_conn(&second_dir);
        apply_domain_migrations(&mut second, &DOMAIN_V2_ALT_INITIALIZER).expect("alt current");
        let columns: Vec<String> = second
            .prepare("PRAGMA table_info(t1)")
            .expect("prepare")
            .query_map([], |row| row.get(1))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("columns");
        assert_eq!(columns, vec!["x", "z"]);
    }

    #[test]
    fn current_row_with_partial_catalog_is_refused_before_noop() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        apply_domain_migrations(&mut conn, &DOMAIN_V2).expect("current");
        conn.execute_batch("ALTER TABLE t1 ADD COLUMN candidate_partial TEXT")
            .expect("partial candidate mutation");
        let err = apply_domain_migrations(&mut conn, &DOMAIN_V2).expect_err("refuse current shape");
        match err {
            SqliteStoreError::CurrentSchemaMismatch {
                version: 2,
                missing_objects,
                unexpected_objects,
                changed_objects,
                ..
            } => {
                assert!(missing_objects.is_empty(), "{missing_objects:?}");
                assert!(unexpected_objects.is_empty(), "{unexpected_objects:?}");
                assert_eq!(changed_objects, vec!["table:t1".to_string()]);
            }
            other => panic!("expected a typed current-schema mismatch, got {other:?}"),
        }
        assert_eq!(
            domain_version(&conn, DOMAIN_V2.name).expect("ledger"),
            Some(2)
        );
    }

    #[test]
    fn current_row_without_its_owned_objects_names_them() {
        // A file stamped with this domain's current version by a build that
        // reused the number for a different schema: the owned table is absent.
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        apply_domain_migrations(&mut conn, &DOMAIN_V2).expect("current");
        conn.execute_batch("DROP TABLE t1; CREATE TABLE unrelated_candidate (x INTEGER)")
            .expect("foreign-shaped current");
        let err = apply_domain_migrations(&mut conn, &DOMAIN_V2).expect_err("refuse current row");
        match err {
            SqliteStoreError::CurrentSchemaMismatch {
                version: 2,
                missing_objects,
                unexpected_objects,
                changed_objects,
                ..
            } => {
                assert_eq!(missing_objects, vec!["table:t1".to_string()]);
                // Foreign co-tenant objects are not this domain's business.
                assert!(unexpected_objects.is_empty(), "{unexpected_objects:?}");
                assert!(changed_objects.is_empty(), "{changed_objects:?}");
            }
            other => panic!("expected a typed current-schema mismatch, got {other:?}"),
        }
    }

    #[test]
    fn upgrade_applies_only_pending() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        apply_domain_migrations(&mut conn, &DOMAIN_V1).expect("v1");
        let report = apply_domain_migrations(&mut conn, &DOMAIN_V2).expect("v2");
        assert_eq!(
            report,
            LedgerReport {
                from_version: 1,
                to_version: 2
            }
        );
    }

    #[test]
    fn allowed_version_with_wrong_catalog_is_refused_without_migration() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        apply_domain_migrations(&mut conn, &DOMAIN_V1).expect("v1");
        conn.execute_batch("ALTER TABLE t1 ADD COLUMN candidate_only TEXT")
            .expect("candidate shape");
        let err = apply_domain_migrations(&mut conn, &DOMAIN_V2).expect_err("refuse fingerprint");
        assert!(matches!(
            err,
            SqliteStoreError::SchemaFingerprintMismatch { version: 1, .. }
        ));
        assert_eq!(
            domain_version(&conn, DOMAIN_V1.name).expect("ledger"),
            Some(1),
            "fingerprint refusal advanced the ledger"
        );
        let columns: Vec<String> = conn
            .prepare("PRAGMA table_info(t1)")
            .expect("prepare")
            .query_map([], |row| row.get(1))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("columns");
        assert_eq!(columns, vec!["x", "candidate_only"]);
    }

    #[test]
    fn pre_floor_and_gap_versions_are_refused_without_mutation() {
        fn no_op(_tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
            Ok(())
        }
        fn verify_v2(_conn: &Connection) -> Result<(), String> {
            Ok(())
        }
        const DOMAIN_V3_FLOOR_2: SchemaDomain = SchemaDomain {
            name: "floor-domain",
            migrations: &[
                Migration {
                    version: 1,
                    name: "base",
                    apply: no_op,
                },
                Migration {
                    version: 2,
                    name: "released-floor",
                    apply: no_op,
                },
                Migration {
                    version: 3,
                    name: "current",
                    apply: no_op,
                },
            ],
            initialize_current: no_op,
            allowed_existing_versions: &[2, 3],
            bridge_recoverable_versions: &[1],
            released_predecessors: &[SchemaPredecessor {
                version: 2,
                verify: verify_v2,
            }],
            owned_objects: &[],
            retired_objects: &[],
        };
        const DOMAIN_V4_GAP_3: SchemaDomain = SchemaDomain {
            name: "gap-domain",
            migrations: &[
                Migration {
                    version: 1,
                    name: "old",
                    apply: no_op,
                },
                Migration {
                    version: 2,
                    name: "released-floor",
                    apply: no_op,
                },
                Migration {
                    version: 3,
                    name: "unreleased-candidate",
                    apply: no_op,
                },
                Migration {
                    version: 4,
                    name: "current",
                    apply: no_op,
                },
            ],
            initialize_current: no_op,
            allowed_existing_versions: &[2, 4],
            bridge_recoverable_versions: &[1],
            released_predecessors: &[SchemaPredecessor {
                version: 2,
                verify: verify_v2,
            }],
            owned_objects: &[],
            retired_objects: &[],
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        conn.execute_batch(CREATE_LEDGER_SQL).expect("ledger");
        conn.execute(
            "INSERT INTO main.meerkat_schema (domain, version) VALUES (?1, 1)",
            [DOMAIN_V3_FLOOR_2.name],
        )
        .expect("pre-floor row");
        let err =
            apply_domain_migrations(&mut conn, &DOMAIN_V3_FLOOR_2).expect_err("refuse pre-floor");
        assert!(matches!(
            err,
            SqliteStoreError::UnsupportedSchemaPredecessor { found: 1, .. }
        ));
        assert_eq!(
            domain_version(&conn, DOMAIN_V3_FLOOR_2.name).expect("ledger"),
            Some(1)
        );

        conn.execute(
            "INSERT INTO main.meerkat_schema (domain, version) VALUES (?1, 3)",
            [DOMAIN_V4_GAP_3.name],
        )
        .expect("gap row");
        let err = apply_domain_migrations(&mut conn, &DOMAIN_V4_GAP_3).expect_err("refuse gap");
        assert!(matches!(
            err,
            SqliteStoreError::UnsupportedSchemaPredecessor { found: 3, .. }
        ));
        assert_eq!(
            domain_version(&conn, DOMAIN_V4_GAP_3.name).expect("ledger"),
            Some(3)
        );
    }

    #[test]
    fn unledgered_owned_objects_are_refused_without_mutation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        conn.execute_batch("CREATE TABLE t1 (x INTEGER)")
            .expect("unknown unledgered ddl");
        let err = apply_domain_migrations(&mut conn, &DOMAIN_V2).expect_err("refuse");
        assert!(matches!(
            err,
            SqliteStoreError::UnledgeredDomainObjects { .. }
        ));
        assert!(
            !ledger_table_exists(&conn).expect("ledger presence"),
            "eligibility refusal must not create the ledger"
        );
        let columns: Vec<String> = conn
            .prepare("PRAGMA table_info(t1)")
            .expect("prepare")
            .query_map([], |row| row.get(1))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("columns");
        assert_eq!(columns, vec!["x"], "refusal mutated unknown schema");
    }

    #[test]
    fn maintenance_bridge_authenticates_exact_v1_and_migrates_to_v2() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        conn.execute_batch("CREATE TABLE t1 (x INTEGER)")
            .expect("historical unledgered v1");

        let report =
            bridge_unledgered_domain(&mut conn, &DOMAIN_V2, 2, &[1], None).expect("bridge");
        assert_eq!(
            report,
            MaintenanceBridgeReport {
                from_version: 1,
                to_version: 2,
                prepared: 0,
                refused: Vec::new(),
            }
        );
        assert_eq!(
            domain_version(&conn, DOMAIN_V2.name).expect("ledger"),
            Some(2)
        );
        let columns = conn
            .prepare("PRAGMA table_info(t1)")
            .expect("prepare")
            .query_map([], |row| row.get::<_, String>(1))
            .expect("query")
            .collect::<Result<Vec<_>, _>>()
            .expect("columns");
        assert_eq!(columns, vec!["x", "y"]);

        let second = bridge_unledgered_domain(&mut conn, &DOMAIN_V2, 2, &[1], None)
            .expect("idempotent bridge");
        assert_eq!(
            second,
            MaintenanceBridgeReport {
                from_version: 2,
                to_version: 2,
                prepared: 0,
                refused: Vec::new(),
            }
        );
    }

    #[test]
    fn maintenance_bridge_prepares_and_upgrades_existing_v1_row() {
        fn normalize_existing(
            tx: &Transaction<'_>,
        ) -> Result<MaintenancePrepareReport, rusqlite::Error> {
            let changed = tx.execute("UPDATE t1 SET x = x + 1", [])?;
            Ok(MaintenancePrepareReport::rewrote(changed))
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        apply_domain_migrations(&mut conn, &DOMAIN_V1).expect("ledgered v1");
        conn.execute("INSERT INTO t1 (x) VALUES (7)", [])
            .expect("historical data");

        let report =
            bridge_unledgered_domain(&mut conn, &DOMAIN_V2, 2, &[1], Some(normalize_existing))
                .expect("bridge ledgered predecessor");
        assert_eq!(
            report,
            MaintenanceBridgeReport {
                from_version: 1,
                to_version: 2,
                prepared: 1,
                refused: Vec::new(),
            }
        );
        assert_eq!(
            domain_version(&conn, DOMAIN_V2.name).expect("ledger"),
            Some(2)
        );
        assert_eq!(
            conn.query_row("SELECT x FROM t1", [], |row| row.get::<_, i64>(0))
                .expect("prepared row"),
            8
        );
        conn.execute("INSERT INTO t1 (x, y) VALUES (9, 'migrated')", [])
            .expect("v2 shape");
    }

    #[test]
    fn maintenance_bridge_prepares_existing_target_and_reports_durable_changes() {
        fn normalize_target(
            tx: &Transaction<'_>,
        ) -> Result<MaintenancePrepareReport, rusqlite::Error> {
            let changed = tx.execute("UPDATE t1 SET x = x + 1", [])?;
            Ok(MaintenancePrepareReport::rewrote(changed))
        }
        fn mutate_then_fail(
            tx: &Transaction<'_>,
        ) -> Result<MaintenancePrepareReport, rusqlite::Error> {
            tx.execute("UPDATE t1 SET x = 99", [])?;
            tx.execute_batch("THIS IS NOT SQL")?;
            Ok(MaintenancePrepareReport::rewrote(1))
        }
        fn rolls_back_then_begins_and_fails(
            tx: &Transaction<'_>,
        ) -> Result<MaintenancePrepareReport, rusqlite::Error> {
            tx.execute_batch("UPDATE t1 SET x = 99; ROLLBACK; BEGIN; THIS IS NOT SQL")?;
            Ok(MaintenancePrepareReport::rewrote(1))
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        apply_domain_migrations(&mut conn, &DOMAIN_V2).expect("ledgered target");
        conn.execute("INSERT INTO t1 (x, y) VALUES (7, 'target')", [])
            .expect("target data");

        let report =
            bridge_unledgered_domain(&mut conn, &DOMAIN_V2, 2, &[1], Some(normalize_target))
                .expect("prepare target");
        assert_eq!(
            report,
            MaintenanceBridgeReport {
                from_version: 2,
                to_version: 2,
                prepared: 1,
                refused: Vec::new(),
            }
        );
        assert!(!report.migrated());
        assert!(report.changed());
        assert_eq!(
            conn.query_row("SELECT x FROM t1", [], |row| row.get::<_, i64>(0))
                .expect("prepared target row"),
            8
        );
        assert_eq!(
            domain_version(&conn, DOMAIN_V2.name).expect("ledger"),
            Some(2)
        );

        let err = bridge_unledgered_domain(&mut conn, &DOMAIN_V2, 2, &[1], Some(mutate_then_fail))
            .expect_err("target prepare failure");
        assert!(matches!(
            err,
            SqliteStoreError::MigrationFailed { ref name, .. }
                if name == "maintenance-prepare"
        ));
        assert_eq!(
            conn.query_row("SELECT x FROM t1", [], |row| row.get::<_, i64>(0))
                .expect("row after rollback"),
            8
        );

        let err = bridge_unledgered_domain(
            &mut conn,
            &DOMAIN_V2,
            2,
            &[1],
            Some(rolls_back_then_begins_and_fails),
        )
        .expect_err("target custody loss");
        assert!(matches!(
            err,
            SqliteStoreError::MigrationBrokeTransaction { ref name, .. }
                if name == "maintenance-prepare"
        ));
        assert_eq!(
            conn.query_row("SELECT x FROM t1", [], |row| row.get::<_, i64>(0))
                .expect("row after custody refusal"),
            8
        );
        assert_eq!(
            domain_version(&conn, DOMAIN_V2.name).expect("ledger"),
            Some(2)
        );
    }

    #[test]
    fn maintenance_bridge_refuses_target_that_only_matches_migration_oracle() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        conn.execute_batch("CREATE TABLE t1 (x INTEGER)")
            .expect("historical unledgered v1");

        let err = bridge_unledgered_domain(&mut conn, &DOMAIN_V2_ALT_INITIALIZER, 2, &[1], None)
            .expect_err("ordinary target verifier must reject drift");
        assert!(matches!(
            err,
            SqliteStoreError::SchemaFingerprintMismatch { version: 2, .. }
        ));
        assert!(!ledger_table_exists(&conn).expect("ledger presence"));
        let columns = conn
            .prepare("PRAGMA table_info(t1)")
            .expect("prepare")
            .query_map([], |row| row.get::<_, String>(1))
            .expect("query")
            .collect::<Result<Vec<_>, _>>()
            .expect("columns");
        assert_eq!(
            columns,
            vec!["x"],
            "target-verifier refusal did not roll back"
        );
    }

    #[test]
    fn maintenance_bridge_refuses_catalog_outside_source_allowlist_across_data_only_gap() {
        fn no_op(_tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
            Ok(())
        }
        const DATA_ONLY_GAP: SchemaDomain = SchemaDomain {
            name: "data-only-gap-domain",
            migrations: &[
                Migration {
                    version: 1,
                    name: "base",
                    apply: create_t1,
                },
                Migration {
                    version: 2,
                    name: "data-only",
                    apply: no_op,
                },
                Migration {
                    version: 3,
                    name: "add-y",
                    apply: add_column_guarded,
                },
            ],
            initialize_current: initialize_v2,
            allowed_existing_versions: &[3],
            bridge_recoverable_versions: &[1],
            released_predecessors: &[],
            owned_objects: &[SchemaObject {
                kind: SchemaObjectKind::Table,
                name: "t1",
            }],
            retired_objects: &[],
        };

        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        conn.execute_batch("CREATE TABLE t1 (x INTEGER)")
            .expect("v1-or-v2 catalog");
        let err = bridge_unledgered_domain(&mut conn, &DATA_ONLY_GAP, 3, &[3], None)
            .expect_err("excluded historical prefixes must not be inferred");
        assert!(matches!(
            err,
            SqliteStoreError::UnledgeredSchemaNoMatch { .. }
        ));
        assert!(!ledger_table_exists(&conn).expect("ledger presence"));
        let columns = conn
            .prepare("PRAGMA table_info(t1)")
            .expect("prepare")
            .query_map([], |row| row.get::<_, String>(1))
            .expect("query")
            .collect::<Result<Vec<_>, _>>()
            .expect("columns");
        assert_eq!(columns, vec!["x"]);

        let err = bridge_unledgered_domain(&mut conn, &DATA_ONLY_GAP, 3, &[2, 1], None)
            .expect_err("unordered source authority must be refused");
        assert!(matches!(err, SqliteStoreError::InvalidMigrationList { .. }));
    }

    #[test]
    fn maintenance_bridge_leaves_fresh_domain_for_normal_initializer() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        let report =
            bridge_unledgered_domain(&mut conn, &DOMAIN_V2, 2, &[1], None).expect("fresh no-op");
        assert_eq!(
            report,
            MaintenanceBridgeReport {
                from_version: 0,
                to_version: 0,
                prepared: 0,
                refused: Vec::new(),
            }
        );
        assert!(!ledger_table_exists(&conn).expect("ledger presence"));
        assert!(
            find_owned_objects(&conn, &DOMAIN_V2)
                .expect("objects")
                .is_empty()
        );
    }

    #[test]
    fn maintenance_bridge_refuses_malformed_historical_shape_without_mutation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        conn.execute_batch("CREATE TABLE t1 (x INTEGER, candidate_only BLOB)")
            .expect("candidate schema");

        let err = bridge_unledgered_domain(&mut conn, &DOMAIN_V2, 2, &[1], None)
            .expect_err("refuse unauthenticated shape");
        assert!(matches!(
            err,
            SqliteStoreError::UnledgeredSchemaNoMatch {
                target_version: 2,
                ..
            }
        ));
        assert!(!ledger_table_exists(&conn).expect("ledger presence"));
        let columns = conn
            .prepare("PRAGMA table_info(t1)")
            .expect("prepare")
            .query_map([], |row| row.get::<_, String>(1))
            .expect("query")
            .collect::<Result<Vec<_>, _>>()
            .expect("columns");
        assert_eq!(columns, vec!["x", "candidate_only"]);
    }

    #[test]
    fn maintenance_bridge_fingerprint_preserves_sql_literal_whitespace() {
        fn create_exact(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
            tx.execute_batch("CREATE TABLE literal_t (x TEXT CHECK(x <> 'a  b'))")
        }
        const LITERAL_DOMAIN: SchemaDomain = SchemaDomain {
            name: "literal-fingerprint-domain",
            migrations: &[Migration {
                version: 1,
                name: "base",
                apply: create_exact,
            }],
            initialize_current: create_exact,
            allowed_existing_versions: &[1],
            bridge_recoverable_versions: &[1],
            released_predecessors: &[],
            owned_objects: &[SchemaObject {
                kind: SchemaObjectKind::Table,
                name: "literal_t",
            }],
            retired_objects: &[],
        };

        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        conn.execute_batch("CREATE TABLE literal_t (x TEXT CHECK(x <> 'a b'))")
            .expect("semantic mismatch");
        let err = bridge_unledgered_domain(&mut conn, &LITERAL_DOMAIN, 1, &[1], None)
            .expect_err("literal whitespace must remain fingerprint-significant");
        assert!(matches!(
            err,
            SqliteStoreError::UnledgeredSchemaNoMatch { .. }
        ));
        assert!(!ledger_table_exists(&conn).expect("ledger presence"));

        assert_eq!(
            normalize_schema_sql("CREATE  TABLE IF NOT EXISTS t (x CHECK(x <> 'IF NOT  EXISTS'))"),
            "CREATE TABLE t (x CHECK(x <> 'IF NOT  EXISTS'))"
        );
    }

    #[test]
    fn maintenance_bridge_rolls_back_prepare_failure() {
        fn mutate_then_fail(
            tx: &Transaction<'_>,
        ) -> Result<MaintenancePrepareReport, rusqlite::Error> {
            tx.execute("UPDATE t1 SET x = 99", [])?;
            tx.execute_batch("THIS IS NOT SQL")?;
            Ok(MaintenancePrepareReport::rewrote(1))
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        conn.execute_batch("CREATE TABLE t1 (x INTEGER); INSERT INTO t1 VALUES (7)")
            .expect("historical unledgered v1");

        let err = bridge_unledgered_domain(&mut conn, &DOMAIN_V2, 2, &[1], Some(mutate_then_fail))
            .expect_err("prepare must fail");
        assert!(matches!(
            err,
            SqliteStoreError::MigrationFailed { ref name, .. }
                if name == "maintenance-prepare"
        ));
        assert_eq!(
            conn.query_row("SELECT x FROM t1", [], |row| row.get::<_, i64>(0))
                .expect("original row"),
            7
        );
        assert!(!ledger_table_exists(&conn).expect("ledger presence"));
        let columns = conn
            .prepare("PRAGMA table_info(t1)")
            .expect("prepare")
            .query_map([], |row| row.get::<_, String>(1))
            .expect("query")
            .collect::<Result<Vec<_>, _>>()
            .expect("columns");
        assert_eq!(columns, vec!["x"]);
    }

    #[test]
    fn maintenance_bridge_reports_custody_loss_before_callback_error() {
        fn commits_then_fails(
            tx: &Transaction<'_>,
        ) -> Result<MaintenancePrepareReport, rusqlite::Error> {
            tx.execute_batch("UPDATE t1 SET x = 99; COMMIT; THIS IS NOT SQL")?;
            Ok(MaintenancePrepareReport::rewrote(1))
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        conn.execute_batch("CREATE TABLE t1 (x INTEGER); INSERT INTO t1 VALUES (7)")
            .expect("historical unledgered v1");
        let err =
            bridge_unledgered_domain(&mut conn, &DOMAIN_V2, 2, &[1], Some(commits_then_fails))
                .expect_err("custody must dominate callback error");
        assert!(matches!(
            err,
            SqliteStoreError::MigrationBrokeTransaction { ref name, .. }
                if name == "maintenance-prepare"
        ));
        assert_eq!(domain_version(&conn, DOMAIN_V2.name).expect("ledger"), None);
    }

    #[test]
    fn maintenance_bridge_refuses_undeclared_trigger_on_owned_table_before_prepare() {
        fn prepare_successor(
            tx: &Transaction<'_>,
        ) -> Result<MaintenancePrepareReport, rusqlite::Error> {
            let changed = tx.execute("UPDATE t1 SET x = 8 WHERE x = 7", [])?;
            Ok(MaintenancePrepareReport::rewrote(changed))
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        conn.execute_batch(
            "CREATE TABLE t1 (x INTEGER);
             INSERT INTO t1 VALUES (7);
             CREATE TRIGGER replace_prepared_successor
             AFTER UPDATE ON t1
             BEGIN
                 UPDATE t1 SET x = 99 WHERE rowid = NEW.rowid;
             END",
        )
        .expect("intercepting trigger");

        let err = bridge_unledgered_domain(&mut conn, &DOMAIN_V2, 2, &[1], Some(prepare_successor))
            .expect_err("undeclared trigger must be refused before prepare");
        assert!(matches!(
            err,
            SqliteStoreError::SchemaFingerprintMismatch { version: 1, .. }
        ));
        assert_eq!(
            conn.query_row("SELECT x FROM t1", [], |row| row.get::<_, i64>(0))
                .expect("original row"),
            7
        );
        assert!(!ledger_table_exists(&conn).expect("ledger presence"));
    }

    #[test]
    fn maintenance_bridge_refuses_undeclared_instead_of_trigger_on_owned_view_before_prepare() {
        fn create_owned_view(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
            tx.execute_batch(
                "CREATE TABLE view_base (x INTEGER);
                 CREATE VIEW owned_view AS SELECT x FROM view_base",
            )
        }
        fn prepare_view(tx: &Transaction<'_>) -> Result<MaintenancePrepareReport, rusqlite::Error> {
            let changed = tx.execute("UPDATE owned_view SET x = 8 WHERE x = 7", [])?;
            Ok(MaintenancePrepareReport::rewrote(changed))
        }
        const VIEW_DOMAIN: SchemaDomain = SchemaDomain {
            name: "view-bridge-domain",
            migrations: &[Migration {
                version: 1,
                name: "base",
                apply: create_owned_view,
            }],
            initialize_current: create_owned_view,
            allowed_existing_versions: &[1],
            bridge_recoverable_versions: &[1],
            released_predecessors: &[],
            owned_objects: &[
                SchemaObject {
                    kind: SchemaObjectKind::Table,
                    name: "view_base",
                },
                SchemaObject {
                    kind: SchemaObjectKind::View,
                    name: "owned_view",
                },
            ],
            retired_objects: &[],
        };

        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        conn.execute_batch(
            "CREATE TABLE view_base (x INTEGER);
             CREATE VIEW owned_view AS SELECT x FROM view_base;
             INSERT INTO view_base VALUES (7);
             CREATE TRIGGER replace_view_update
             INSTEAD OF UPDATE ON owned_view
             BEGIN
                 UPDATE view_base SET x = 99 WHERE x = OLD.x;
             END",
        )
        .expect("intercepting view trigger");

        let err = bridge_unledgered_domain(&mut conn, &VIEW_DOMAIN, 1, &[1], Some(prepare_view))
            .expect_err("undeclared view trigger must be refused before prepare");
        assert!(matches!(
            err,
            SqliteStoreError::SchemaFingerprintMismatch { version: 1, .. }
        ));
        assert_eq!(
            conn.query_row("SELECT x FROM view_base", [], |row| row.get::<_, i64>(0))
                .expect("original row"),
            7
        );
        assert!(!ledger_table_exists(&conn).expect("ledger presence"));
    }

    #[test]
    fn maintenance_bridge_refuses_ambiguous_prefix_without_mutation() {
        fn no_op(_tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
            Ok(())
        }
        const AMBIGUOUS: SchemaDomain = SchemaDomain {
            name: "ambiguous-bridge-domain",
            migrations: &[
                Migration {
                    version: 1,
                    name: "base",
                    apply: create_t1,
                },
                Migration {
                    version: 2,
                    name: "data-only",
                    apply: no_op,
                },
            ],
            initialize_current: create_t1,
            allowed_existing_versions: &[2],
            bridge_recoverable_versions: &[1],
            released_predecessors: &[],
            owned_objects: &[SchemaObject {
                kind: SchemaObjectKind::Table,
                name: "t1",
            }],
            retired_objects: &[],
        };

        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        conn.execute_batch("CREATE TABLE t1 (x INTEGER)")
            .expect("ambiguous schema");
        let err = bridge_unledgered_domain(&mut conn, &AMBIGUOUS, 2, &[1, 2], None)
            .expect_err("refuse ambiguity");
        assert!(matches!(
            err,
            SqliteStoreError::UnledgeredSchemaAmbiguous { ref matches, .. }
                if matches == &[1, 2]
        ));
        assert!(!ledger_table_exists(&conn).expect("ledger presence"));
    }

    #[test]
    fn maintenance_bridge_refuses_malformed_ledger_before_owned_schema_contact() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        conn.execute_batch(
            "CREATE TABLE t1 (x INTEGER);
             CREATE TABLE meerkat_schema (domain TEXT, version INTEGER)",
        )
        .expect("malformed ledger");
        let err = bridge_unledgered_domain(&mut conn, &DOMAIN_V2, 2, &[1], None)
            .expect_err("refuse malformed ledger");
        assert!(matches!(err, SqliteStoreError::LedgerMalformed { .. }));
        let columns = conn
            .prepare("PRAGMA table_info(t1)")
            .expect("prepare")
            .query_map([], |row| row.get::<_, String>(1))
            .expect("query")
            .collect::<Result<Vec<_>, _>>()
            .expect("columns");
        assert_eq!(columns, vec!["x"]);
    }

    #[test]
    fn maintenance_bridge_refuses_mixed_case_trigger_that_mutates_foreign_ledger_row() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        conn.execute_batch(
            "CREATE TABLE t1 (x INTEGER);
             CREATE TABLE meerkat_schema (
                 domain TEXT PRIMARY KEY,
                 version INTEGER NOT NULL
             );
             INSERT INTO meerkat_schema (domain, version) VALUES ('foreign-domain', 7);
             CREATE TRIGGER mutate_foreign_schema_row
             AFTER INSERT ON MEERKAT_SCHEMA
             BEGIN
                 UPDATE MEERKAT_SCHEMA
                 SET version = 999
                 WHERE domain = 'foreign-domain';
             END",
        )
        .expect("hostile ledger trigger");

        let err = bridge_unledgered_domain(&mut conn, &DOMAIN_V2, 2, &[1], None)
            .expect_err("mixed-case ledger trigger must be refused");
        assert!(matches!(err, SqliteStoreError::LedgerMalformed { .. }));
        let row_count = conn
            .query_row(
                "SELECT COUNT(*) FROM main.meerkat_schema WHERE domain = ?1",
                [DOMAIN_V2.name],
                |row| row.get::<_, i64>(0),
            )
            .expect("raw ledger count");
        assert_eq!(row_count, 0);
        let foreign_version = conn
            .query_row(
                "SELECT version FROM main.meerkat_schema WHERE domain = 'foreign-domain'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .expect("foreign ledger row");
        assert_eq!(foreign_version, 7);
        let columns = conn
            .prepare("PRAGMA table_info(t1)")
            .expect("prepare")
            .query_map([], |row| row.get::<_, String>(1))
            .expect("query")
            .collect::<Result<Vec<_>, _>>()
            .expect("columns");
        assert_eq!(
            columns,
            vec!["x"],
            "failed stamp did not roll back migration"
        );
    }

    #[test]
    fn fresh_domain_ignores_foreign_cotenant_objects() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        conn.execute_batch("CREATE TABLE foreign_table (value TEXT)")
            .expect("foreign ddl");
        let report = apply_domain_migrations(&mut conn, &DOMAIN_V2).expect("fresh domain");
        assert_eq!(
            report,
            LedgerReport {
                from_version: 0,
                to_version: 2
            }
        );
        conn.execute("INSERT INTO foreign_table VALUES ('kept')", [])
            .expect("foreign object survives");
    }

    #[test]
    fn future_version_is_refused_before_any_mutation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        apply_domain_migrations(&mut conn, &DOMAIN_V2).expect("stamp v2");
        // An older binary knows only v1.
        let err = apply_domain_migrations(&mut conn, &DOMAIN_V1).expect_err("refuse");
        match err {
            SqliteStoreError::SchemaFromTheFuture {
                domain,
                found,
                supported,
            } => {
                assert_eq!(domain, "test-domain");
                assert_eq!(found, 2);
                assert_eq!(supported, 1);
            }
            other => panic!("wrong error: {other}"),
        }
        // Nothing moved.
        assert_eq!(domain_version(&conn, "test-domain").expect("read"), Some(2));
    }

    #[test]
    fn foreign_domain_rows_are_untouched() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        apply_domain_migrations(&mut conn, &DOMAIN_V2).expect("mine");
        conn.execute(
            "INSERT INTO meerkat_schema (domain, version) VALUES ('foreign-domain', 7)",
            [],
        )
        .expect("foreign row");
        apply_domain_migrations(&mut conn, &DOMAIN_V2).expect("noop");
        let foreign: i64 = conn
            .query_row(
                "SELECT version FROM meerkat_schema WHERE domain = 'foreign-domain'",
                [],
                |r| r.get(0),
            )
            .expect("foreign row survives");
        assert_eq!(foreign, 7);
    }

    #[test]
    fn invalid_migration_list_is_refused_without_touching_the_file() {
        const BAD: SchemaDomain = SchemaDomain {
            name: "bad-domain",
            migrations: &[Migration {
                version: 3,
                name: "gap",
                apply: create_t1,
            }],
            initialize_current: create_t1,
            allowed_existing_versions: &[3],
            bridge_recoverable_versions: &[1],
            released_predecessors: &[],
            owned_objects: &[],
            retired_objects: &[],
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        let err = apply_domain_migrations(&mut conn, &BAD).expect_err("refuse");
        assert!(matches!(err, SqliteStoreError::InvalidMigrationList { .. }));
        assert!(!ledger_table_exists(&conn).expect("check"));
    }

    #[test]
    fn failed_migration_rolls_back_atomically() {
        fn fail(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
            tx.execute_batch("CREATE TABLE half_done (x INTEGER)")?;
            tx.execute_batch("THIS IS NOT SQL")
        }
        fn initialize_failing(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
            create_t1(tx)?;
            fail(tx)
        }
        const FAILING: SchemaDomain = SchemaDomain {
            name: "failing-domain",
            migrations: &[
                Migration {
                    version: 1,
                    name: "base",
                    apply: create_t1,
                },
                Migration {
                    version: 2,
                    name: "explodes",
                    apply: fail,
                },
            ],
            initialize_current: initialize_failing,
            allowed_existing_versions: &[1, 2],
            bridge_recoverable_versions: &[1],
            released_predecessors: &[SchemaPredecessor {
                version: 1,
                verify: verify_v1,
            }],
            owned_objects: &[
                SchemaObject {
                    kind: SchemaObjectKind::Table,
                    name: "t1",
                },
                SchemaObject {
                    kind: SchemaObjectKind::Table,
                    name: "half_done",
                },
            ],
            retired_objects: &[],
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        let err = apply_domain_migrations(&mut conn, &FAILING).expect_err("must fail");
        assert!(matches!(
            err,
            SqliteStoreError::MigrationFailed { version: 2, .. }
        ));
        // Atomic: neither the v1 table, the half-done table, nor a ledger row
        // survives.
        assert_eq!(domain_version(&conn, "failing-domain").expect("read"), None);
        let tables: Vec<String> = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type='table' AND name IN ('t1','half_done')",
            )
            .expect("prepare")
            .query_map([], |r| r.get(0))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows");
        assert!(tables.is_empty(), "rollback left tables behind: {tables:?}");
    }

    #[test]
    fn malformed_ledger_shape_is_refused_not_healed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        // A foreign table wearing the ledger's name.
        conn.execute_batch("CREATE TABLE meerkat_schema (x INTEGER)")
            .expect("foreign ddl");
        let err = domain_version(&conn, "test-domain").expect_err("refuse read");
        assert!(matches!(err, SqliteStoreError::LedgerMalformed { .. }));
        let err = apply_domain_migrations(&mut conn, &DOMAIN_V1).expect_err("refuse migrate");
        assert!(matches!(err, SqliteStoreError::LedgerMalformed { .. }));
        // Refused, not healed: the foreign table is untouched and unstamped.
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM meerkat_schema", [], |r| r.get(0))
            .expect("foreign table survives");
        assert_eq!(count, 0);
    }

    #[test]
    fn non_positive_versions_are_refused_not_healed() {
        for bad_version in [0i64, -3] {
            let dir = tempfile::tempdir().expect("tempdir");
            let mut conn = temp_conn(&dir);
            conn.execute_batch(
                "CREATE TABLE meerkat_schema (domain TEXT PRIMARY KEY, version INTEGER NOT NULL)",
            )
            .expect("ledger ddl");
            conn.execute(
                "INSERT INTO meerkat_schema (domain, version) VALUES ('test-domain', ?1)",
                [bad_version],
            )
            .expect("seed bad version");
            let err = domain_version(&conn, "test-domain").expect_err("refuse read");
            assert!(matches!(err, SqliteStoreError::LedgerMalformed { .. }));
            let err = apply_domain_migrations(&mut conn, &DOMAIN_V1).expect_err("refuse migrate");
            assert!(matches!(err, SqliteStoreError::LedgerMalformed { .. }));
            // The bad row must survive untouched for forensics.
            let stored: i64 = conn
                .query_row(
                    "SELECT version FROM meerkat_schema WHERE domain = 'test-domain'",
                    [],
                    |r| r.get(0),
                )
                .expect("row survives");
            assert_eq!(stored, bad_version);
        }
    }

    #[test]
    fn duplicate_domain_rows_are_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let conn = temp_conn(&dir);
        // No primary key: shape validation would already refuse this table;
        // the row-cardinality guard is exercised directly as defense in
        // depth.
        conn.execute_batch(
            "CREATE TABLE meerkat_schema (domain TEXT, version INTEGER NOT NULL);
             INSERT INTO meerkat_schema VALUES ('dup-domain', 1);
             INSERT INTO meerkat_schema VALUES ('dup-domain', 2);",
        )
        .expect("seed duplicates");
        let err = read_version(&conn, "dup-domain").expect_err("refuse duplicates");
        match err {
            SqliteStoreError::LedgerMalformed { detail } => {
                assert!(detail.contains("multiple ledger rows"), "{detail}");
            }
            other => panic!("wrong error: {other}"),
        }
    }

    #[test]
    fn expected_sql_is_reused_only_for_exact_text_and_never_learns_from_the_file() {
        let expected = build_current_catalog_fingerprint(&DOMAIN_V1).expect("oracle");
        let conn = Connection::open_in_memory().expect("memory");
        conn.execute_batch("CREATE TABLE t1 (x INTEGER)")
            .expect("exact");
        let original = expected.normalized.clone();
        assert!(original.contains_key("CREATE TABLE t1 (x INTEGER)"));
        assert_eq!(
            expected.observe(&conn, &DOMAIN_V1).unwrap(),
            expected.fingerprint
        );
        conn.execute_batch("DROP TABLE t1; CREATE TABLE t1 (x    INTEGER)")
            .expect("spaces");
        assert_eq!(
            expected.observe(&conn, &DOMAIN_V1).unwrap(),
            expected.fingerprint
        );
        conn.execute_batch("DROP TABLE t1; CREATE TABLE t1 (x    TEXT)")
            .expect("changed");
        assert_ne!(
            expected.observe(&conn, &DOMAIN_V1).unwrap(),
            expected.fingerprint
        );
        conn.execute_batch("DROP TABLE t1; CREATE VIEW t1 AS SELECT 1")
            .expect("kind");
        assert!(expected.observe(&conn, &DOMAIN_V1).is_err());
        assert_eq!(expected.normalized, original);
    }

    #[test]
    fn temp_shadowing_cannot_hijack_the_ledger() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        apply_domain_migrations(&mut conn, &DOMAIN_V1).expect("stamp v1");
        // A TEMP shadow claiming a future version: unqualified reads would
        // see 999 and refuse; the main-qualified ledger keeps reading truth.
        conn.execute_batch(
            "CREATE TEMP TABLE meerkat_schema (domain TEXT PRIMARY KEY, version INTEGER NOT NULL);
             INSERT INTO temp.meerkat_schema VALUES ('test-domain', 999);",
        )
        .expect("temp shadow");
        assert_eq!(domain_version(&conn, "test-domain").expect("read"), Some(1));
        let report = apply_domain_migrations(&mut conn, &DOMAIN_V1).expect("noop against main");
        assert!(!report.migrated());
    }

    #[test]
    fn migration_that_ends_the_transaction_is_refused_unstamped() {
        fn no_op(_tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
            Ok(())
        }
        fn verify_empty_predecessor(_conn: &Connection) -> Result<(), String> {
            Ok(())
        }
        fn commits_underneath(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
            tx.execute_batch("CREATE TABLE escaped_commit (x INTEGER); COMMIT")
        }
        fn rolls_back_underneath(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
            tx.execute_batch("ROLLBACK")
        }
        // The re-BEGIN variants leave autocommit false at the custody check:
        // only the savepoint detects that the runner's transaction is gone
        // and the ledger stamp would land in a foreign one.
        fn commits_then_begins(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
            tx.execute_batch("CREATE TABLE escaped_commit_begin (x INTEGER); COMMIT; BEGIN")
        }
        fn rolls_back_then_begins(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
            tx.execute_batch("ROLLBACK; BEGIN")
        }
        const COMMITS: SchemaDomain = SchemaDomain {
            name: "custody-commit",
            migrations: &[
                Migration {
                    version: 1,
                    name: "base",
                    apply: no_op,
                },
                Migration {
                    version: 2,
                    name: "commits-underneath",
                    apply: commits_underneath,
                },
            ],
            initialize_current: no_op,
            allowed_existing_versions: &[1, 2],
            bridge_recoverable_versions: &[1],
            released_predecessors: &[SchemaPredecessor {
                version: 1,
                verify: verify_empty_predecessor,
            }],
            owned_objects: &[],
            retired_objects: &[],
        };
        const ROLLS_BACK: SchemaDomain = SchemaDomain {
            name: "custody-rollback",
            migrations: &[
                Migration {
                    version: 1,
                    name: "base",
                    apply: no_op,
                },
                Migration {
                    version: 2,
                    name: "rolls-back-underneath",
                    apply: rolls_back_underneath,
                },
            ],
            initialize_current: no_op,
            allowed_existing_versions: &[1, 2],
            bridge_recoverable_versions: &[1],
            released_predecessors: &[SchemaPredecessor {
                version: 1,
                verify: verify_empty_predecessor,
            }],
            owned_objects: &[],
            retired_objects: &[],
        };
        const COMMITS_THEN_BEGINS: SchemaDomain = SchemaDomain {
            name: "custody-commit-begin",
            migrations: &[
                Migration {
                    version: 1,
                    name: "base",
                    apply: no_op,
                },
                Migration {
                    version: 2,
                    name: "commits-then-begins",
                    apply: commits_then_begins,
                },
            ],
            initialize_current: no_op,
            allowed_existing_versions: &[1, 2],
            bridge_recoverable_versions: &[1],
            released_predecessors: &[SchemaPredecessor {
                version: 1,
                verify: verify_empty_predecessor,
            }],
            owned_objects: &[],
            retired_objects: &[],
        };
        const ROLLS_BACK_THEN_BEGINS: SchemaDomain = SchemaDomain {
            name: "custody-rollback-begin",
            migrations: &[
                Migration {
                    version: 1,
                    name: "base",
                    apply: no_op,
                },
                Migration {
                    version: 2,
                    name: "rolls-back-then-begins",
                    apply: rolls_back_then_begins,
                },
            ],
            initialize_current: no_op,
            allowed_existing_versions: &[1, 2],
            bridge_recoverable_versions: &[1],
            released_predecessors: &[SchemaPredecessor {
                version: 1,
                verify: verify_empty_predecessor,
            }],
            owned_objects: &[],
            retired_objects: &[],
        };
        for (domain, expected_name) in [
            (&COMMITS, "commits-underneath"),
            (&ROLLS_BACK, "rolls-back-underneath"),
            (&COMMITS_THEN_BEGINS, "commits-then-begins"),
            (&ROLLS_BACK_THEN_BEGINS, "rolls-back-then-begins"),
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            let mut conn = temp_conn(&dir);
            conn.execute_batch(CREATE_LEDGER_SQL).expect("ledger");
            conn.execute(
                "INSERT INTO main.meerkat_schema (domain, version) VALUES (?1, 1)",
                [domain.name],
            )
            .expect("released predecessor");
            let err = apply_domain_migrations(&mut conn, domain).expect_err("custody violation");
            match err {
                SqliteStoreError::MigrationBrokeTransaction {
                    domain: err_domain,
                    version,
                    name,
                } => {
                    assert_eq!(err_domain, domain.name);
                    assert_eq!(version, 2);
                    assert_eq!(name, expected_name);
                }
                other => panic!("wrong error: {other}"),
            }
            // The new stamp never landed: custody broke before the ledger
            // update, so the authenticated predecessor remains authoritative.
            assert_eq!(domain_version(&conn, domain.name).expect("read"), Some(1));
        }
    }

    #[test]
    fn initializer_that_ends_the_transaction_is_refused_unstamped() {
        fn commits_underneath(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
            tx.execute_batch("CREATE TABLE escaped_initializer (x INTEGER); COMMIT")
        }
        const COMMITS: SchemaDomain = SchemaDomain {
            name: "initializer-custody-commit",
            migrations: &[Migration {
                version: 1,
                name: "base",
                apply: commits_underneath,
            }],
            initialize_current: commits_underneath,
            allowed_existing_versions: &[1],
            bridge_recoverable_versions: &[1],
            released_predecessors: &[],
            owned_objects: &[SchemaObject {
                kind: SchemaObjectKind::Table,
                name: "escaped_initializer",
            }],
            retired_objects: &[],
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        let err = apply_domain_migrations(&mut conn, &COMMITS).expect_err("custody violation");
        match err {
            SqliteStoreError::MigrationBrokeTransaction {
                domain,
                version,
                name,
            } => {
                assert_eq!(domain, COMMITS.name);
                assert_eq!(version, 1);
                assert_eq!(name, "initialize-current");
            }
            other => panic!("wrong error: {other}"),
        }
        assert_eq!(domain_version(&conn, COMMITS.name).expect("read"), None);
    }

    #[test]
    fn initializer_using_its_own_savepoints_keeps_custody() {
        // A body may nest its own savepoints; custody only trips when the
        // runner's enclosing transaction (and with it the custody savepoint)
        // is gone.
        fn nests_savepoints(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
            tx.execute_batch(
                "SAVEPOINT body_sp;
                 CREATE TABLE sp_t (x INTEGER);
                 RELEASE SAVEPOINT body_sp",
            )
        }
        const NESTED: SchemaDomain = SchemaDomain {
            name: "custody-nested-savepoint",
            migrations: &[Migration {
                version: 1,
                name: "nests-savepoints",
                apply: nests_savepoints,
            }],
            initialize_current: nests_savepoints,
            allowed_existing_versions: &[1],
            bridge_recoverable_versions: &[1],
            released_predecessors: &[],
            owned_objects: &[SchemaObject {
                kind: SchemaObjectKind::Table,
                name: "sp_t",
            }],
            retired_objects: &[],
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        let report = apply_domain_migrations(&mut conn, &NESTED).expect("apply");
        assert_eq!(report.to_version, 1);
        assert_eq!(domain_version(&conn, NESTED.name).expect("read"), Some(1));
    }

    #[test]
    fn schema_preflight_passes_fresh_and_current_refuses_future() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = temp_conn(&dir);
        preflight_schema_eligibility(&conn, &DOMAIN_V1).expect("no ledger yet");
        apply_domain_migrations(&mut conn, &DOMAIN_V2).expect("stamp v2");
        preflight_schema_eligibility(&conn, &DOMAIN_V2).expect("current");
        let err =
            preflight_schema_eligibility(&conn, &DOMAIN_V1).expect_err("future for old binary");
        assert!(matches!(
            err,
            SqliteStoreError::SchemaFromTheFuture {
                found: 2,
                supported: 1,
                ..
            }
        ));
    }

    #[test]
    fn current_schema_verification_does_not_take_the_wal_writer() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("db.sqlite3");
        let mut writer = open(&path, ConnectionProfile::PRIMARY).expect("writer");
        apply_domain_migrations(&mut writer, &DOMAIN_V2).expect("initialize");
        let mut reader = open(&path, ConnectionProfile::PRIMARY).expect("reader");
        // Zero is deliberate only in this test: any attempted writer
        // reservation reports its precise SQLite code instead of waiting.
        reader
            .busy_timeout(std::time::Duration::ZERO)
            .expect("busy policy");
        let tx = writer
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .expect("reserve unrelated writer");
        let report = apply_domain_migrations(&mut reader, &DOMAIN_V2)
            .expect("current schema verification must be a read-only snapshot");
        assert!(!report.migrated());
        assert!(reader.is_autocommit());
        drop(tx);
    }

    #[test]
    fn concurrent_opens_race_safely() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("db.sqlite3");
        let mut handles = Vec::new();
        for _ in 0..8 {
            let path = path.clone();
            handles.push(std::thread::spawn(move || {
                let mut conn = open(&path, ConnectionProfile::PRIMARY).expect("open");
                apply_domain_migrations(&mut conn, &DOMAIN_V2).expect("apply")
            }));
        }
        let mut migrated = 0;
        for handle in handles {
            let report = handle.join().expect("thread");
            assert_eq!(report.to_version, 2);
            if report.migrated() {
                migrated += 1;
            }
        }
        assert_eq!(migrated, 1, "only the winning writer may initialize");
        let conn = open(&path, ConnectionProfile::ReadOnly).expect("reopen");
        assert_eq!(domain_version(&conn, "test-domain").expect("read"), Some(2));
    }

    #[test]
    fn concurrent_predecessor_upgrade_rechecks_after_read_snapshot() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("db.sqlite3");
        let mut conn = open(&path, ConnectionProfile::PRIMARY).expect("seed");
        apply_domain_migrations(&mut conn, &DOMAIN_V1).expect("version 1");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let handles = (0..8)
            .map(|_| {
                let path = path.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let mut conn = open(&path, ConnectionProfile::PRIMARY).expect("open");
                    barrier.wait();
                    apply_domain_migrations(&mut conn, &DOMAIN_V2).expect("upgrade")
                })
            })
            .collect::<Vec<_>>();
        let reports = handles
            .into_iter()
            .map(|thread| thread.join().expect("thread"))
            .collect::<Vec<_>>();
        assert_eq!(reports.iter().filter(|report| report.migrated()).count(), 1);
        assert!(reports.iter().all(|report| report.to_version == 2));
        preflight_schema_eligibility(&conn, &DOMAIN_V2).expect("verified upgraded catalog");
    }

    /// A schema preflight judges the ledger and the catalog from one
    /// snapshot, so a domain another connection creates meanwhile is seen
    /// whole (its row and its objects) or not at all. The probe commits that
    /// create between the preflight's ledger read and the reads after it.
    mod preflight_snapshot {
        use std::cell::{Cell, RefCell};
        use std::path::Path;
        use std::rc::Rc;
        use std::sync::mpsc;
        use std::thread::JoinHandle;
        use std::time::Duration;

        use super::*;
        use crate::profile::{OpenOptions, open_with};

        /// A co-tenant domain. Stamping it creates the ledger table, as a
        /// runtime store's own domain does before its lazily created
        /// delivery domain.
        const FOREIGN_DOMAIN: SchemaDomain = SchemaDomain {
            name: "foreign-domain",
            migrations: &[Migration {
                version: 1,
                name: "base",
                apply: create_foreign,
            }],
            initialize_current: create_foreign,
            allowed_existing_versions: &[1],
            bridge_recoverable_versions: &[],
            released_predecessors: &[],
            owned_objects: &[SchemaObject {
                kind: SchemaObjectKind::Table,
                name: "foreign_t",
            }],
            retired_objects: &[],
        };

        fn create_foreign(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
            tx.execute_batch("CREATE TABLE IF NOT EXISTS foreign_t (x INTEGER)")
        }

        type PendingWriter = (JoinHandle<Result<LedgerReport, SqliteStoreError>>, bool);

        fn open_preflighted(
            path: &Path,
            profile: ConnectionProfile,
        ) -> Result<Connection, SqliteStoreError> {
            open_with(
                path,
                profile,
                OpenOptions {
                    schema_preflight: &[&DOMAIN_V1],
                    ..OpenOptions::default()
                },
            )
        }

        /// Arm the probe to create `DOMAIN_V1` through a second connection
        /// and commit it before the probe returns. Answers whether it ran.
        fn arm_concurrent_create(path: &Path) -> Rc<Cell<bool>> {
            let ran = Rc::new(Cell::new(false));
            let seen = Rc::clone(&ran);
            let path = path.to_path_buf();
            arm_preflight_probe_for_test(move || {
                let mut writer =
                    open(&path, ConnectionProfile::PRIMARY).expect("concurrent writer");
                let report = apply_domain_migrations(&mut writer, &DOMAIN_V1)
                    .expect("the concurrent create commits");
                assert!(
                    report.migrated(),
                    "the concurrent writer creates the domain"
                );
                seen.set(true);
            });
            ran
        }

        #[test]
        fn a_domain_created_between_the_ledger_and_catalog_reads_is_not_half_seen() {
            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join("db.sqlite3");
            let mut seed = open(&path, ConnectionProfile::PRIMARY).expect("WAL file");
            apply_domain_migrations(&mut seed, &FOREIGN_DOMAIN).expect("co-tenant stamped");
            drop(seed);
            let ran = arm_concurrent_create(&path);

            let conn = open_preflighted(&path, ConnectionProfile::Primary { create: false })
                .expect("the preflight sees the concurrent domain whole or not at all");

            assert!(ran.get(), "the probe committed inside the preflight");
            assert_eq!(
                domain_version(&conn, DOMAIN_V1.name).expect("ledger"),
                Some(1),
                "the concurrent create is visible once the preflight's snapshot ends"
            );
        }

        #[test]
        fn a_domain_created_before_any_ledger_table_exists_is_not_half_seen() {
            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join("db.sqlite3");
            drop(open(&path, ConnectionProfile::PRIMARY).expect("empty WAL file"));
            let ran = arm_concurrent_create(&path);

            let conn = open_preflighted(&path, ConnectionProfile::Primary { create: false })
                .expect("the preflight sees the concurrent domain whole or not at all");

            assert!(ran.get(), "the probe committed inside the preflight");
            assert_eq!(
                domain_version(&conn, DOMAIN_V1.name).expect("ledger"),
                Some(1),
                "the concurrent create is visible once the preflight's snapshot ends"
            );
        }

        #[test]
        fn a_rollback_journal_preflight_holds_a_concurrent_commit_until_it_ends() {
            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join("db.sqlite3");
            let mut seed = Connection::open(&path).expect("rollback-journal file");
            apply_domain_migrations(&mut seed, &FOREIGN_DOMAIN).expect("co-tenant stamped");
            let mode: String = seed
                .query_row("PRAGMA journal_mode", [], |row| row.get(0))
                .expect("journal mode");
            assert_eq!(mode, "delete");
            drop(seed);
            let pending: Rc<RefCell<Option<PendingWriter>>> = Rc::default();
            let slot = Rc::clone(&pending);
            let writer_path = path.clone();
            arm_preflight_probe_for_test(move || {
                let (done, finished) = mpsc::channel();
                // Not joined here: while the preflight holds its SHARED lock
                // the writer's commit waits, and joining would deadlock.
                let writer = std::thread::spawn(move || {
                    let mut writer = Connection::open(&writer_path)?;
                    writer.busy_timeout(Duration::from_secs(30))?;
                    let report = apply_domain_migrations(&mut writer, &DOMAIN_V1);
                    let _ = done.send(());
                    report
                });
                let committed_inside = finished.recv_timeout(Duration::from_millis(1500)).is_ok();
                *slot.borrow_mut() = Some((writer, committed_inside));
            });

            let conn = open_preflighted(&path, ConnectionProfile::ReadOnly)
                .expect("the preflight sees the concurrent domain whole or not at all");

            let (writer, committed_inside) = pending
                .borrow_mut()
                .take()
                .expect("the probe ran inside the preflight");
            assert!(
                !committed_inside,
                "the writer committed while the preflight was between its reads"
            );
            let report = writer
                .join()
                .expect("writer thread")
                .expect("the writer commits once the preflight has ended");
            assert!(report.migrated());
            drop(conn);
            let reader = Connection::open(&path).expect("reopen");
            assert_eq!(
                domain_version(&reader, DOMAIN_V1.name).expect("ledger"),
                Some(1)
            );
        }

        /// The online writer's check reads the ledger version and the catalog
        /// it compares in one snapshot: an upgrade that a newer binary
        /// commits between those reads is never judged as a damaged current
        /// schema.
        #[test]
        fn an_online_check_never_judges_a_version_against_a_later_catalog() {
            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join("db.sqlite3");
            let mut seed = open(&path, ConnectionProfile::PRIMARY).expect("WAL file");
            apply_domain_migrations(&mut seed, &DOMAIN_V1).expect("current domain");
            drop(seed);
            // An ordinary open prepares the expected catalog that the online
            // check compares against.
            drop(
                open_preflighted(&path, ConnectionProfile::Primary { create: false })
                    .expect("ordinary open"),
            );
            let ran = Rc::new(Cell::new(false));
            let seen = Rc::clone(&ran);
            let upgrade_path = path.clone();
            arm_preflight_probe_for_test(move || {
                let mut writer =
                    open(&upgrade_path, ConnectionProfile::PRIMARY).expect("concurrent writer");
                let report = apply_domain_migrations(&mut writer, &DOMAIN_V2)
                    .expect("a newer binary upgrades the domain");
                assert!(report.migrated(), "the concurrent writer upgrades");
                seen.set(true);
            });

            let conn = open_preflighted(&path, ConnectionProfile::OnlineExistingWriter)
                .expect("the online check sees one version with its own catalog");

            assert!(ran.get(), "the probe committed inside the online check");
            assert_eq!(
                domain_version(&conn, DOMAIN_V1.name).expect("ledger"),
                Some(2),
                "the upgrade is visible once the check's snapshot ends"
            );
        }

        #[test]
        fn a_preflight_inside_a_callers_transaction_reads_that_transaction() {
            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join("db.sqlite3");
            let mut conn = open(&path, ConnectionProfile::PRIMARY).expect("open");
            apply_domain_migrations(&mut conn, &DOMAIN_V1).expect("current domain");
            let tx = conn.transaction().expect("the caller's transaction");

            assert_eq!(
                preflight_domain_version(&tx, &DOMAIN_V1).expect("checked in that transaction"),
                Some(1)
            );
            preflight_schema_eligibility(&tx, &DOMAIN_V1).expect("checked again in it");
            assert!(
                !tx.is_autocommit(),
                "the caller's transaction is still open"
            );
            tx.commit().expect("the caller ends its own transaction");
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod lazy_step_tests {
    use super::*;
    use crate::profile::{ConnectionProfile, OpenOptions, open, open_with, open_with_lazy_steps};

    fn create_rows(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
        tx.execute_batch("CREATE TABLE IF NOT EXISTS lazy_rows (x INTEGER)")
    }

    fn add_column(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
        let has_column = tx
            .prepare("PRAGMA table_info(lazy_rows)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?
            .iter()
            .any(|name| name == "y");
        if !has_column {
            tx.execute_batch("ALTER TABLE lazy_rows ADD COLUMN y TEXT")?;
        }
        Ok(())
    }

    fn initialize(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
        create_rows(tx)?;
        add_column(tx)
    }

    const OBJECTS: &[SchemaObject] = &[SchemaObject {
        kind: SchemaObjectKind::Table,
        name: "lazy_rows",
    }];

    fn verify_v1(conn: &Connection) -> Result<(), String> {
        verify_released_schema_fingerprint(conn, &DOMAIN, OBJECTS, create_rows)
    }

    /// A domain whose head is version 2.
    const DOMAIN: SchemaDomain = SchemaDomain {
        name: "lazy-test-domain",
        migrations: &[
            Migration {
                version: 1,
                name: "base",
                apply: create_rows,
            },
            Migration {
                version: 2,
                name: "add-y",
                apply: add_column,
            },
        ],
        initialize_current: initialize,
        allowed_existing_versions: &[1, 2],
        bridge_recoverable_versions: &[],
        released_predecessors: &[SchemaPredecessor {
            version: 1,
            verify: verify_v1,
        }],
        owned_objects: OBJECTS,
        retired_objects: &[],
    };

    /// The first lazy step writes one row, so a row tells how often it ran.
    fn mark(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
        tx.execute("INSERT INTO lazy_rows (x) VALUES (3)", [])
            .map(|_| ())
    }

    fn nothing(_tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
        Ok(())
    }

    /// Two lazy steps above the head: versions 3 and 4.
    const LAZY: LazySchemaSteps = LazySchemaSteps {
        domain: &DOMAIN,
        steps: &[
            Migration {
                version: 3,
                name: "mark",
                apply: mark,
            },
            Migration {
                version: 4,
                name: "boundary",
                apply: nothing,
            },
        ],
    };

    fn db(dir: &tempfile::TempDir) -> std::path::PathBuf {
        dir.path().join("db.sqlite3")
    }

    fn primary(dir: &tempfile::TempDir) -> Connection {
        open(&db(dir), ConnectionProfile::PRIMARY).expect("open")
    }

    fn version(conn: &Connection) -> Option<i64> {
        domain_version(conn, DOMAIN.name).expect("the ledger's version")
    }

    fn marks(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM lazy_rows WHERE x = 3", [], |row| {
            row.get(0)
        })
        .expect("the rows the first lazy step wrote")
    }

    fn moved(report: LedgerReport) -> (i64, i64) {
        (report.from_version, report.to_version)
    }

    fn assert_from_the_future<T: std::fmt::Debug>(
        result: Result<T, SqliteStoreError>,
        found_expected: i64,
        supported_expected: i64,
    ) {
        match result {
            Err(SqliteStoreError::SchemaFromTheFuture {
                domain,
                found,
                supported,
            }) => assert_eq!(
                (domain.as_str(), found, supported),
                (DOMAIN.name, found_expected, supported_expected)
            ),
            other => panic!("expected the refusal of a schema from the future: {other:?}"),
        }
    }

    fn stamp(conn: &Connection, version: i64) {
        let changed = conn
            .execute(
                "UPDATE main.meerkat_schema SET version = ?2 WHERE domain = ?1",
                rusqlite::params![DOMAIN.name, version],
            )
            .expect("the ledger row");
        assert_eq!(changed, 1);
    }

    /// A fresh file is built at the domain's head: no lazy step runs, and a
    /// binary that knows the domain without its steps takes the file as
    /// its current schema.
    #[test]
    fn a_fresh_file_of_a_domain_with_lazy_steps_is_built_at_the_domains_head() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = primary(&dir);
        assert_eq!(
            preflight_lazy_domain_version(&conn, &LAZY).expect("a fresh domain is eligible"),
            None
        );
        let report = apply_lazy_domain_migrations(&mut conn, &LAZY).expect("the open");
        assert_eq!(moved(report), (0, 2));
        assert_eq!(version(&conn), Some(2));
        assert_eq!(marks(&conn), 0);
        assert_eq!(
            preflight_lazy_domain_version(&conn, &LAZY).expect("the head is eligible"),
            Some(2)
        );
        let plain = apply_domain_migrations(&mut conn, &DOMAIN)
            .expect("a binary without the steps opens a store that took none");
        assert_eq!(moved(plain), (2, 2));
        assert_eq!(
            preflight_domain_version(&conn, &DOMAIN).expect("eligible without the steps"),
            Some(2)
        );
    }

    /// A released predecessor is moved to the head by the open, as without
    /// lazy steps, and no further.
    #[test]
    fn an_open_moves_a_predecessor_to_the_head_and_takes_no_lazy_step() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = primary(&dir);
        const AT_ONE: SchemaDomain = SchemaDomain {
            name: "lazy-test-domain",
            migrations: &[Migration {
                version: 1,
                name: "base",
                apply: create_rows,
            }],
            initialize_current: create_rows,
            allowed_existing_versions: &[1],
            bridge_recoverable_versions: &[],
            released_predecessors: &[],
            owned_objects: OBJECTS,
            retired_objects: &[],
        };
        apply_domain_migrations(&mut conn, &AT_ONE).expect("a store at version 1");
        assert_eq!(version(&conn), Some(1));
        let report = apply_lazy_domain_migrations(&mut conn, &LAZY).expect("the open");
        assert_eq!(moved(report), (1, 2));
        assert_eq!(version(&conn), Some(2));
        assert_eq!(marks(&conn), 0);
    }

    /// A lazy step runs when it is asked for, once: an open after it leaves
    /// the store where it stands, a second raise to the same version runs
    /// nothing, and the next step is taken from there.
    #[test]
    fn a_lazy_step_runs_once_and_only_when_it_is_asked_for() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = primary(&dir);
        apply_lazy_domain_migrations(&mut conn, &LAZY).expect("the open");
        let again = apply_lazy_domain_migrations(&mut conn, &LAZY).expect("a second open");
        assert_eq!(moved(again), (2, 2));
        assert_eq!(marks(&conn), 0);

        let raised = raise_lazy_domain(&mut conn, &LAZY, 3).expect("the first lazy step");
        assert_eq!(moved(raised), (2, 3));
        assert_eq!(version(&conn), Some(3));
        assert_eq!(marks(&conn), 1);

        let repeated = raise_lazy_domain(&mut conn, &LAZY, 3).expect("the same raise again");
        assert_eq!(moved(repeated), (3, 3));
        assert_eq!(marks(&conn), 1, "the step ran a second time");

        let opened = apply_lazy_domain_migrations(&mut conn, &LAZY).expect("an open after it");
        assert_eq!(moved(opened), (3, 3));
        assert_eq!(
            preflight_lazy_domain_version(&conn, &LAZY).expect("a raised store is eligible"),
            Some(3)
        );

        let last = raise_lazy_domain(&mut conn, &LAZY, 4).expect("the second lazy step");
        assert_eq!(moved(last), (3, 4));
        assert_eq!(version(&conn), Some(4));
        assert_eq!(marks(&conn), 1);
        let below =
            raise_lazy_domain(&mut conn, &LAZY, 3).expect("a raise to a step already taken");
        assert_eq!(moved(below), (4, 4));
    }

    /// Both steps are taken by one raise to the last of them.
    #[test]
    fn a_raise_takes_every_step_up_to_its_target() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = primary(&dir);
        apply_lazy_domain_migrations(&mut conn, &LAZY).expect("the open");
        let raised = raise_lazy_domain(&mut conn, &LAZY, 4).expect("both steps");
        assert_eq!(moved(raised), (2, 4));
        assert_eq!(marks(&conn), 1);
    }

    /// A binary that knows the domain without the step refuses the raised
    /// store as from the future through every entry it has: the preflight,
    /// the migration and the open's own preflight. Nothing of the store
    /// changes.
    #[test]
    fn a_binary_without_the_step_refuses_a_raised_store_as_from_the_future() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = primary(&dir);
        apply_lazy_domain_migrations(&mut conn, &LAZY).expect("the open");
        raise_lazy_domain(&mut conn, &LAZY, 3).expect("the first lazy step");

        assert_from_the_future(preflight_domain_version(&conn, &DOMAIN), 3, 2);
        assert_from_the_future(apply_domain_migrations(&mut conn, &DOMAIN), 3, 2);
        assert_from_the_future(
            open_with(
                &db(&dir),
                ConnectionProfile::PRIMARY,
                OpenOptions {
                    schema_preflight: &[&DOMAIN],
                    ..OpenOptions::default()
                },
            ),
            3,
            2,
        );
        assert_eq!(version(&conn), Some(3));
        assert_eq!(marks(&conn), 1);
    }

    /// A version above the last lazy step is from the future for every
    /// entry that knows the steps, and none of them changes the store.
    #[test]
    fn a_version_above_the_last_lazy_step_is_refused_as_from_the_future() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = primary(&dir);
        apply_lazy_domain_migrations(&mut conn, &LAZY).expect("the open");
        stamp(&conn, 5);

        assert_from_the_future(preflight_lazy_domain_version(&conn, &LAZY), 5, 4);
        assert_from_the_future(apply_lazy_domain_migrations(&mut conn, &LAZY), 5, 4);
        assert_from_the_future(raise_lazy_domain(&mut conn, &LAZY, 3), 5, 4);
        assert_from_the_future(
            open_with_lazy_steps(
                &db(&dir),
                ConnectionProfile::PRIMARY,
                OpenOptions::default(),
                &[&LAZY],
            ),
            5,
            4,
        );
        assert_eq!(version(&conn), Some(5));
        assert_eq!(marks(&conn), 0);
    }

    /// A lazy step is taken from the domain's head: a domain with no row
    /// and a store below the head are refused, typed, and nothing is
    /// written, not even the ledger table. A target outside the steps is
    /// refused before the store is read.
    #[test]
    fn a_raise_is_refused_where_the_domain_is_not_at_its_head() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = primary(&dir);
        match raise_lazy_domain(&mut conn, &LAZY, 3) {
            Err(SqliteStoreError::UnsupportedSchemaPredecessor {
                found,
                supported,
                allowed,
                ..
            }) => assert_eq!((found, supported, allowed), (0, 4, vec![2, 3, 4])),
            other => panic!("a domain with no row must be opened first: {other:?}"),
        }
        assert!(!ledger_table_exists(&conn).expect("the catalog"));

        {
            let tx = conn.transaction().expect("transaction");
            create_rows(&tx).expect("the version 1 schema");
            tx.execute_batch(CREATE_LEDGER_SQL).expect("the ledger");
            tx.execute(
                "INSERT INTO main.meerkat_schema (domain, version) VALUES (?1, 1)",
                [DOMAIN.name],
            )
            .expect("the ledger row");
            tx.commit().expect("commit");
        }
        match raise_lazy_domain(&mut conn, &LAZY, 3) {
            Err(SqliteStoreError::UnsupportedSchemaPredecessor { found, .. }) => {
                assert_eq!(found, 1);
            }
            other => panic!("a store below the head must be opened first: {other:?}"),
        }
        assert_eq!(version(&conn), Some(1));

        for target in [2, 5] {
            assert!(
                matches!(
                    raise_lazy_domain(&mut conn, &LAZY, target),
                    Err(SqliteStoreError::InvalidMigrationList { .. })
                ),
                "target {target} is not a lazy step"
            );
        }
    }

    /// A lazy step may not change the catalog: one that does is refused and
    /// rolled back, the version with it.
    #[test]
    fn a_lazy_step_that_changes_the_catalog_is_refused_and_rolled_back() {
        fn adds_a_column(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
            tx.execute_batch("ALTER TABLE lazy_rows ADD COLUMN w TEXT")
        }
        const CHANGES_THE_CATALOG: LazySchemaSteps = LazySchemaSteps {
            domain: &DOMAIN,
            steps: &[Migration {
                version: 3,
                name: "adds-a-column",
                apply: adds_a_column,
            }],
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = primary(&dir);
        apply_lazy_domain_migrations(&mut conn, &CHANGES_THE_CATALOG).expect("the open");
        let error = raise_lazy_domain(&mut conn, &CHANGES_THE_CATALOG, 3)
            .expect_err("a step that changes the catalog");
        assert!(
            matches!(
                error,
                SqliteStoreError::SchemaFingerprintMismatch { version: 3, .. }
            ),
            "{error:?}"
        );
        assert_eq!(version(&conn), Some(2));
        let columns = conn
            .prepare("PRAGMA table_info(lazy_rows)")
            .expect("the table")
            .query_map([], |row| row.get::<_, String>(1))
            .expect("its columns")
            .collect::<Result<Vec<_>, _>>()
            .expect("the column names");
        assert_eq!(columns, ["x", "y"]);
    }

    /// A lazy step that ends the runner's transaction is refused, as a
    /// migration is, and the ledger is not stamped.
    #[test]
    fn a_lazy_step_that_ends_the_transaction_is_refused() {
        fn commits(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
            tx.execute_batch("COMMIT")
        }
        const ENDS_THE_TRANSACTION: LazySchemaSteps = LazySchemaSteps {
            domain: &DOMAIN,
            steps: &[Migration {
                version: 3,
                name: "commits",
                apply: commits,
            }],
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = primary(&dir);
        apply_lazy_domain_migrations(&mut conn, &ENDS_THE_TRANSACTION).expect("the open");
        let error = raise_lazy_domain(&mut conn, &ENDS_THE_TRANSACTION, 3)
            .expect_err("a step that ends the transaction");
        assert!(
            matches!(
                error,
                SqliteStoreError::MigrationBrokeTransaction { version: 3, .. }
            ),
            "{error:?}"
        );
        assert_eq!(version(&conn), Some(2));
    }

    /// Lazy steps continue the domain's versions: a list that does not is
    /// refused by every entry before the store is read.
    #[test]
    fn lazy_steps_must_continue_the_domains_versions() {
        const SKIPS_A_VERSION: LazySchemaSteps = LazySchemaSteps {
            domain: &DOMAIN,
            steps: &[Migration {
                version: 4,
                name: "skips",
                apply: nothing,
            }],
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = primary(&dir);
        assert!(matches!(
            preflight_lazy_domain_version(&conn, &SKIPS_A_VERSION),
            Err(SqliteStoreError::InvalidMigrationList { .. })
        ));
        assert!(matches!(
            apply_lazy_domain_migrations(&mut conn, &SKIPS_A_VERSION),
            Err(SqliteStoreError::InvalidMigrationList { .. })
        ));
        assert!(matches!(
            raise_lazy_domain(&mut conn, &SKIPS_A_VERSION, 4),
            Err(SqliteStoreError::InvalidMigrationList { .. })
        ));
        assert!(!ledger_table_exists(&conn).expect("the catalog"));
    }

    /// The open that knows the steps takes a raised store, refuses a store
    /// above the last step before any mutating pragma (the journal mode of
    /// the refused file is what it was), and refuses the online existing
    /// writer profile, which takes no lazy steps.
    #[test]
    fn the_open_with_lazy_steps_takes_a_raised_store_and_refuses_one_above_the_last_step() {
        let dir = tempfile::tempdir().expect("tempdir");
        {
            let mut conn = primary(&dir);
            apply_lazy_domain_migrations(&mut conn, &LAZY).expect("the open");
            raise_lazy_domain(&mut conn, &LAZY, 3).expect("the first lazy step");
        }
        let conn = open_with_lazy_steps(
            &db(&dir),
            ConnectionProfile::PRIMARY,
            OpenOptions::default(),
            &[&LAZY],
        )
        .expect("a raised store opens");
        assert_eq!(version(&conn), Some(3));
        drop(conn);
        match open_with_lazy_steps(
            &db(&dir),
            ConnectionProfile::OnlineExistingWriter,
            OpenOptions {
                busy_timeout: Some(std::time::Duration::ZERO),
                ..OpenOptions::default()
            },
            &[&LAZY],
        ) {
            Err(SqliteStoreError::Io(error)) => {
                assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
            }
            other => panic!("the online existing writer takes no lazy steps: {other:?}"),
        }

        let future = dir.path().join("future.sqlite3");
        {
            let raw = rusqlite::Connection::open(&future).expect("a file in rollback-journal mode");
            raw.execute_batch(CREATE_LEDGER_SQL).expect("the ledger");
            raw.execute(
                "INSERT INTO main.meerkat_schema (domain, version) VALUES (?1, 9)",
                [DOMAIN.name],
            )
            .expect("a version above the last step");
        }
        assert_from_the_future(
            open_with_lazy_steps(
                &future,
                ConnectionProfile::PRIMARY,
                OpenOptions::default(),
                &[&LAZY],
            ),
            9,
            4,
        );
        let raw = rusqlite::Connection::open(&future).expect("the refused file");
        let mode: String = raw
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .expect("its journal mode");
        assert_eq!(
            mode, "delete",
            "the refused open converted the journal mode"
        );
    }

    /// A raise inside a transaction its caller holds belongs to that
    /// transaction. Until the caller commits, no other connection sees the
    /// step. A caller that rolls back leaves the store at its head with
    /// nothing of the step, and a binary without the steps still opens it.
    /// A caller that commits commits the step and its own write together.
    #[test]
    fn a_raise_inside_a_callers_transaction_commits_and_rolls_back_with_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = primary(&dir);
        apply_lazy_domain_migrations(&mut conn, &LAZY).expect("the open");
        let outside = open(&db(&dir), ConnectionProfile::ReadOnly).expect("a second connection");

        {
            let tx = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .expect("the caller's transaction");
            let raised = raise_lazy_domain_in(&tx, &LAZY, 3).expect("the step in the transaction");
            assert_eq!(moved(raised), (2, 3));
            assert_eq!(version(&tx), Some(3));
            assert_eq!(marks(&tx), 1);
            assert_eq!(
                version(&outside),
                Some(2),
                "the step was seen before its commit"
            );
            // The caller's own write is refused: it drops the transaction.
        }
        assert_eq!(version(&conn), Some(2));
        assert_eq!(marks(&conn), 0, "a step that was rolled back left its row");
        let plain = apply_domain_migrations(&mut conn, &DOMAIN)
            .expect("a binary without the steps still opens the store");
        assert_eq!(moved(plain), (2, 2));

        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .expect("the caller's transaction");
        let raised = raise_lazy_domain_in(&tx, &LAZY, 3).expect("the step in the transaction");
        assert_eq!(moved(raised), (2, 3));
        tx.execute("INSERT INTO lazy_rows (x) VALUES (7)", [])
            .expect("the caller's own write");
        let again = raise_lazy_domain_in(&tx, &LAZY, 3).expect("the same raise again");
        assert_eq!(moved(again), (3, 3));
        tx.commit().expect("the caller's commit");
        assert_eq!(version(&outside), Some(3));
        assert_eq!(marks(&outside), 1);
        let written: i64 = outside
            .query_row("SELECT COUNT(*) FROM lazy_rows WHERE x = 7", [], |row| {
                row.get(0)
            })
            .expect("the caller's row");
        assert_eq!(written, 1);
        assert_from_the_future(apply_domain_migrations(&mut conn, &DOMAIN), 3, 2);

        // A target that is no lazy step is refused, as outside a transaction.
        let tx = conn.transaction().expect("a transaction");
        assert!(matches!(
            raise_lazy_domain_in(&tx, &LAZY, 2),
            Err(SqliteStoreError::InvalidMigrationList { .. })
        ));
    }

    /// The preparation writes one row, so a row tells how often it ran.
    fn prepare_one_row(tx: &Transaction<'_>) -> Result<MaintenancePrepareReport, rusqlite::Error> {
        tx.execute("INSERT INTO lazy_rows (x) VALUES (9)", [])?;
        Ok(MaintenancePrepareReport::rewrote(1))
    }

    fn prepared_rows(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM lazy_rows WHERE x = 9", [], |row| {
            row.get(0)
        })
        .expect("the rows the preparation wrote")
    }

    /// THE OFFLINE BRIDGE OF A DOMAIN WITH LAZY STEPS LEAVES A RAISED STORE
    /// ON ITS STEP. The domain's own bridge knows the domain only up to its
    /// head and refuses the raised store. The bridge that knows the steps
    /// verifies it, runs the preparation as it does for a store at the
    /// head, and leaves the ledger row at the step: no step runs again and
    /// the store is never taken back. A store at the head is bridged as
    /// before and takes no step. A version above the last step is refused
    /// before the preparation writes a row.
    #[test]
    fn the_bridge_of_a_domain_with_lazy_steps_leaves_a_raised_store_on_its_step() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut conn = primary(&dir);
        apply_lazy_domain_migrations(&mut conn, &LAZY).expect("the open");
        raise_lazy_domain(&mut conn, &LAZY, 3).expect("the step");
        assert_eq!((version(&conn), marks(&conn)), (Some(3), 1));

        assert_from_the_future(
            bridge_unledgered_domain(&mut conn, &DOMAIN, 2, &[], Some(prepare_one_row)),
            3,
            2,
        );
        assert_eq!(prepared_rows(&conn), 0, "the refused bridge wrote a row");

        let bridged =
            bridge_unledgered_lazy_domain(&mut conn, &LAZY, &[], None).expect("the raised store");
        assert_eq!(
            (bridged.from_version, bridged.to_version, bridged.prepared),
            (3, 3, 0)
        );
        let prepared = bridge_unledgered_lazy_domain(&mut conn, &LAZY, &[], Some(prepare_one_row))
            .expect("the raised store, with a preparation");
        assert_eq!(
            (
                prepared.from_version,
                prepared.to_version,
                prepared.prepared
            ),
            (3, 3, 1)
        );
        assert_eq!(
            (version(&conn), marks(&conn), prepared_rows(&conn)),
            (Some(3), 1, 1),
            "the bridge moved the store, ran a step again or lost the preparation"
        );

        stamp(&conn, 9);
        assert_from_the_future(
            bridge_unledgered_lazy_domain(&mut conn, &LAZY, &[], Some(prepare_one_row)),
            9,
            4,
        );
        assert_eq!(prepared_rows(&conn), 1, "the refused bridge wrote a row");

        let at_head = tempfile::tempdir().expect("tempdir");
        let mut conn = primary(&at_head);
        apply_lazy_domain_migrations(&mut conn, &LAZY).expect("the open");
        let bridged = bridge_unledgered_lazy_domain(&mut conn, &LAZY, &[], Some(prepare_one_row))
            .expect("the store at the head");
        assert_eq!(
            (bridged.from_version, bridged.to_version, bridged.prepared),
            (2, 2, 1)
        );
        assert_eq!(
            (version(&conn), marks(&conn), prepared_rows(&conn)),
            (Some(2), 0, 1),
            "the bridge took a lazy step"
        );
    }
}
