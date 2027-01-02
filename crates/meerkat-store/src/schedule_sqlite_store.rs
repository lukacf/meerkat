use crate::StoreError;
use crate::json_column::JsonColumnBytes;
use crate::sqlite_store::begin_immediate_transaction;
use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use meerkat_schedule::{
    AcquireScheduleExecutorLeaseOutcome, AcquireScheduleExecutorLeaseRequest,
    ActiveScheduleExecutor, AdmissionEvidence, AuthorizedOccurrenceWrite, AuthorizedScheduleWrite,
    ClaimDueRequest, ClaimDueResult, DeliveryReceipt, NewestDueIndex, Occurrence,
    OccurrenceDueAction, OccurrenceFilter, OccurrenceId, OccurrenceLifecycleError,
    OccurrenceLifecycleInput, OccurrenceLifecycleMutator, OccurrenceStoreTransition,
    OccurrenceTransitionCommit, PendingSupersession, RenewOccurrenceLeaseOutcome,
    RenewOccurrenceLeaseRequest, RenewOccurrenceLeaseResult, RenewScheduleExecutorLeaseOutcome,
    RenewScheduleExecutorLeaseRequest, RuntimeDeliveryOutcome, Schedule, ScheduleExecutorLease,
    ScheduleExecutorLeaseObservation, ScheduleFilter, ScheduleMutationCommit, SchedulePhase,
    ScheduleRefillBatch, ScheduleRefillCandidate, ScheduleStore, ScheduleStoreActionTime,
    ScheduleStoreError, ScheduleStoreKind, ScheduleStoreRowFault, ScheduleStoreRowFaultKind,
    ScheduleStoreWakeMode, ScheduleTransitionCommit, apply_supersession_feedback,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::Arc;
#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::Duration as StdDuration;
use tokio::sync::oneshot;
use uuid::Uuid;

fn migration_0001_schedule_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(CREATE_SCHEDULES_TABLE_SQL)?;
    tx.execute_batch(CREATE_OCCURRENCES_TABLE_SQL)?;
    tx.execute_batch(CREATE_OCCURRENCES_DUE_INDEX_SQL)?;
    tx.execute_batch(CREATE_OCCURRENCES_SCHEDULE_INDEX_SQL)?;
    tx.execute_batch(CREATE_RECEIPTS_TABLE_SQL)?;
    tx.execute_batch(CREATE_RECEIPTS_OCCURRENCE_INDEX_SQL)?;
    Ok(())
}

fn migration_0002_schedule_work_projections(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(ADD_SCHEDULES_NEXT_REFILL_COLUMN_SQL)?;
    tx.execute_batch(ADD_OCCURRENCES_ACTION_AT_COLUMN_SQL)?;
    tx.execute_batch(BACKFILL_SCHEDULES_NEXT_REFILL_SQL)?;
    tx.execute_batch(&occurrence_action_sql(BACKFILL_OCCURRENCES_ACTION_AT_SQL))?;
    tx.execute_batch(CREATE_SCHEDULES_REFILL_INDEX_SQL)?;
    tx.execute_batch(CREATE_OCCURRENCES_ACTION_INDEX_SQL)?;
    tx.execute_batch(CREATE_OCCURRENCES_REFILL_PENDING_INDEX_SQL)?;
    tx.execute_batch(&occurrence_action_sql(
        CREATE_OCCURRENCES_ACTION_COHERENCE_TRIGGERS_SQL,
    ))?;
    tx.execute_batch(CREATE_SCHEDULES_REFILL_COHERENCE_TRIGGERS_SQL)?;
    Ok(())
}

fn migration_0003_schedule_executor_lease(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(CREATE_EXECUTOR_LEASE_TABLE_SQL)?;
    tx.execute(
        "INSERT INTO schedule_executor_lease (singleton, fencing_token) VALUES (1, 0)",
        [],
    )?;
    Ok(())
}

fn initialize_current_schedule_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    migration_0001_schedule_schema(tx)?;
    migration_0002_schedule_work_projections(tx)?;
    migration_0003_schedule_executor_lease(tx)
}

const RELEASED_0_8_10_SCHEDULE_OBJECTS: &[meerkat_sqlite::SchemaObject] = &[
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "schedule_schedules",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "schedule_occurrences",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "schedule_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "schedule_occurrences_due_idx",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "schedule_occurrences_schedule_idx",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "schedule_receipts_occurrence_idx",
    },
];

fn verify_released_0_8_10_schedule_schema(conn: &Connection) -> Result<(), String> {
    meerkat_sqlite::verify_released_schema_fingerprint(
        conn,
        &SCHEDULE_STORE_DOMAIN,
        RELEASED_0_8_10_SCHEDULE_OBJECTS,
        migration_0001_schedule_schema,
    )
}

const RELEASED_SCHEDULE_V2_OBJECTS: &[meerkat_sqlite::SchemaObject] = &[
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "schedule_schedules",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "schedule_occurrences",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "schedule_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "schedule_occurrences_due_idx",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "schedule_occurrences_schedule_idx",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "schedule_receipts_occurrence_idx",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "schedule_schedules_refill_idx",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "schedule_occurrences_refill_pending_idx",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "schedule_occurrences_action_idx",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Trigger,
        name: "schedule_occurrences_action_insert",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Trigger,
        name: "schedule_occurrences_action_update",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Trigger,
        name: "schedule_occurrences_schedule_phase_update",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Trigger,
        name: "schedule_refill_insert",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Trigger,
        name: "schedule_refill_phase_revision_update",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Trigger,
        name: "schedule_occurrences_refill_departure",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Trigger,
        name: "schedule_occurrences_refill_delete",
    },
];

fn build_released_schedule_v2_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    migration_0001_schedule_schema(tx)?;
    migration_0002_schedule_work_projections(tx)
}

fn verify_released_schedule_v2_schema(conn: &Connection) -> Result<(), String> {
    meerkat_sqlite::verify_released_schema_fingerprint(
        conn,
        &SCHEDULE_STORE_DOMAIN,
        RELEASED_SCHEDULE_V2_OBJECTS,
        build_released_schedule_v2_schema,
    )
}

/// The schedule store's schema domain in the per-file migration ledger.
/// (Co-tenants the sessions file in the sqlite realm backend; the ledger
/// keys strictly by domain, so co-tenancy is safe.)
pub const SCHEDULE_STORE_DOMAIN: meerkat_sqlite::SchemaDomain = meerkat_sqlite::SchemaDomain {
    name: "schedule-store",
    migrations: &[
        meerkat_sqlite::Migration {
            version: 1,
            name: "base-schema",
            apply: migration_0001_schedule_schema,
        },
        meerkat_sqlite::Migration {
            version: 2,
            name: "active-work-projections",
            apply: migration_0002_schedule_work_projections,
        },
        meerkat_sqlite::Migration {
            version: 3,
            name: "schedule-executor-lease",
            apply: migration_0003_schedule_executor_lease,
        },
    ],
    initialize_current: initialize_current_schedule_schema,
    allowed_existing_versions: &[1, 2, 3],
    bridge_recoverable_versions: &[1],
    released_predecessors: &[
        meerkat_sqlite::SchemaPredecessor {
            version: 1,
            verify: verify_released_0_8_10_schedule_schema,
        },
        meerkat_sqlite::SchemaPredecessor {
            version: 2,
            verify: verify_released_schedule_v2_schema,
        },
    ],
    owned_objects: &[
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "schedule_schedules",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "schedule_occurrences",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "schedule_receipts",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "schedule_executor_lease",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "schedule_occurrences_due_idx",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "schedule_occurrences_schedule_idx",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "schedule_receipts_occurrence_idx",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "schedule_schedules_refill_idx",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "schedule_occurrences_refill_pending_idx",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "schedule_occurrences_action_idx",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Trigger,
            name: "schedule_occurrences_action_insert",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Trigger,
            name: "schedule_occurrences_action_update",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Trigger,
            name: "schedule_occurrences_schedule_phase_update",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Trigger,
            name: "schedule_refill_insert",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Trigger,
            name: "schedule_refill_phase_revision_update",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Trigger,
            name: "schedule_occurrences_refill_departure",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Trigger,
            name: "schedule_occurrences_refill_delete",
        },
    ],
    retired_objects: &[],
};

#[cfg(test)]
#[allow(clippy::expect_used)]
mod schema_floor_tests {
    use super::*;

    fn released_v1() -> Connection {
        let mut conn = Connection::open_in_memory().expect("open");
        let tx = conn.transaction().expect("tx");
        migration_0001_schedule_schema(&tx).expect("released schema");
        tx.commit().expect("commit");
        conn.execute_batch(
            "CREATE TABLE meerkat_schema (
                 domain TEXT PRIMARY KEY,
                 version INTEGER NOT NULL
             );
             INSERT INTO meerkat_schema VALUES ('schedule-store', 1);",
        )
        .expect("ledger");
        conn
    }

    fn released_v2() -> Connection {
        let mut conn = Connection::open_in_memory().expect("open");
        let tx = conn.transaction().expect("tx");
        build_released_schedule_v2_schema(&tx).expect("released schema");
        tx.commit().expect("commit");
        conn.execute_batch(
            "CREATE TABLE meerkat_schema (
                 domain TEXT PRIMARY KEY,
                 version INTEGER NOT NULL
             );
             INSERT INTO meerkat_schema VALUES ('schedule-store', 2);",
        )
        .expect("ledger");
        conn
    }

    #[test]
    fn exact_released_v1_upgrades_to_current() {
        let mut conn = released_v1();
        let report = meerkat_sqlite::apply_domain_migrations(&mut conn, &SCHEDULE_STORE_DOMAIN)
            .expect("upgrade");
        assert_eq!(report.from_version, 1);
        assert_eq!(report.to_version, 3);
    }

    #[test]
    fn exact_released_v2_upgrades_to_executor_lease_schema() {
        let mut conn = released_v2();
        let report = meerkat_sqlite::apply_domain_migrations(&mut conn, &SCHEDULE_STORE_DOMAIN)
            .expect("upgrade");
        assert_eq!(report.from_version, 2);
        assert_eq!(report.to_version, 3);
        let fencing_token: i64 = conn
            .query_row(
                "SELECT fencing_token FROM schedule_executor_lease WHERE singleton = 1",
                [],
                |row| row.get(0),
            )
            .expect("executor lease singleton");
        assert_eq!(fencing_token, 0);
    }

    #[test]
    fn released_v1_final_schema_object_collisions_are_refused_unmutated() {
        for collision in [
            "ALTER TABLE schedule_occurrences ADD COLUMN action_at_ms INTEGER",
            "CREATE INDEX schedule_occurrences_action_idx
                 ON schedule_occurrences(schedule_id)",
            "CREATE TRIGGER schedule_occurrences_action_insert
                 AFTER INSERT ON schedule_occurrences BEGIN SELECT 1; END",
            "CREATE TABLE schedule_executor_lease (singleton INTEGER PRIMARY KEY)",
        ] {
            let mut conn = released_v1();
            conn.execute_batch(collision).expect("collision");
            let err = meerkat_sqlite::apply_domain_migrations(&mut conn, &SCHEDULE_STORE_DOMAIN)
                .expect_err("refuse collision");
            assert!(matches!(
                err,
                meerkat_sqlite::SqliteStoreError::SchemaFingerprintMismatch { version: 1, .. }
            ));
            assert_eq!(
                meerkat_sqlite::domain_version(&conn, SCHEDULE_STORE_DOMAIN.name).expect("ledger"),
                Some(1)
            );
        }
    }
}

const SCHEDULE_BUSY_TIMEOUT: StdDuration = StdDuration::from_secs(5);

/// Create/migrate the schedule database once at store construction.
fn initialize_schedule_database(path: &Path) -> Result<(), StoreError> {
    let _guard = meerkat_sqlite::OperationGuard::for_database(path)?;
    let mut conn = meerkat_sqlite::open_with(
        path,
        meerkat_sqlite::ConnectionProfile::PRIMARY,
        meerkat_sqlite::OpenOptions {
            // The schedule store preflights its own domain (not its
            // co-tenants'): an ineligible schedule-store file is refused
            // before the Primary profile's WAL conversion.
            schema_preflight: &[&SCHEDULE_STORE_DOMAIN],
            busy_timeout: Some(SCHEDULE_BUSY_TIMEOUT),
        },
    )
    .map_err(StoreError::from)?;
    meerkat_sqlite::apply_domain_migrations(&mut conn, &SCHEDULE_STORE_DOMAIN)?;
    Ok(())
}

/// Open one already-certified operation connection without creating a new
/// database. The caller holds the operation fence for this connection's
/// complete lifetime, so an exclusive maintenance fence drains every SQLite
/// handle before rename/archive and no live store can keep writing the old
/// inode afterward.
fn open_schedule_operation_connection(path: &Path) -> Result<Connection, StoreError> {
    meerkat_sqlite::open_with(
        path,
        meerkat_sqlite::ConnectionProfile::Primary { create: false },
        meerkat_sqlite::OpenOptions {
            schema_preflight: &[&SCHEDULE_STORE_DOMAIN],
            busy_timeout: Some(SCHEDULE_BUSY_TIMEOUT),
        },
    )
    .map_err(StoreError::from)
}

const CREATE_SCHEDULES_TABLE_SQL: &str = r"
CREATE TABLE IF NOT EXISTS schedule_schedules (
    schedule_id TEXT PRIMARY KEY,
    phase TEXT NOT NULL,
    revision INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    next_occurrence_ordinal INTEGER NOT NULL,
    planning_cursor_at_ms INTEGER NULL,
    schedule_json BLOB NOT NULL
)";

const CREATE_OCCURRENCES_TABLE_SQL: &str = r"
CREATE TABLE IF NOT EXISTS schedule_occurrences (
    occurrence_id TEXT PRIMARY KEY,
    schedule_id TEXT NOT NULL,
    phase TEXT NOT NULL,
    schedule_revision INTEGER NOT NULL,
    occurrence_ordinal INTEGER NOT NULL,
    due_at_ms INTEGER NOT NULL,
    lease_expires_at_ms INTEGER NULL,
    occurrence_json BLOB NOT NULL,
    FOREIGN KEY(schedule_id) REFERENCES schedule_schedules(schedule_id)
)";

const CREATE_EXECUTOR_LEASE_TABLE_SQL: &str = r"
CREATE TABLE schedule_executor_lease (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    owner_id TEXT NULL,
    lease_token TEXT NULL,
    fencing_token INTEGER NOT NULL,
    acquired_at_ms INTEGER NULL,
    expires_at_ms INTEGER NULL,
    CHECK ((owner_id IS NULL AND lease_token IS NULL AND acquired_at_ms IS NULL AND expires_at_ms IS NULL)
        OR (owner_id IS NOT NULL AND length(trim(owner_id)) > 0
            AND lease_token IS NOT NULL
            AND acquired_at_ms IS NOT NULL AND expires_at_ms IS NOT NULL
            AND acquired_at_ms < expires_at_ms))
)";

const CREATE_OCCURRENCES_DUE_INDEX_SQL: &str = r"
CREATE INDEX IF NOT EXISTS schedule_occurrences_due_idx
ON schedule_occurrences(phase, due_at_ms ASC, schedule_revision ASC, occurrence_ordinal ASC)";

const CREATE_OCCURRENCES_SCHEDULE_INDEX_SQL: &str = r"
CREATE INDEX IF NOT EXISTS schedule_occurrences_schedule_idx
ON schedule_occurrences(schedule_id, due_at_ms ASC)";

const ADD_OCCURRENCES_ACTION_AT_COLUMN_SQL: &str =
    "ALTER TABLE schedule_occurrences ADD COLUMN action_at_ms INTEGER NULL";

const ADD_SCHEDULES_NEXT_REFILL_COLUMN_SQL: &str =
    "ALTER TABLE schedule_schedules ADD COLUMN next_refill_at_ms INTEGER NULL";

const BACKFILL_SCHEDULES_NEXT_REFILL_SQL: &str = r"
UPDATE schedule_schedules
SET next_refill_at_ms = CASE
    WHEN phase = 'active'
    THEN CAST((julianday('now') - 2440587.5) * 86400000.0 AS INTEGER)
    ELSE NULL
END";

const CREATE_SCHEDULES_REFILL_INDEX_SQL: &str = r"
CREATE INDEX schedule_schedules_refill_idx
ON schedule_schedules(next_refill_at_ms ASC, schedule_id ASC)
WHERE next_refill_at_ms IS NOT NULL";

const CREATE_OCCURRENCES_REFILL_PENDING_INDEX_SQL: &str = r"
CREATE INDEX schedule_occurrences_refill_pending_idx
ON schedule_occurrences(
    schedule_id ASC,
    schedule_revision ASC,
    due_at_ms ASC,
    occurrence_ordinal ASC,
    occurrence_id ASC
)
WHERE phase = 'pending'";

/// Mechanical active-schedule action projection.
///
/// This is not schedule/occurrence authority: every selected row is still
/// decoded and classified by the generated machines. It is the exact
/// cross-table/index carrier SQLite needs to seek one globally ordered stream
/// without scanning inactive schedules or merging a CASE/OR expression.
const BACKFILL_OCCURRENCES_ACTION_AT_SQL: &str = r"
UPDATE schedule_occurrences
SET action_at_ms = CASE
    WHEN EXISTS (
        SELECT 1
        FROM schedule_schedules s
        WHERE s.schedule_id = schedule_occurrences.schedule_id
          AND s.phase = 'active'
    )
    THEN CASE
        WHEN phase {due_clock} THEN due_at_ms
        WHEN phase {lease_clock}
            THEN lease_expires_at_ms
        ELSE NULL
    END
    ELSE NULL
END";

const CREATE_OCCURRENCES_ACTION_INDEX_SQL: &str = r"
CREATE INDEX schedule_occurrences_action_idx
ON schedule_occurrences(
    action_at_ms ASC,
    due_at_ms ASC,
    schedule_revision ASC,
    occurrence_ordinal ASC,
    occurrence_id ASC,
    schedule_id ASC
)
WHERE action_at_ms IS NOT NULL";

/// Defensive projection coherence for every SQL writer, including operational
/// repair tooling. Normal store writes supply the exact value themselves, so
/// the occurrence triggers' WHEN guards avoid a second row/index mutation.
const CREATE_OCCURRENCES_ACTION_COHERENCE_TRIGGERS_SQL: &str = r"
CREATE TRIGGER schedule_occurrences_action_insert
AFTER INSERT ON schedule_occurrences
WHEN NEW.action_at_ms IS NOT (
    CASE
        WHEN EXISTS (
            SELECT 1 FROM schedule_schedules s
            WHERE s.schedule_id = NEW.schedule_id AND s.phase = 'active'
        )
        THEN CASE
            WHEN NEW.phase {due_clock} THEN NEW.due_at_ms
            WHEN NEW.phase {lease_clock}
                THEN NEW.lease_expires_at_ms
            ELSE NULL
        END
        ELSE NULL
    END
)
BEGIN
    UPDATE schedule_occurrences
    SET action_at_ms = CASE
        WHEN EXISTS (
            SELECT 1 FROM schedule_schedules s
            WHERE s.schedule_id = NEW.schedule_id AND s.phase = 'active'
        )
        THEN CASE
            WHEN NEW.phase {due_clock} THEN NEW.due_at_ms
            WHEN NEW.phase {lease_clock}
                THEN NEW.lease_expires_at_ms
            ELSE NULL
        END
        ELSE NULL
    END
    WHERE occurrence_id = NEW.occurrence_id;
END;

CREATE TRIGGER schedule_occurrences_action_update
AFTER UPDATE OF schedule_id, phase, due_at_ms, lease_expires_at_ms, action_at_ms
ON schedule_occurrences
WHEN NEW.action_at_ms IS NOT (
    CASE
        WHEN EXISTS (
            SELECT 1 FROM schedule_schedules s
            WHERE s.schedule_id = NEW.schedule_id AND s.phase = 'active'
        )
        THEN CASE
            WHEN NEW.phase {due_clock} THEN NEW.due_at_ms
            WHEN NEW.phase {lease_clock}
                THEN NEW.lease_expires_at_ms
            ELSE NULL
        END
        ELSE NULL
    END
)
BEGIN
    UPDATE schedule_occurrences
    SET action_at_ms = CASE
        WHEN EXISTS (
            SELECT 1 FROM schedule_schedules s
            WHERE s.schedule_id = NEW.schedule_id AND s.phase = 'active'
        )
        THEN CASE
            WHEN NEW.phase {due_clock} THEN NEW.due_at_ms
            WHEN NEW.phase {lease_clock}
                THEN NEW.lease_expires_at_ms
            ELSE NULL
        END
        ELSE NULL
    END
    WHERE occurrence_id = NEW.occurrence_id;
END;

CREATE TRIGGER schedule_occurrences_schedule_phase_update
AFTER UPDATE OF phase ON schedule_schedules
WHEN OLD.phase IS NOT NEW.phase
BEGIN
    UPDATE schedule_occurrences
    SET action_at_ms = CASE
        WHEN NEW.phase = 'active' THEN CASE
            WHEN phase {due_clock} THEN due_at_ms
            WHEN phase {lease_clock}
                THEN lease_expires_at_ms
            ELSE NULL
        END
        ELSE NULL
    END
    WHERE schedule_id = NEW.schedule_id;
END";

/// A current-revision Pending row leaving Pending consumes one slot in the
/// planning horizon. Enqueue its active schedule at the store clock in the
/// same transaction, including raw-SQL repair/deletion paths.
const CREATE_SCHEDULES_REFILL_COHERENCE_TRIGGERS_SQL: &str = r"
CREATE TRIGGER schedule_refill_insert
AFTER INSERT ON schedule_schedules
WHEN NEW.phase = 'active' AND NEW.next_refill_at_ms IS NULL
BEGIN
    UPDATE schedule_schedules
    SET next_refill_at_ms =
        CAST((julianday('now') - 2440587.5) * 86400000.0 AS INTEGER)
    WHERE schedule_id = NEW.schedule_id;
END;

CREATE TRIGGER schedule_refill_phase_revision_update
AFTER UPDATE OF phase, revision ON schedule_schedules
WHEN (
    NEW.phase <> 'active' AND NEW.next_refill_at_ms IS NOT NULL
) OR (
    NEW.phase = 'active'
    AND (OLD.phase <> 'active' OR OLD.revision <> NEW.revision)
    AND NEW.next_refill_at_ms IS OLD.next_refill_at_ms
)
BEGIN
    UPDATE schedule_schedules
    SET next_refill_at_ms = CASE
        WHEN NEW.phase = 'active'
        THEN CAST((julianday('now') - 2440587.5) * 86400000.0 AS INTEGER)
        ELSE NULL
    END
    WHERE schedule_id = NEW.schedule_id;
END;

CREATE TRIGGER schedule_occurrences_refill_departure
AFTER UPDATE OF schedule_id, phase, schedule_revision ON schedule_occurrences
WHEN OLD.phase = 'pending'
 AND (
    NEW.phase IS NOT 'pending'
    OR NEW.schedule_id IS NOT OLD.schedule_id
    OR NEW.schedule_revision IS NOT OLD.schedule_revision
 )
BEGIN
    UPDATE schedule_schedules
    SET next_refill_at_ms = MIN(
        COALESCE(
            next_refill_at_ms,
            CAST((julianday('now') - 2440587.5) * 86400000.0 AS INTEGER)
        ),
        CAST((julianday('now') - 2440587.5) * 86400000.0 AS INTEGER)
    )
    WHERE schedule_id = OLD.schedule_id
      AND phase = 'active'
      AND revision = OLD.schedule_revision;
END;

CREATE TRIGGER schedule_occurrences_refill_delete
AFTER DELETE ON schedule_occurrences
WHEN OLD.phase = 'pending'
BEGIN
    UPDATE schedule_schedules
    SET next_refill_at_ms = MIN(
        COALESCE(
            next_refill_at_ms,
            CAST((julianday('now') - 2440587.5) * 86400000.0 AS INTEGER)
        ),
        CAST((julianday('now') - 2440587.5) * 86400000.0 AS INTEGER)
    )
    WHERE schedule_id = OLD.schedule_id
      AND phase = 'active'
      AND revision = OLD.schedule_revision;
END";

const CREATE_RECEIPTS_TABLE_SQL: &str = r"
CREATE TABLE IF NOT EXISTS schedule_receipts (
    receipt_id TEXT PRIMARY KEY,
    occurrence_id TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL,
    receipt_json BLOB NOT NULL
)";

const CREATE_RECEIPTS_OCCURRENCE_INDEX_SQL: &str = r"
CREATE INDEX IF NOT EXISTS schedule_receipts_occurrence_idx
ON schedule_receipts(occurrence_id, recorded_at_ms ASC)";

#[derive(Debug, Clone, PartialEq, Eq)]
struct ClaimScanCursor {
    action_at_ms: i64,
    due_at_ms: i64,
    schedule_revision: i64,
    occurrence_ordinal: i64,
    occurrence_id: String,
}

struct ClaimCandidateRow {
    cursor: ClaimScanCursor,
    schedule_id: String,
    occurrence: Result<Occurrence, StoreError>,
    schedule_json: Vec<u8>,
    /// The schedule's refill time as the candidate page read it, before
    /// any write of the scan.
    schedule_refill_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RefillScanCursor {
    refill_at_ms: i64,
    schedule_id: String,
}

struct RefillCandidateRow {
    cursor: RefillScanCursor,
    revision: i64,
    schedule_json: Vec<u8>,
}

// `CROSS JOIN` is intentional: SQLite promises not to reorder it, so the
// action index is always the bounded outer loop and schedule activity is one
// primary-key validation per candidate.
const NEXT_OCCURRENCE_ACTION_TIME_SQL: &str = r"
SELECT o.action_at_ms
FROM schedule_occurrences o INDEXED BY schedule_occurrences_action_idx
CROSS JOIN schedule_schedules s
WHERE o.action_at_ms IS NOT NULL
  AND s.schedule_id = o.schedule_id
  AND s.phase = 'active'
ORDER BY o.action_at_ms ASC, o.due_at_ms ASC, o.schedule_revision ASC,
         o.occurrence_ordinal ASC, o.occurrence_id ASC
LIMIT 1";

const NEXT_REFILL_TIME_SQL: &str = r"
SELECT next_refill_at_ms
FROM schedule_schedules INDEXED BY schedule_schedules_refill_idx
WHERE next_refill_at_ms IS NOT NULL
  AND phase = 'active'
ORDER BY next_refill_at_ms ASC, schedule_id ASC
LIMIT 1";

const STORE_CLOCK_SQL: &str = "SELECT CAST((julianday('now') - 2440587.5) * 86400000.0 AS INTEGER)";

// One snapshot, including when a refill transaction removes its deadline
// and installs its first occurrence. Reading the heads in two statements
// can see the empty side of both snapshots.
static NEXT_ACTION_TIME_SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    format!("{STORE_CLOCK_SQL}, ({NEXT_OCCURRENCE_ACTION_TIME_SQL}), ({NEXT_REFILL_TIME_SQL})")
});

const REFILL_CANDIDATE_PAGE_START_SQL: &str = r"
SELECT schedule_id, revision, schedule_json, next_refill_at_ms
FROM schedule_schedules INDEXED BY schedule_schedules_refill_idx
WHERE next_refill_at_ms IS NOT NULL
  AND next_refill_at_ms <= ?1
  AND phase = 'active'
ORDER BY next_refill_at_ms ASC, schedule_id ASC
LIMIT ?2";

const REFILL_CANDIDATE_PAGE_AFTER_SQL: &str = r"
SELECT schedule_id, revision, schedule_json, next_refill_at_ms
FROM schedule_schedules INDEXED BY schedule_schedules_refill_idx
WHERE next_refill_at_ms IS NOT NULL
  AND next_refill_at_ms <= ?1
  AND phase = 'active'
  AND (next_refill_at_ms, schedule_id) > (?2, ?3)
ORDER BY next_refill_at_ms ASC, schedule_id ASC
LIMIT ?4";

const REFILL_CANDIDATE_PAGE_THROUGH_SQL: &str = r"
SELECT schedule_id, revision, schedule_json, next_refill_at_ms
FROM schedule_schedules INDEXED BY schedule_schedules_refill_idx
WHERE next_refill_at_ms IS NOT NULL
  AND next_refill_at_ms <= ?1
  AND phase = 'active'
  AND (next_refill_at_ms, schedule_id) <= (?2, ?3)
ORDER BY next_refill_at_ms ASC, schedule_id ASC
LIMIT ?4";

// Every query which decodes an occurrence brings the columns that
// selected it. The first eight columns have the same order everywhere.
// Claims extend the selection with the active schedule and its clocks.
macro_rules! select_occurrences {
    ($tail:literal) => {
        concat!(
            "SELECT o.occurrence_json, o.occurrence_id, o.schedule_id, o.phase, ",
            "o.schedule_revision, o.occurrence_ordinal, o.due_at_ms, o.lease_expires_at_ms ",
            $tail
        )
    };
}

/// The released SQLite projection. Writes and reads use the same encoding.
/// Neither the projection nor a cursor grants a transition.
struct OccurrenceColumns {
    occurrence_id: String,
    schedule_id: String,
    phase: &'static str,
    revision: i64,
    ordinal: i64,
    due_at_ms: i64,
    lease_expires_at_ms: Option<i64>,
}

impl OccurrenceColumns {
    fn project(occurrence: &Occurrence) -> Result<Self, StoreError> {
        Ok(Self {
            occurrence_id: occurrence.occurrence_id.to_string(),
            schedule_id: occurrence.schedule_id.to_string(),
            phase: occurrence.phase.storage_label(),
            revision: i64::try_from(occurrence.schedule_revision.0).map_err(|_| {
                StoreError::Internal("occurrence revision exceeds the SQLite index range".into())
            })?,
            ordinal: i64::try_from(occurrence.occurrence_ordinal.0).map_err(|_| {
                StoreError::Internal("occurrence ordinal exceeds the SQLite index range".into())
            })?,
            due_at_ms: millis(occurrence.due_at_utc),
            lease_expires_at_ms: occurrence.lease_expires_at_utc.map(millis),
        })
    }

    fn matches(&self, row: &rusqlite::Row<'_>) -> rusqlite::Result<bool> {
        use rusqlite::types::ValueRef::Text;
        Ok(row.get_ref(1)? == Text(self.occurrence_id.as_bytes())
            && row.get_ref(2)? == Text(self.schedule_id.as_bytes())
            && row.get_ref(3)? == Text(self.phase.as_bytes())
            && row.get::<_, i64>(4)? == self.revision
            && row.get::<_, i64>(5)? == self.ordinal
            && row.get::<_, i64>(6)? == self.due_at_ms
            && row.get::<_, Option<i64>>(7)? == self.lease_expires_at_ms)
    }
}

fn indexed_occurrence(row: &rusqlite::Row<'_>) -> Result<Occurrence, StoreError> {
    let bytes = row.get::<_, JsonColumnBytes>(0)?.into_bytes();
    let occurrence = serde_json::from_slice(&bytes)?;
    if !OccurrenceColumns::project(&occurrence)?.matches(row)? {
        return Err(StoreError::Internal(
            "occurrence index disagrees with the stored occurrence".into(),
        ));
    }
    Ok(occurrence)
}

const REFILL_PENDING_OCCURRENCES_SQL: &str = select_occurrences!(
    r"
FROM schedule_occurrences o INDEXED BY schedule_occurrences_refill_pending_idx
WHERE schedule_id = ?1
  AND phase = 'pending'
  AND schedule_revision = ?2
ORDER BY due_at_ms ASC, occurrence_ordinal ASC, occurrence_id ASC"
);

/// Latest wins among overdue occurrences: the newest pending occurrence of
/// one schedule revision that is due. The claim scan pages; this read does
/// not, so an occurrence beyond the scan's page is still the newest.
const NEWEST_DUE_PENDING_OCCURRENCE_SQL: &str = select_occurrences!(
    r"
FROM schedule_occurrences o
WHERE schedule_id = ?1
  AND phase = 'pending'
  AND schedule_revision = ?2
  AND due_at_ms <= ?3
ORDER BY due_at_ms DESC, occurrence_ordinal DESC, occurrence_id DESC
LIMIT 1"
);

/// Latest wins among overdue occurrences: the pending occurrences of one
/// schedule revision that are due before a given occurrence, oldest first.
/// The first claim of that occurrence ends the never-claimed ones for it
/// (`meerkat_schedule::older_never_claimed`).
const PENDING_OCCURRENCES_DUE_BEFORE_SQL: &str = select_occurrences!(
    r"
FROM schedule_occurrences o
WHERE schedule_id = ?1
  AND phase = 'pending'
  AND schedule_revision = ?2
  AND due_at_ms < ?3
ORDER BY due_at_ms ASC, occurrence_ordinal ASC, occurrence_id ASC"
);

/// Latest wins among overdue occurrences: the due time of the newest
/// occurrence of one schedule revision, due before a given occurrence,
/// that was claimed: its phase is one only a claim leads to. It bounds
/// what a first claim reads to count what its wake replaces. An occurrence
/// ends for a later one only while it was never claimed, and the first
/// claim of an occurrence ends every older never-claimed one for it, so no
/// chain of names passes a claimed occurrence: every occurrence that ended
/// for the given one, directly or through a chain, is due after this one.
/// The read takes the phase and due time columns only (the schedule index
/// orders them by due time); it decodes no occurrence.
const NEWEST_CLAIMED_DUE_BEFORE_SQL: &str = r"
SELECT due_at_ms
FROM schedule_occurrences
WHERE schedule_id = ?1
  AND schedule_revision = ?2
  AND due_at_ms < ?3
  AND phase IN ('claimed', 'dispatching', 'awaiting_completion', 'completed', 'delivery_failed')
ORDER BY due_at_ms DESC
LIMIT 1";

/// Latest wins among overdue occurrences: the occurrences of one schedule
/// revision that ended superseded, due before a given occurrence and after
/// the newest one claimed before it (`NEWEST_CLAIMED_DUE_BEFORE_SQL`). The
/// ones that ended for the given occurrence, by name, are what its wake
/// replaces (`meerkat_schedule::replaced_due_times`).
const SUPERSEDED_OCCURRENCES_DUE_BETWEEN_SQL: &str = select_occurrences!(
    r"
FROM schedule_occurrences o
WHERE schedule_id = ?1
  AND phase = 'superseded'
  AND schedule_revision = ?2
  AND due_at_ms < ?3
  AND due_at_ms > ?4"
);

const CLAIM_CANDIDATE_PAGE_START_SQL: &str = select_occurrences!(
    r"
, o.action_at_ms, s.schedule_json, s.next_refill_at_ms
FROM schedule_occurrences o INDEXED BY schedule_occurrences_action_idx
CROSS JOIN schedule_schedules s
WHERE o.action_at_ms IS NOT NULL
  AND o.action_at_ms <= ?1
  AND s.schedule_id = o.schedule_id
  AND s.phase = 'active'
ORDER BY o.action_at_ms ASC, o.due_at_ms ASC, o.schedule_revision ASC,
         o.occurrence_ordinal ASC, o.occurrence_id ASC
LIMIT ?2"
);

const CLAIM_CANDIDATE_PAGE_AFTER_SQL: &str = select_occurrences!(
    r"
, o.action_at_ms, s.schedule_json, s.next_refill_at_ms
FROM schedule_occurrences o INDEXED BY schedule_occurrences_action_idx
CROSS JOIN schedule_schedules s
WHERE o.action_at_ms IS NOT NULL
  AND o.action_at_ms <= ?1
  AND s.schedule_id = o.schedule_id
  AND s.phase = 'active'
  AND (
    o.action_at_ms,
    o.due_at_ms,
    o.schedule_revision,
    o.occurrence_ordinal,
    o.occurrence_id
  ) > (?2, ?3, ?4, ?5, ?6)
ORDER BY o.action_at_ms ASC, o.due_at_ms ASC, o.schedule_revision ASC,
         o.occurrence_ordinal ASC, o.occurrence_id ASC
LIMIT ?7"
);

const CLAIM_CANDIDATE_PAGE_THROUGH_SQL: &str = select_occurrences!(
    r"
, o.action_at_ms, s.schedule_json, s.next_refill_at_ms
FROM schedule_occurrences o INDEXED BY schedule_occurrences_action_idx
CROSS JOIN schedule_schedules s
WHERE o.action_at_ms IS NOT NULL
  AND o.action_at_ms <= ?1
  AND s.schedule_id = o.schedule_id
  AND s.phase = 'active'
  AND (
    o.action_at_ms,
    o.due_at_ms,
    o.schedule_revision,
    o.occurrence_ordinal,
    o.occurrence_id
  ) <= (?2, ?3, ?4, ?5, ?6)
ORDER BY o.action_at_ms ASC, o.due_at_ms ASC, o.schedule_revision ASC,
         o.occurrence_ordinal ASC, o.occurrence_id ASC
LIMIT ?7"
);

/// Maximum idle time for one guarded schedule connection.
///
/// A host tick performs several store verbs back-to-back, so this retains one
/// connection for the burst instead of reopening SQLite for every verb. The
/// connection and its shared maintenance guard are dropped together after
/// this short quiet period, bounding how long offline maintenance can wait for
/// an otherwise idle store to drain.
const SCHEDULE_CONNECTION_IDLE_TIMEOUT: StdDuration = StdDuration::from_millis(250);

type ScheduleConnectionJob = Box<dyn FnOnce(&mut ScheduleConnectionWorkerState) + Send + 'static>;

enum ScheduleConnectionCommand {
    Run(ScheduleConnectionJob),
}

struct GuardedScheduleConnection {
    // Field order is deliberate: close SQLite before releasing the operation
    // guard, preserving the maintenance fence's "drained means no handle"
    // contract.
    connection: Connection,
    _guard: meerkat_sqlite::OperationGuard,
}

struct ScheduleConnectionWorkerState {
    path: PathBuf,
    guarded: Option<GuardedScheduleConnection>,
    #[cfg(test)]
    connection_open_count: Arc<AtomicU64>,
}

impl ScheduleConnectionWorkerState {
    fn connection(&mut self) -> Result<&mut Connection, StoreError> {
        if self.guarded.is_none() {
            let guard = meerkat_sqlite::OperationGuard::for_database(&self.path)?;
            let connection = open_schedule_operation_connection(&self.path)?;
            self.guarded = Some(GuardedScheduleConnection {
                connection,
                _guard: guard,
            });
            #[cfg(test)]
            self.connection_open_count.fetch_add(1, Ordering::Relaxed);
        }
        self.guarded
            .as_mut()
            .map(|guarded| &mut guarded.connection)
            .ok_or_else(|| {
                StoreError::Internal("schedule SQLite worker lost its connection".to_string())
            })
    }

    fn run<T, F>(&mut self, op: F) -> Result<T, StoreError>
    where
        F: FnOnce(&mut Connection) -> Result<T, StoreError>,
    {
        op(self.connection()?)
    }

    fn close_idle_connection(&mut self) {
        self.guarded = None;
    }
}

struct ScheduleConnectionWorker {
    sender: mpsc::Sender<ScheduleConnectionCommand>,
    #[cfg(test)]
    connection_open_count: Arc<AtomicU64>,
}

impl ScheduleConnectionWorker {
    fn spawn(path: PathBuf) -> Result<Self, StoreError> {
        let (sender, receiver) = mpsc::channel();
        #[cfg(test)]
        let connection_open_count = Arc::new(AtomicU64::new(0));
        #[cfg(test)]
        let worker_connection_open_count = Arc::clone(&connection_open_count);
        std::thread::Builder::new()
            .name("meerkat-schedule-sqlite".to_string())
            .spawn(move || {
                let mut state = ScheduleConnectionWorkerState {
                    path,
                    guarded: None,
                    #[cfg(test)]
                    connection_open_count: worker_connection_open_count,
                };
                loop {
                    let command = if state.guarded.is_some() {
                        match receiver.recv_timeout(SCHEDULE_CONNECTION_IDLE_TIMEOUT) {
                            Ok(command) => command,
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                state.close_idle_connection();
                                continue;
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    } else {
                        match receiver.recv() {
                            Ok(command) => command,
                            Err(_) => break,
                        }
                    };
                    match command {
                        ScheduleConnectionCommand::Run(job) => job(&mut state),
                    }
                }
            })
            .map_err(StoreError::Io)?;
        Ok(Self {
            sender,
            #[cfg(test)]
            connection_open_count,
        })
    }

    async fn run<T, F>(&self, op: F) -> Result<T, StoreError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, StoreError> + Send + 'static,
    {
        let (result_sender, result_receiver) = oneshot::channel();
        self.sender
            .send(ScheduleConnectionCommand::Run(Box::new(move |state| {
                let _ = result_sender.send(state.run(op));
            })))
            .map_err(|_| {
                StoreError::Internal("schedule SQLite connection worker stopped".to_string())
            })?;
        result_receiver.await.map_err(|_| {
            StoreError::Internal(
                "schedule SQLite connection worker dropped an operation result".to_string(),
            )
        })?
    }

    #[cfg(test)]
    fn connection_open_count(&self) -> u64 {
        self.connection_open_count.load(Ordering::Relaxed)
    }
}

enum ScheduleRefillDeadlineProjection {
    Derive,
    Exact(Option<DateTime<Utc>>),
}

pub struct SqliteScheduleStore {
    path: PathBuf,
    worker: ScheduleConnectionWorker,
    /// Mechanical keyset cursor for bounded claim-page fairness. It carries
    /// no eligibility truth: every visited row is still classified by the
    /// occurrence machine under the write transaction.
    claim_scan_cursor: Mutex<Option<ClaimScanCursor>>,
    refill_scan_cursor: Mutex<Option<RefillScanCursor>>,
}

impl SqliteScheduleStore {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let path = path.into();
        initialize_schedule_database(&path)?;
        let worker = ScheduleConnectionWorker::spawn(path.clone())?;
        Ok(Self {
            path,
            worker,
            claim_scan_cursor: Mutex::new(None),
            refill_scan_cursor: Mutex::new(None),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Run one store operation on the bounded SQLite worker.
    ///
    /// The worker serializes `rusqlite::Connection` access off the async
    /// executor, shares one handle across a short host-tick burst, and drops
    /// both the handle and its operation guard after bounded idle time. This
    /// keeps `SqliteScheduleStore` Send + Sync without per-verb connection
    /// churn or an indefinitely held maintenance fence.
    async fn with_conn<T, F>(&self, op: F) -> Result<T, StoreError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, StoreError> + Send + 'static,
    {
        self.worker.run(op).await
    }

    async fn commit_claimed_transition(
        &self,
        occurrence_id: &OccurrenceId,
        expected_attempt: u32,
        expected_claim_token: Option<Uuid>,
        transition: OccurrenceStoreTransition,
    ) -> Result<Option<OccurrenceTransitionCommit>, ScheduleStoreError> {
        let occurrence_id = occurrence_id.clone();
        self.with_conn(move |conn| {
            let tx = begin_immediate_transaction(conn)?;
            let Some(current) = read_occurrence(&tx, &occurrence_id)? else {
                tx.commit()?;
                return Ok(None);
            };
            if current.attempt_count != expected_attempt
                || current.claim_token() != expected_claim_token
            {
                tx.commit()?;
                return Ok(None);
            }

            let schedule = if transition.needs_schedule() {
                read_schedule_in_txn(&tx, &current.schedule_id)?
            } else {
                None
            };
            let Some((write, receipt)) = transition
                .authorize(current, schedule.as_ref())
                .map_err(|error| StoreError::Internal(error.to_string()))?
            else {
                tx.commit()?;
                return Ok(None);
            };
            write_occurrence_in_txn(&tx, write.occurrence())?;
            if let Some(receipt) = receipt {
                write_receipt_in_txn(&tx, &receipt)?;
            }
            tx.commit()?;
            Ok(Some(write.into_transition_commit_after_store_commit()))
        })
        .await
        .map_err(into_schedule_store_error)
    }

    async fn commit_schedule_write_impl(
        &self,
        write: AuthorizedScheduleWrite,
    ) -> Result<Result<ScheduleTransitionCommit, RefusedWrite>, StoreError> {
        self.with_conn(move |conn| {
            let tx = begin_immediate_transaction(conn)?;
            reject_standalone_supersession_write(&write)?;
            if let Some(refusal) = verify_authorized_schedule_write_in_txn(&tx, &write)? {
                return Ok(Err(refusal));
            }
            let schedule = write.schedule().clone();
            write_schedule_in_txn(&tx, &schedule)?;
            tx.commit()?;
            Ok(Ok(write.into_transition_commit_after_store_commit(schedule)))
        })
        .await
    }

    async fn commit_schedule_mutation_impl(
        &self,
        schedule: AuthorizedScheduleWrite,
        retirement: Option<meerkat_schedule::WaitTimerEvidence>,
        occurrences: Vec<AuthorizedOccurrenceWrite>,
        refill_deadline: ScheduleRefillDeadlineProjection,
    ) -> Result<Result<ScheduleMutationCommit, RefusedWrite>, StoreError> {
        self.with_conn(move |conn| {
            let tx = begin_immediate_transaction(conn)?;
            if let Some(refusal) = verify_authorized_schedule_write_in_txn(&tx, &schedule)? {
                return Ok(Err(refusal));
            }
            if let Some(evidence) = retirement {
                let Some(prior) = read_schedule_in_txn(&tx, schedule.schedule_id())? else {
                    return Ok(Err(RefusedWrite("wait timer missing".into())));
                };
                let mut stmt = tx.prepare(select_occurrences!(
                    "FROM schedule_occurrences o WHERE schedule_id = ?1"
                ))?;
                let rows = stmt.query_and_then(
                    params![schedule.schedule_id().to_string()], indexed_occurrence,
                )?.collect::<Result<Vec<_>, _>>()?;
                if let Err(reason) = evidence.check_retirement(&prior, &rows) {
                    return Ok(Err(RefusedWrite(reason)));
                }
            }
            let mut new_in_batch = std::collections::BTreeSet::new();
            for occurrence in &occurrences {
                if occurrence.has_generated_outputs() {
                    return Err(StoreError::Internal(
                        "atomic schedule planning mutation cannot consume an occurrence transition with generated postcommit outputs"
                            .to_string(),
                    ));
                }
                if let Some(refusal) =
                    verify_occurrence_write_in_txn(&tx, occurrence, &mut new_in_batch)?
                {
                    // Dropping the transaction rolls it back: nothing of the
                    // call is written.
                    return Ok(Err(refusal));
                }
            }
            let supersession = schedule.pending_supersession().cloned();
            let mut committed_schedule = schedule.schedule().clone();
            write_schedule_in_txn(&tx, &committed_schedule)?;
            for occurrence in occurrences {
                write_occurrence_in_txn(&tx, occurrence.occurrence())?;
            }
            let mut supersession_writes = Vec::new();
            if let Some(supersession) = supersession {
                supersession_writes = supersede_outstanding_occurrences_in_txn(
                    &tx,
                    &committed_schedule,
                    supersession,
                )?;
                let acks = supersession_writes
                    .iter()
                    .flat_map(|write| write.supersession_acks().iter().cloned())
                    .collect();
                committed_schedule = apply_supersession_feedback(committed_schedule, acks)
                    .map_err(|error| StoreError::Internal(error.to_string()))?;
                write_schedule_in_txn(&tx, &committed_schedule)?;
            }
            if let ScheduleRefillDeadlineProjection::Exact(next_refill_at_utc) = refill_deadline {
                set_schedule_refill_deadline_in_txn(&tx, &committed_schedule, next_refill_at_utc)?;
            }
            tx.commit()?;
            Ok(Ok(ScheduleMutationCommit::new(
                schedule.into_transition_commit_after_store_commit(committed_schedule),
                supersession_writes
                    .into_iter()
                    .map(AuthorizedOccurrenceWrite::into_transition_commit_after_store_commit)
                    .collect(),
            )))
        })
        .await
    }

    async fn get_schedule_impl(
        &self,
        schedule_id: &meerkat_schedule::ScheduleId,
    ) -> Result<Option<Schedule>, StoreError> {
        let schedule_id = schedule_id.to_string();
        self.with_conn(move |conn| {
            conn.query_row(
                "SELECT schedule_json FROM schedule_schedules WHERE schedule_id = ?1",
                params![schedule_id],
                |row| Ok(row.get::<_, JsonColumnBytes>(0)?.into_bytes()),
            )
            .optional()?
            .map(|bytes| serde_json::from_slice(&bytes).map_err(StoreError::Serialization))
            .transpose()
        })
        .await
    }

    async fn list_schedules_impl(
        &self,
        filter: ScheduleFilter,
    ) -> Result<Vec<Schedule>, StoreError> {
        self.with_conn(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT schedule_id, schedule_json FROM schedule_schedules ORDER BY created_at_ms ASC, schedule_id ASC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, JsonColumnBytes>(1)?.into_bytes(),
                ))
            })?;
            let mut schedules = Vec::new();
            for row in rows {
                let (schedule_id, bytes) = row?;
                // Strict listing fails wholesale on a poisoned row (the
                // tolerant `list_schedules_with_row_faults` is the skipping
                // read), but the failure names the row so the operator can
                // find it without bisecting the table.
                let schedule: Schedule = serde_json::from_slice(&bytes).map_err(|error| {
                    StoreError::Internal(format!(
                        "schedule row '{schedule_id}' failed typed recovery: {error}"
                    ))
                })?;
                if !filter.include_deleted
                    && schedule.phase == meerkat_schedule::SchedulePhase::Deleted
                {
                    continue;
                }
                if filter.phase.is_some_and(|phase| schedule.phase != phase) {
                    continue;
                }
                schedules.push(schedule);
                if filter.limit.is_some_and(|limit| schedules.len() >= limit) {
                    break;
                }
            }
            Ok(schedules)
        })
        .await
    }

    async fn list_schedules_with_row_faults_impl(
        &self,
        filter: ScheduleFilter,
    ) -> Result<(Vec<Schedule>, Vec<ScheduleStoreRowFault>), StoreError> {
        self.with_conn(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT schedule_id, schedule_json FROM schedule_schedules ORDER BY created_at_ms ASC, schedule_id ASC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, JsonColumnBytes>(1)?.into_bytes(),
                ))
            })?;
            let mut schedules = Vec::new();
            let mut row_faults = Vec::new();
            for row in rows {
                let (schedule_id, bytes) = row?;
                // Per-row tolerance: one row that fails typed recovery is
                // surfaced as an attributable fault instead of failing the
                // whole listing — a single poisoned row (e.g. a legacy
                // tombstone) must not take down every schedule.
                let schedule: Schedule = match serde_json::from_slice(&bytes) {
                    Ok(schedule) => schedule,
                    Err(error) => {
                        row_faults.push(ScheduleStoreRowFault {
                            schedule_id: Some(schedule_id),
                            occurrence_id: None,
                            kind: ScheduleStoreRowFaultKind::Deserialization,
                            detail: error.to_string(),
                        });
                        continue;
                    }
                };
                if !filter.include_deleted
                    && schedule.phase == meerkat_schedule::SchedulePhase::Deleted
                {
                    continue;
                }
                if filter.phase.is_some_and(|phase| schedule.phase != phase) {
                    continue;
                }
                schedules.push(schedule);
                if filter.limit.is_some_and(|limit| schedules.len() >= limit) {
                    break;
                }
            }
            Ok((schedules, row_faults))
        })
        .await
    }

    async fn commit_occurrence_write_impl(
        &self,
        write: AuthorizedOccurrenceWrite,
    ) -> Result<Result<OccurrenceTransitionCommit, RefusedWrite>, StoreError> {
        self.with_conn(move |conn| {
            let tx = begin_immediate_transaction(conn)?;
            if let Some(refusal) =
                verify_occurrence_write_in_txn(&tx, &write, &mut std::collections::BTreeSet::new())?
            {
                return Ok(Err(refusal));
            }
            write_raw_occurrence_in_txn(&tx, &write)?;
            tx.commit()?;
            Ok(Ok(write.into_transition_commit_after_store_commit()))
        })
        .await
    }

    async fn commit_occurrence_writes_impl(
        &self,
        writes: Vec<AuthorizedOccurrenceWrite>,
    ) -> Result<Result<Vec<OccurrenceTransitionCommit>, RefusedWrite>, StoreError> {
        self.with_conn(move |conn| {
            let tx = begin_immediate_transaction(conn)?;
            let mut new_in_batch = std::collections::BTreeSet::new();
            for write in &writes {
                if let Some(refusal) =
                    verify_occurrence_write_in_txn(&tx, write, &mut new_in_batch)?
                {
                    return Ok(Err(refusal));
                }
            }
            for write in &writes {
                write_raw_occurrence_in_txn(&tx, write)?;
            }
            tx.commit()?;
            Ok(Ok(writes
                .into_iter()
                .map(AuthorizedOccurrenceWrite::into_transition_commit_after_store_commit)
                .collect()))
        })
        .await
    }

    async fn get_occurrence_impl(
        &self,
        occurrence_id: &meerkat_schedule::OccurrenceId,
    ) -> Result<Option<Occurrence>, StoreError> {
        let occurrence_id = occurrence_id.clone();
        self.with_conn(move |conn| read_occurrence(conn, &occurrence_id))
            .await
    }

    async fn list_occurrences_impl(
        &self,
        filter: OccurrenceFilter,
    ) -> Result<Vec<Occurrence>, StoreError> {
        self.with_conn(move |conn| {
            // Keep terminal history out of the scan. Use the store
            // contract to check the full precision bounds on each candidate.
            let (sql, sql_params) = occurrence_list_query(&filter);
            let mut stmt = conn.prepare(&sql)?;
            let rows =
                stmt.query_and_then(rusqlite::params_from_iter(sql_params), indexed_occurrence)?;
            let mut occurrences = Vec::new();
            for row in rows {
                let occurrence = row?;
                // Only conservative millisecond bounds can admit an extra
                // row. The columns supplying those bounds were checked first.
                if !filter.matches(&occurrence) {
                    continue;
                }
                occurrences.push(occurrence);
                if filter.limit.is_some_and(|limit| occurrences.len() >= limit) {
                    break;
                }
            }
            Ok(occurrences)
        })
        .await
    }

    async fn list_receipts_impl(
        &self,
        occurrence_id: &meerkat_schedule::OccurrenceId,
    ) -> Result<Vec<DeliveryReceipt>, StoreError> {
        let occurrence_id = occurrence_id.to_string();
        self.with_conn(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT receipt_json FROM schedule_receipts WHERE occurrence_id = ?1 ORDER BY recorded_at_ms ASC, receipt_id ASC",
            )?;
            let rows = stmt.query_map(params![occurrence_id], |row| {
                Ok(row.get::<_, JsonColumnBytes>(0)?.into_bytes())
            })?;
            let mut receipts = Vec::new();
            for row in rows {
                let bytes = row?;
                receipts.push(serde_json::from_slice(&bytes).map_err(StoreError::Serialization)?);
            }
            Ok(receipts)
        })
        .await
    }

    async fn read_due_refill_candidates_impl(
        &self,
        limit: usize,
    ) -> Result<ScheduleRefillBatch, StoreError> {
        let scan_after = self
            .refill_scan_cursor
            .lock()
            .map_err(|_| StoreError::Internal("schedule refill cursor mutex poisoned".to_string()))?
            .clone();
        let advance_cursor = limit > 0;
        let (batch, next_scan_cursor) = self
            .with_conn(move |conn| {
                let tx = conn.transaction()?;
                let store_now_ms = select_store_now_ms(&tx)?;
                let store_now_utc = utc_from_millis(store_now_ms)?;
                if limit == 0 {
                    tx.commit()?;
                    return Ok((
                        ScheduleRefillBatch {
                            store_now_utc,
                            candidates: Vec::new(),
                            row_faults: Vec::new(),
                        },
                        scan_after,
                    ));
                }
                let scan_limit = i64::try_from(limit).unwrap_or(i64::MAX);
                let mut rows = read_refill_candidate_page_after(
                    &tx,
                    store_now_ms,
                    scan_after.as_ref(),
                    scan_limit,
                )?;
                if let Some(scan_after) = scan_after.as_ref() {
                    let remaining =
                        scan_limit.saturating_sub(i64::try_from(rows.len()).unwrap_or(scan_limit));
                    if remaining > 0 {
                        rows.extend(read_refill_candidate_page_through(
                            &tx,
                            store_now_ms,
                            scan_after,
                            remaining,
                        )?);
                    }
                }
                let next_scan_cursor = rows.last().map(|row| row.cursor.clone());
                let mut candidates = Vec::new();
                let mut row_faults = Vec::new();
                for row in rows {
                    let schedule_id = row.cursor.schedule_id.clone();
                    let schedule: Schedule = match serde_json::from_slice(&row.schedule_json) {
                        Ok(schedule) => schedule,
                        Err(error) => {
                            row_faults.push(ScheduleStoreRowFault {
                                schedule_id: Some(schedule_id),
                                occurrence_id: None,
                                kind: ScheduleStoreRowFaultKind::Deserialization,
                                detail: format!("refill schedule row: {error}"),
                            });
                            continue;
                        }
                    };
                    let projected_revision = i64::try_from(schedule.revision.0).unwrap_or(i64::MAX);
                    if schedule.schedule_id.to_string() != schedule_id
                        || schedule.phase != SchedulePhase::Active
                        || projected_revision != row.revision
                    {
                        row_faults.push(ScheduleStoreRowFault {
                            schedule_id: Some(schedule_id),
                            occurrence_id: None,
                            kind: ScheduleStoreRowFaultKind::Deserialization,
                            detail: "refill schedule SQL projection disagrees with typed row"
                                .to_string(),
                        });
                        continue;
                    }
                    let refill_at_utc = match utc_from_millis(row.cursor.refill_at_ms) {
                        Ok(time) => time,
                        Err(error) => {
                            row_faults.push(ScheduleStoreRowFault {
                                schedule_id: Some(schedule_id),
                                occurrence_id: None,
                                kind: ScheduleStoreRowFaultKind::Deserialization,
                                detail: format!("refill deadline: {error}"),
                            });
                            continue;
                        }
                    };
                    let (pending_occurrences, pending_faults, poisoned) =
                        read_pending_occurrences_for_refill(
                            &tx,
                            &row.cursor.schedule_id,
                            row.revision,
                        )?;
                    row_faults.extend(pending_faults);
                    // An incomplete Pending snapshot could create a duplicate
                    // due time under a fresh occurrence id. Report it and skip
                    // the whole candidate; the keyset cursor still advances.
                    if poisoned {
                        continue;
                    }
                    candidates.push(ScheduleRefillCandidate {
                        schedule,
                        pending_occurrences,
                        refill_at_utc,
                    });
                }
                tx.commit()?;
                Ok((
                    ScheduleRefillBatch {
                        store_now_utc,
                        candidates,
                        row_faults,
                    },
                    next_scan_cursor,
                ))
            })
            .await?;
        if advance_cursor {
            *self.refill_scan_cursor.lock().map_err(|_| {
                StoreError::Internal("schedule refill cursor mutex poisoned".to_string())
            })? = next_scan_cursor;
        }
        Ok(batch)
    }

    async fn claim_due_occurrences_impl(
        &self,
        request: ClaimDueRequest,
        executor_lease: ScheduleExecutorLease,
    ) -> Result<ClaimDueResult, StoreError> {
        let scan_after = self
            .claim_scan_cursor
            .lock()
            .map_err(|_| StoreError::Internal("schedule claim cursor mutex poisoned".to_string()))?
            .clone();
        let advance_cursor = request.limit > 0;
        let (result, next_scan_cursor) = self
            .with_conn(move |conn| {
                let tx = begin_immediate_transaction(conn)?;
                let store_now_ms = select_store_now_ms(&tx)?;
                let store_now_utc = utc_from_millis(store_now_ms)?;
                verify_executor_lease_in_txn(&tx, &executor_lease, store_now_ms)?;

                let limit = request.limit;
                if limit == 0 {
                    tx.commit()?;
                    return Ok((
                        ClaimDueResult {
                            store_now_utc,
                            transitions: Vec::new(),
                            row_faults: Vec::new(),
                        },
                        scan_after,
                    ));
                }
                let scan_limit = claim_scan_limit(limit);
                // Visit one bounded keyset page after the last row observed by
                // this store object. If the page reaches the end, fill the
                // remaining budget from the beginning through the prior cursor.
                // A poisoned row therefore advances the mechanical cursor rather
                // than becoming a permanent front-of-order wall.
                let mut candidates = read_claim_candidate_page_after(
                    &tx,
                    store_now_ms,
                    scan_after.as_ref(),
                    scan_limit,
                )?;
                if let Some(scan_after) = scan_after.as_ref() {
                    let remaining = scan_limit
                        .saturating_sub(i64::try_from(candidates.len()).unwrap_or(scan_limit));
                    if remaining > 0 {
                        candidates.extend(read_claim_candidate_page_through(
                            &tx,
                            store_now_ms,
                            scan_after,
                            remaining,
                        )?);
                    }
                }
                let next_scan_cursor = candidates.last().map(|row| row.cursor.clone());
                let mut occurrences = Vec::new();
                let mut row_faults = Vec::new();
                // Latest wins among overdue occurrences: what this scan
                // observes as the newest claim-eligible occurrence of each
                // schedule revision, read once per revision, and which
                // schedules' planning was owed when the scan began (their
                // refill time, as the candidate page read it before any
                // write of the scan, had come).
                let mut newest_due = NewestDueIndex::default();
                let mut newest_due_read = std::collections::BTreeMap::new();
                for candidate in candidates {
                    let occurrence_id = candidate.cursor.occurrence_id;
                    let schedule_id = candidate.schedule_id;
                    // Per-row tolerance: one poisoned row is reported and the
                    // keyset cursor still advances past it.
                    let schedule: Schedule = match serde_json::from_slice(&candidate.schedule_json)
                    {
                        Ok(schedule) => schedule,
                        Err(error) => {
                            row_faults.push(ScheduleStoreRowFault {
                                schedule_id: Some(schedule_id),
                                occurrence_id: Some(occurrence_id),
                                kind: ScheduleStoreRowFaultKind::Deserialization,
                                detail: format!("schedule row: {error}"),
                            });
                            continue;
                        }
                    };
                    if schedule.schedule_id.to_string() != schedule_id
                        || schedule.phase != SchedulePhase::Active
                    {
                        row_faults.push(ScheduleStoreRowFault {
                            schedule_id: Some(schedule_id),
                            occurrence_id: Some(occurrence_id),
                            kind: ScheduleStoreRowFaultKind::Deserialization,
                            detail: "claim schedule index disagrees with active row".into(),
                        });
                        continue;
                    }
                    match candidate
                        .schedule_refill_at_ms
                        .map(utc_from_millis)
                        .transpose()
                    {
                        Ok(Some(at)) if at <= store_now_utc => {
                            newest_due.observe_planning_owed(&schedule.schedule_id);
                        }
                        Ok(_) => {}
                        Err(error) => {
                            row_faults.push(ScheduleStoreRowFault {
                                schedule_id: Some(schedule_id),
                                occurrence_id: Some(occurrence_id),
                                kind: ScheduleStoreRowFaultKind::Deserialization,
                                detail: format!("claim refill deadline: {error}"),
                            });
                            continue;
                        }
                    }
                    let occurrence: Occurrence = match candidate.occurrence {
                        Ok(occurrence) => occurrence,
                        Err(error) => {
                            row_faults.push(ScheduleStoreRowFault {
                                schedule_id: Some(schedule_id),
                                occurrence_id: Some(occurrence_id),
                                kind: ScheduleStoreRowFaultKind::Deserialization,
                                detail: format!("occurrence row: {error}"),
                            });
                            continue;
                        }
                    };
                    occurrences.push(occurrence);
                }

                let mut transition_writes = Vec::new();
                let mut claimed_count = 0usize;
                // Latest wins: occurrences a first claim of this scan ended
                // for the claimed one. The scan's own copy of such a row is
                // older than what the transaction holds, so it is passed over.
                let mut ended_at_a_claim = std::collections::BTreeSet::new();
                for occurrence in occurrences {
                    if ended_at_a_claim.contains(&occurrence.occurrence_id) {
                        continue;
                    }
                    // What the row's receipt history proves about its earlier
                    // attempts' admission, read before the expiry below
                    // records its own receipt. A receipt row that does not
                    // decode is this row's typed fault.
                    let admission_evidence = match read_admission_evidence(&tx, &occurrence)? {
                        Ok(admission_evidence) => admission_evidence,
                        Err(fault) => {
                            row_faults.push(fault);
                            continue;
                        }
                    };
                    // Machine-owned due classification, tolerated per row: a
                    // refusal skips only this occurrence (typed fault) and the
                    // remaining rows still claim.
                    let action =
                        match occurrence.classify_due_action(store_now_utc, admission_evidence) {
                            Ok(action) => action,
                            Err(error) => {
                                row_faults.push(claim_row_fault(
                                    &occurrence,
                                    ScheduleStoreRowFaultKind::DueClassification,
                                    format!("due classification: {error}"),
                                ));
                                continue;
                            }
                        };
                    match action {
                        Some(OccurrenceDueAction::MisfireRequired) => {
                            match resolve_due_misfire_in_txn(&tx, &occurrence, store_now_utc)? {
                                Ok(write) => transition_writes.push(write),
                                Err(fault) => row_faults.push(fault),
                            }
                        }
                        Some(OccurrenceDueAction::ReclaimExhausted) => {
                            match resolve_reclaim_exhausted_in_txn(
                                &tx,
                                &occurrence,
                                admission_evidence,
                                store_now_utc,
                            )? {
                                Ok(write) => transition_writes.push(write),
                                Err(fault) => row_faults.push(fault),
                            }
                        }
                        Some(OccurrenceDueAction::ClaimEligible) => {
                            // Latest only, and the schedule's planning is
                            // owed: the newest passed due time may not be
                            // planned yet, so nothing of the schedule is
                            // claimed or ended by this scan. The scan after
                            // its refill takes it up.
                            if newest_due.holds_for_planning(&occurrence) {
                                continue;
                            }
                            // A later occurrence of the same schedule revision
                            // is due too: the occurrence authority ends this
                            // one for it where the schedule catches up for the
                            // latest only. It is not a claim, so the scan's
                            // limit does not count it.
                            if occurrence.overdue().is_latest_only() {
                                match observe_newest_due_in_txn(
                                    &tx,
                                    &occurrence,
                                    store_now_utc,
                                    store_now_ms,
                                    &mut newest_due,
                                    &mut newest_due_read,
                                )? {
                                    Ok(()) => {}
                                    Err(fault) => {
                                        row_faults.push(fault);
                                        continue;
                                    }
                                }
                            }
                            if let Some(later) = newest_due.later_due_for(&occurrence) {
                                match resolve_due_terminal_in_txn(
                                    &tx,
                                    &occurrence,
                                    occurrence
                                        .clone()
                                        .supersede_for_later_due(&later, store_now_utc),
                                    "latest wins",
                                )? {
                                    Ok(write) => transition_writes.push(write),
                                    Err(fault) => row_faults.push(fault),
                                }
                                continue;
                            }
                            if claimed_count >= limit {
                                continue;
                            }
                            // The first claim of an occurrence under latest
                            // only ends every older never-claimed occurrence
                            // of its revision that is still claim eligible:
                            // this scan's order is not the due order and it
                            // reads in pages, so an older one can be met
                            // after the newest. Then the claim states every
                            // due time its wake replaces, read inside this
                            // transaction. An older row that does not
                            // decode, or cannot be ended, leaves the number
                            // unknown: the newest is not claimed by this scan.
                            match end_older_for_first_claim_in_txn(
                                &tx,
                                &occurrence,
                                store_now_utc,
                                &mut transition_writes,
                                &mut ended_at_a_claim,
                            )? {
                                Ok(()) => {}
                                Err(fault) => {
                                    row_faults.push(fault);
                                    continue;
                                }
                            }
                            let replaced = match read_replaced_due_times_in_txn(&tx, &occurrence)? {
                                Ok(replaced) => replaced,
                                Err(fault) => {
                                    row_faults.push(fault);
                                    continue;
                                }
                            };
                            let write = claim_occurrence_for_sqlite(
                                occurrence,
                                &request,
                                store_now_utc,
                                admission_evidence,
                                replaced,
                            )?
                            .into_authorized_write();
                            write_occurrence_in_txn(&tx, write.occurrence())?;
                            transition_writes.push(write);
                            claimed_count += 1;
                        }
                        Some(OccurrenceDueAction::LeaseExpired) => {
                            if claimed_count >= limit {
                                continue;
                            }
                            let (mut mutator, receipt) = match expire_occurrence_lease_for_sqlite(
                                occurrence.clone(),
                                store_now_utc,
                            ) {
                                Ok(expired) => expired,
                                Err(error) => {
                                    row_faults.push(claim_row_fault(
                                        &occurrence,
                                        ScheduleStoreRowFaultKind::DueClassification,
                                        format!("lease expiry: {error}"),
                                    ));
                                    continue;
                                }
                            };
                            write_receipt_in_txn(&tx, &receipt)?;
                            let expired = mutator.occurrence().clone();
                            // The machine refuses the follow-up claim at the
                            // reclaim cap past the misfire deadline by design:
                            // the expired row then classifies as exhausted, and
                            // this scan resolves it with no fault. The evidence
                            // read above still holds, since the expiry's receipt
                            // is no dispatch evidence. Any other refusal is this
                            // row's typed fault, never a silent skip: the expiry
                            // stays committed and the row re-enters the scan on
                            // the next tick.
                            let claim_mutator = match claim_occurrence_for_sqlite(
                                expired,
                                &request,
                                store_now_utc,
                                admission_evidence,
                                // A reclaim is no first claim: the count stays.
                                None,
                            ) {
                                Ok(claimed_occurrence) => claimed_occurrence,
                                Err(error) => {
                                    let write = mutator.into_authorized_write();
                                    write_occurrence_in_txn(&tx, write.occurrence())?;
                                    let expired = write.occurrence().clone();
                                    transition_writes.push(write);
                                    match expired
                                        .classify_due_action(store_now_utc, admission_evidence)
                                    {
                                        Ok(Some(OccurrenceDueAction::ReclaimExhausted)) => {
                                            match resolve_reclaim_exhausted_in_txn(
                                                &tx,
                                                &expired,
                                                admission_evidence,
                                                store_now_utc,
                                            )? {
                                                Ok(write) => transition_writes.push(write),
                                                Err(fault) => row_faults.push(fault),
                                            }
                                        }
                                        _ => row_faults.push(claim_row_fault(
                                            &occurrence,
                                            ScheduleStoreRowFaultKind::DueClassification,
                                            format!("lease-expiry reclaim: {error}"),
                                        )),
                                    }
                                    continue;
                                }
                            };
                            mutator
                                .absorb_followup(claim_mutator)
                                .map_err(|error| StoreError::Internal(error.to_string()))?;
                            let write = mutator.into_authorized_write();
                            write_occurrence_in_txn(&tx, write.occurrence())?;
                            transition_writes.push(write);
                            claimed_count += 1;
                        }
                        // A due action this store does not know yet is this
                        // row's typed fault, never a silent skip.
                        Some(other) => row_faults.push(claim_row_fault(
                            &occurrence,
                            ScheduleStoreRowFaultKind::DueClassification,
                            format!("due classification: unsupported due action {other:?}"),
                        )),
                        None => {}
                    }
                }

                tx.commit()?;
                let transitions = transition_writes
                    .into_iter()
                    .map(AuthorizedOccurrenceWrite::into_transition_commit_after_store_commit)
                    .collect();
                Ok((
                    ClaimDueResult {
                        store_now_utc,
                        transitions,
                        row_faults,
                    },
                    next_scan_cursor,
                ))
            })
            .await?;
        if advance_cursor {
            *self.claim_scan_cursor.lock().map_err(|_| {
                StoreError::Internal("schedule claim cursor mutex poisoned".to_string())
            })? = next_scan_cursor;
        }
        Ok(result)
    }
}

#[async_trait]
impl ScheduleStore for SqliteScheduleStore {
    fn kind(&self) -> ScheduleStoreKind {
        ScheduleStoreKind::Sqlite
    }

    fn wake_mode(&self) -> ScheduleStoreWakeMode {
        ScheduleStoreWakeMode::BoundedPoll {
            max_interval: StdDuration::from_secs(5),
        }
    }

    async fn wait_for_durable_wake(&self) -> Result<(), ScheduleStoreError> {
        Err(ScheduleStoreError::DurableWakeUnsupported {
            backend: self.kind(),
        })
    }

    async fn acquire_executor_lease(
        &self,
        request: AcquireScheduleExecutorLeaseRequest,
    ) -> Result<AcquireScheduleExecutorLeaseOutcome, ScheduleStoreError> {
        if request.owner_id.trim().is_empty() || request.lease_duration.num_milliseconds() <= 0 {
            return Err(ScheduleStoreError::InvalidExecutorLease(
                "executor owner must be non-empty and lease duration must be at least 1ms".into(),
            ));
        }
        self.with_conn(move |conn| {
            let tx = begin_immediate_transaction(conn)?;
            let now_ms = select_store_now_ms(&tx)?;
            let row = read_executor_lease_row(&tx)?;
            validate_executor_lease_row_shape(&row)?;
            let active_owner = row.owner_id.clone();
            if let Some(current_owner) = active_owner.as_deref()
                && row.expires_at_ms.is_some_and(|expiry| expiry > now_ms)
            {
                let expires_at_utc = utc_from_millis(row.expires_at_ms.ok_or_else(|| {
                    StoreError::Internal("active executor lease omitted expiry".into())
                })?)?;
                let current_owner_id = current_owner.to_string();
                tx.commit()?;
                return Ok(AcquireScheduleExecutorLeaseOutcome::Busy {
                    current_owner_id,
                    expires_at_utc,
                });
            }
            let fencing_token = row.fencing_token.checked_add(1).ok_or_else(|| {
                StoreError::Internal("executor fencing token exhausted".into())
            })?;
            let lease_token = Uuid::now_v7();
            let owner_id = request.owner_id;
            let expires_at_ms = now_ms
                .checked_add(request.lease_duration.num_milliseconds())
                .ok_or_else(|| StoreError::Internal("executor lease expiry overflow".into()))?;
            tx.execute(
                "UPDATE schedule_executor_lease SET owner_id=?1, lease_token=?2, fencing_token=?3, acquired_at_ms=?4, expires_at_ms=?5 WHERE singleton=1",
                params![&owner_id, lease_token.to_string(), fencing_token, now_ms, expires_at_ms],
            )?;
            let lease = ScheduleExecutorLease::from_store_commit(
                owner_id,
                lease_token,
                u64::try_from(fencing_token).map_err(|_| {
                    StoreError::Internal("negative executor fencing token".into())
                })?,
                utc_from_millis(now_ms)?,
                utc_from_millis(expires_at_ms)?,
            );
            tx.commit()?;
            Ok(AcquireScheduleExecutorLeaseOutcome::Acquired(lease))
        })
        .await
        .map_err(into_schedule_store_error)
    }

    async fn renew_executor_lease(
        &self,
        request: RenewScheduleExecutorLeaseRequest,
    ) -> Result<RenewScheduleExecutorLeaseOutcome, ScheduleStoreError> {
        if request.lease_duration.num_milliseconds() <= 0 {
            return Err(ScheduleStoreError::InvalidExecutorLease(
                "executor lease duration must be at least 1ms".into(),
            ));
        }
        self.with_conn(move |conn| {
            let tx = begin_immediate_transaction(conn)?;
            let now_ms = select_store_now_ms(&tx)?;
            match verify_executor_lease_in_txn(&tx, &request.lease, now_ms) {
                Ok(()) => {}
                Err(StoreError::ScheduleExecutorLeaseStale) => {
                    tx.commit()?;
                    return Ok(RenewScheduleExecutorLeaseOutcome::Stale);
                }
                Err(error) => return Err(error),
            }
            let expires_at_ms = now_ms
                .checked_add(request.lease_duration.num_milliseconds())
                .ok_or_else(|| StoreError::Internal("executor lease expiry overflow".into()))?;
            tx.execute(
                "UPDATE schedule_executor_lease SET expires_at_ms=?1 WHERE singleton=1",
                params![expires_at_ms],
            )?;
            let renewed = ScheduleExecutorLease::from_store_commit(
                request.lease.owner_id().to_string(),
                request.lease.lease_token(),
                request.lease.fencing_token(),
                request.lease.acquired_at_utc(),
                utc_from_millis(expires_at_ms)?,
            );
            tx.commit()?;
            Ok(RenewScheduleExecutorLeaseOutcome::Renewed(renewed))
        })
        .await
        .map_err(into_schedule_store_error)
    }

    async fn release_executor_lease(
        &self,
        lease: ScheduleExecutorLease,
    ) -> Result<(), ScheduleStoreError> {
        self.with_conn(move |conn| {
            let Ok(fencing_token) = i64::try_from(lease.fencing_token()) else {
                return Ok(());
            };
            let tx = begin_immediate_transaction(conn)?;
            tx.execute(
                "UPDATE schedule_executor_lease SET owner_id=NULL, lease_token=NULL, acquired_at_ms=NULL, expires_at_ms=NULL WHERE singleton=1 AND owner_id=?1 AND lease_token=?2 AND fencing_token=?3 AND acquired_at_ms=?4 AND expires_at_ms=?5",
                params![
                    lease.owner_id(),
                    lease.lease_token().to_string(),
                    fencing_token,
                    millis(lease.acquired_at_utc()),
                    millis(lease.expires_at_utc()),
                ],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
        .map_err(into_schedule_store_error)
    }

    async fn observe_executor_lease(
        &self,
    ) -> Result<ScheduleExecutorLeaseObservation, ScheduleStoreError> {
        self.with_conn(move |conn| {
            let tx = conn.transaction()?;
            let now_ms = select_store_now_ms(&tx)?;
            let row = read_executor_lease_row(&tx)?;
            validate_executor_lease_row_shape(&row)?;
            let active = if row.expires_at_ms.is_some_and(|expiry| expiry > now_ms) {
                Some(ActiveScheduleExecutor {
                    owner_id: row.owner_id.ok_or_else(|| {
                        StoreError::Internal("active executor lease omitted owner".into())
                    })?,
                    fencing_token: u64::try_from(row.fencing_token).map_err(|_| {
                        StoreError::Internal("negative executor fencing token".into())
                    })?,
                    acquired_at_utc: utc_from_millis(row.acquired_at_ms.ok_or_else(|| {
                        StoreError::Internal(
                            "active executor lease omitted acquisition time".into(),
                        )
                    })?)?,
                    expires_at_utc: utc_from_millis(row.expires_at_ms.ok_or_else(|| {
                        StoreError::Internal("active executor lease omitted expiry".into())
                    })?)?,
                })
            } else {
                None
            };
            tx.commit()?;
            Ok(ScheduleExecutorLeaseObservation {
                store_now_utc: utc_from_millis(now_ms)?,
                active,
            })
        })
        .await
        .map_err(into_schedule_store_error)
    }

    async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, ScheduleStoreError> {
        self.with_conn(move |conn| utc_from_millis(select_store_now_ms(conn)?))
            .await
            .map_err(into_schedule_store_error)
    }

    async fn next_action_time_utc(&self) -> Result<ScheduleStoreActionTime, ScheduleStoreError> {
        self.with_conn(move |conn| {
            let (now, occurrence, refill) =
                conn.query_row(NEXT_ACTION_TIME_SQL.as_str(), [], |row| {
                    Ok((
                        row.get(0)?,
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                    ))
                })?;
            Ok(ScheduleStoreActionTime::from_heads(
                utc_from_millis(now)?,
                occurrence.map(utc_from_millis).transpose()?,
                refill.map(utc_from_millis).transpose()?,
            ))
        })
        .await
        .map_err(into_schedule_store_error)
    }

    async fn read_due_refill_candidates(
        &self,
        limit: usize,
    ) -> Result<ScheduleRefillBatch, ScheduleStoreError> {
        self.read_due_refill_candidates_impl(limit)
            .await
            .map_err(into_schedule_store_error)
    }

    async fn commit_schedule_write(
        &self,
        write: AuthorizedScheduleWrite,
    ) -> Result<ScheduleTransitionCommit, ScheduleStoreError> {
        self.commit_schedule_write_impl(write)
            .await
            .map_err(into_schedule_store_error)?
            .map_err(RefusedWrite::into_schedule_store_error)
    }

    async fn get_schedule(
        &self,
        schedule_id: &meerkat_schedule::ScheduleId,
    ) -> Result<Option<Schedule>, ScheduleStoreError> {
        self.get_schedule_impl(schedule_id)
            .await
            .map_err(into_schedule_store_error)
    }

    async fn list_schedules(
        &self,
        filter: ScheduleFilter,
    ) -> Result<Vec<Schedule>, ScheduleStoreError> {
        self.list_schedules_impl(filter)
            .await
            .map_err(into_schedule_store_error)
    }

    async fn list_schedules_with_row_faults(
        &self,
        filter: ScheduleFilter,
    ) -> Result<(Vec<Schedule>, Vec<ScheduleStoreRowFault>), ScheduleStoreError> {
        self.list_schedules_with_row_faults_impl(filter)
            .await
            .map_err(into_schedule_store_error)
    }

    async fn commit_occurrence_write(
        &self,
        write: AuthorizedOccurrenceWrite,
    ) -> Result<OccurrenceTransitionCommit, ScheduleStoreError> {
        self.commit_occurrence_write_impl(write)
            .await
            .map_err(into_schedule_store_error)?
            .map_err(RefusedWrite::into_schedule_store_error)
    }

    async fn commit_occurrence_writes(
        &self,
        writes: Vec<AuthorizedOccurrenceWrite>,
    ) -> Result<Vec<OccurrenceTransitionCommit>, ScheduleStoreError> {
        self.commit_occurrence_writes_impl(writes)
            .await
            .map_err(into_schedule_store_error)?
            .map_err(RefusedWrite::into_schedule_store_error)
    }

    async fn commit_schedule_mutation(
        &self,
        schedule: AuthorizedScheduleWrite,
        occurrences: Vec<AuthorizedOccurrenceWrite>,
    ) -> Result<ScheduleMutationCommit, ScheduleStoreError> {
        self.commit_schedule_mutation_impl(
            schedule,
            None,
            occurrences,
            ScheduleRefillDeadlineProjection::Derive,
        )
        .await
        .map_err(into_schedule_store_error)?
        .map_err(RefusedWrite::into_schedule_store_error)
    }

    async fn commit_wait_timer_retirement(
        &self,
        schedule: AuthorizedScheduleWrite,
        evidence: meerkat_schedule::WaitTimerEvidence,
    ) -> Result<ScheduleMutationCommit, ScheduleStoreError> {
        self.commit_schedule_mutation_impl(
            schedule,
            Some(evidence),
            Vec::new(),
            ScheduleRefillDeadlineProjection::Derive,
        )
        .await
        .map_err(into_schedule_store_error)?
        .map_err(RefusedWrite::into_schedule_store_error)
    }

    async fn commit_schedule_refill(
        &self,
        schedule: AuthorizedScheduleWrite,
        occurrences: Vec<AuthorizedOccurrenceWrite>,
        next_refill_at_utc: Option<DateTime<Utc>>,
    ) -> Result<ScheduleMutationCommit, ScheduleStoreError> {
        self.commit_schedule_mutation_impl(
            schedule,
            None,
            occurrences,
            ScheduleRefillDeadlineProjection::Exact(next_refill_at_utc),
        )
        .await
        .map_err(into_schedule_store_error)?
        .map_err(RefusedWrite::into_schedule_store_error)
    }

    async fn record_refill_deadline_if_current(
        &self,
        schedule_id: &meerkat_schedule::ScheduleId,
        expected_revision: meerkat_schedule::ScheduleRevision,
        expected_refill_at_utc: DateTime<Utc>,
        next_refill_at_utc: Option<DateTime<Utc>>,
    ) -> Result<(), ScheduleStoreError> {
        let schedule_id_for_write = schedule_id.clone();
        let updated = self
            .with_conn(move |conn| {
                let changed = conn.execute(
                    r"
                    UPDATE schedule_schedules
                    SET next_refill_at_ms = ?1
                    WHERE schedule_id = ?2
                      AND phase = 'active'
                      AND revision = ?3
                      AND next_refill_at_ms = ?4
                    ",
                    params![
                        next_refill_at_utc.map(millis),
                        schedule_id_for_write.to_string(),
                        i64::try_from(expected_revision.0).unwrap_or(i64::MAX),
                        millis(expected_refill_at_utc),
                    ],
                )?;
                Ok(changed == 1)
            })
            .await
            .map_err(into_schedule_store_error)?;
        if !updated {
            return Err(ScheduleStoreError::Concurrency(format!(
                "schedule {schedule_id} refill token changed"
            )));
        }
        Ok(())
    }

    async fn get_occurrence(
        &self,
        occurrence_id: &meerkat_schedule::OccurrenceId,
    ) -> Result<Option<Occurrence>, ScheduleStoreError> {
        self.get_occurrence_impl(occurrence_id)
            .await
            .map_err(into_schedule_store_error)
    }

    async fn list_occurrences(
        &self,
        filter: OccurrenceFilter,
    ) -> Result<Vec<Occurrence>, ScheduleStoreError> {
        self.list_occurrences_impl(filter)
            .await
            .map_err(into_schedule_store_error)
    }

    async fn list_receipts(
        &self,
        occurrence_id: &meerkat_schedule::OccurrenceId,
    ) -> Result<Vec<DeliveryReceipt>, ScheduleStoreError> {
        self.list_receipts_impl(occurrence_id)
            .await
            .map_err(into_schedule_store_error)
    }

    async fn admission_evidence(
        &self,
        occurrence: &Occurrence,
    ) -> Result<AdmissionEvidence, ScheduleStoreError> {
        let occurrence = occurrence.clone();
        self.with_conn(move |conn| read_dispatch_history(conn, &occurrence))
            .await
            .map_err(into_schedule_store_error)
    }

    async fn claim_due_occurrences(
        &self,
        lease: &ScheduleExecutorLease,
        request: ClaimDueRequest,
    ) -> Result<ClaimDueResult, ScheduleStoreError> {
        self.claim_due_occurrences_impl(request, lease.clone())
            .await
            .map_err(into_schedule_store_error)
    }

    async fn renew_occurrence_lease_if_current(
        &self,
        request: RenewOccurrenceLeaseRequest,
    ) -> Result<RenewOccurrenceLeaseResult, ScheduleStoreError> {
        self.with_conn(move |conn| {
            let tx = begin_immediate_transaction(conn)?;
            let store_now_utc = utc_from_millis(select_store_now_ms(&tx)?)?;
            let Some(current) = read_occurrence(&tx, &request.occurrence_id)? else {
                tx.commit()?;
                return Ok(RenewOccurrenceLeaseResult {
                    store_now_utc,
                    outcome: RenewOccurrenceLeaseOutcome::StaleClaim,
                });
            };
            if current.attempt_count != request.expected_attempt
                || current.claim_token() != Some(request.claim_token)
                || current.claimed_by.as_deref() != Some(request.expected_owner_id.as_str())
            {
                tx.commit()?;
                return Ok(RenewOccurrenceLeaseResult {
                    store_now_utc,
                    outcome: RenewOccurrenceLeaseOutcome::StaleClaim,
                });
            }

            let renewed_write = current
                .apply(OccurrenceLifecycleInput::RenewLease {
                    claim_token: request.claim_token,
                    lease_expires_at_utc: store_now_utc + request.lease_duration,
                    at_utc: store_now_utc,
                })
                .map_err(|error: OccurrenceLifecycleError| StoreError::Internal(error.to_string()))?
                .into_authorized_write();
            write_occurrence_in_txn(&tx, renewed_write.occurrence())?;
            tx.commit()?;
            Ok(RenewOccurrenceLeaseResult {
                store_now_utc,
                outcome: RenewOccurrenceLeaseOutcome::Renewed(
                    renewed_write.into_transition_commit_after_store_commit(),
                ),
            })
        })
        .await
        .map_err(into_schedule_store_error)
    }

    async fn transition_occurrence_if_current(
        &self,
        occurrence_id: &OccurrenceId,
        expected_attempt: u32,
        expected_claim_token: Option<Uuid>,
        transition: OccurrenceLifecycleInput,
    ) -> Result<Option<OccurrenceTransitionCommit>, ScheduleStoreError> {
        self.commit_claimed_transition(
            occurrence_id,
            expected_attempt,
            expected_claim_token,
            OccurrenceStoreTransition::Apply(transition),
        )
        .await
    }

    async fn transition_occurrence_with_receipt_if_current(
        &self,
        occurrence_id: &OccurrenceId,
        expected_attempt: u32,
        expected_claim_token: Option<Uuid>,
        transition: OccurrenceLifecycleInput,
        runtime_outcome: Option<RuntimeDeliveryOutcome>,
    ) -> Result<Option<OccurrenceTransitionCommit>, ScheduleStoreError> {
        self.commit_claimed_transition(
            occurrence_id,
            expected_attempt,
            expected_claim_token,
            OccurrenceStoreTransition::WithReceipt(transition, runtime_outcome),
        )
        .await
    }

    async fn skip_occurrence_for_condition_if_current(
        &self,
        occurrence_id: &OccurrenceId,
        expected_attempt: u32,
        expected_claim_token: Option<Uuid>,
        detail: Option<String>,
        at_utc: DateTime<Utc>,
    ) -> Result<Option<OccurrenceTransitionCommit>, ScheduleStoreError> {
        self.commit_claimed_transition(
            occurrence_id,
            expected_attempt,
            expected_claim_token,
            OccurrenceStoreTransition::ConditionNotMet { detail, at_utc },
        )
        .await
    }
}

fn reject_standalone_supersession_write(write: &AuthorizedScheduleWrite) -> Result<(), StoreError> {
    if write.has_pending_supersession() {
        return Err(StoreError::Internal(
            "generated schedule supersession requires atomic schedule mutation".into(),
        ));
    }
    Ok(())
}

fn read_schedule_in_txn(
    tx: &rusqlite::Transaction<'_>,
    schedule_id: &meerkat_schedule::ScheduleId,
) -> Result<Option<Schedule>, StoreError> {
    tx.query_row(
        "SELECT schedule_json FROM schedule_schedules WHERE schedule_id = ?1",
        params![schedule_id.to_string()],
        |row| Ok(row.get::<_, JsonColumnBytes>(0)?.into_bytes()),
    )
    .optional()?
    .map(|bytes| serde_json::from_slice(&bytes).map_err(StoreError::Serialization))
    .transpose()
}

struct ExecutorLeaseRow {
    owner_id: Option<String>,
    lease_token: Option<String>,
    fencing_token: i64,
    acquired_at_ms: Option<i64>,
    expires_at_ms: Option<i64>,
}

fn read_executor_lease_row(tx: &Transaction<'_>) -> Result<ExecutorLeaseRow, StoreError> {
    tx.query_row(
        "SELECT owner_id, lease_token, fencing_token, acquired_at_ms, expires_at_ms FROM schedule_executor_lease WHERE singleton=1",
        [],
        |row| {
            Ok(ExecutorLeaseRow {
                owner_id: row.get(0)?,
                lease_token: row.get(1)?,
                fencing_token: row.get(2)?,
                acquired_at_ms: row.get(3)?,
                expires_at_ms: row.get(4)?,
            })
        },
    )
    .map_err(StoreError::from)
}

fn validate_executor_lease_row_shape(row: &ExecutorLeaseRow) -> Result<(), StoreError> {
    let fields = [
        row.owner_id.is_some(),
        row.lease_token.is_some(),
        row.acquired_at_ms.is_some(),
        row.expires_at_ms.is_some(),
    ];
    if !(fields.iter().all(|present| *present) || fields.iter().all(|present| !*present)) {
        return Err(StoreError::Internal(
            "schedule executor lease row is partially populated".into(),
        ));
    }
    if row.fencing_token < 0 {
        return Err(StoreError::Internal(
            "schedule executor lease row has a negative fencing token".into(),
        ));
    }
    if let Some(owner_id) = row.owner_id.as_deref() {
        if owner_id.trim().is_empty() {
            return Err(StoreError::Internal(
                "schedule executor lease row has an empty owner".into(),
            ));
        }
        row.lease_token
            .as_deref()
            .and_then(|token| Uuid::parse_str(token).ok())
            .ok_or_else(|| {
                StoreError::Internal("schedule executor lease row has an invalid token".into())
            })?;
        let acquired_at_ms = row.acquired_at_ms.ok_or_else(|| {
            StoreError::Internal("schedule executor lease row omitted acquisition time".into())
        })?;
        let expires_at_ms = row.expires_at_ms.ok_or_else(|| {
            StoreError::Internal("schedule executor lease row omitted expiry".into())
        })?;
        if acquired_at_ms >= expires_at_ms {
            return Err(StoreError::Internal(
                "schedule executor lease row has a non-positive validity interval".into(),
            ));
        }
    }
    Ok(())
}

fn verify_executor_lease_in_txn(
    tx: &Transaction<'_>,
    lease: &ScheduleExecutorLease,
    store_now_ms: i64,
) -> Result<(), StoreError> {
    let row = read_executor_lease_row(tx)?;
    validate_executor_lease_row_shape(&row)?;
    let matches = row.owner_id.as_deref() == Some(lease.owner_id())
        && row.lease_token.as_deref() == Some(lease.lease_token().to_string().as_str())
        && u64::try_from(row.fencing_token).ok() == Some(lease.fencing_token())
        && row.acquired_at_ms == Some(millis(lease.acquired_at_utc()))
        && row.expires_at_ms == Some(millis(lease.expires_at_utc()))
        && row
            .expires_at_ms
            .is_some_and(|expiry| expiry > store_now_ms);
    if !matches {
        return Err(StoreError::ScheduleExecutorLeaseStale);
    }
    Ok(())
}

fn read_occurrence(
    conn: &Connection,
    occurrence_id: &OccurrenceId,
) -> Result<Option<Occurrence>, StoreError> {
    conn.query_row(
        select_occurrences!("FROM schedule_occurrences o WHERE occurrence_id = ?1"),
        params![occurrence_id.to_string()],
        |row| Ok(indexed_occurrence(row)),
    )
    .optional()?
    .transpose()
}

/// The authorized schedule write's own prior check, inside the write's
/// transaction: `Some` when the schedule the write was made from is no
/// longer the schedule the store holds.
fn verify_authorized_schedule_write_in_txn(
    tx: &rusqlite::Transaction<'_>,
    write: &AuthorizedScheduleWrite,
) -> Result<Option<RefusedWrite>, StoreError> {
    let current = read_schedule_in_txn(tx, write.schedule_id())?;
    Ok(write
        .precondition()
        .check_current(current.as_ref())
        .err()
        .map(RefusedWrite))
}

/// A write the store refuses because its own prior check fails, or because
/// of the store's rule on new occurrences. The check is the authorized
/// write's precondition: the schedule or the occurrence the write was made
/// from is no longer what the store holds (another writer's commit came
/// first), a row is held where the write expects none, or none where it
/// expects one. The check answers the same way when it cannot compare, that
/// is when it cannot make the fingerprint of the held row; that answer is
/// carried here too and not told apart, as on the in-memory store, which
/// answers every refusal of the check as one class. The rule is one
/// occurrence per schedule revision and due time (see
/// `meerkat_schedule::ScheduleStore`). The trait answers the carrier as
/// `ScheduleStoreError::Concurrency` with this text. It is carried beside
/// `StoreError`, which has no such class, and the transaction that found it
/// is dropped, so nothing of the call is written.
#[derive(Debug)]
struct RefusedWrite(String);

impl RefusedWrite {
    fn into_schedule_store_error(self) -> ScheduleStoreError {
        ScheduleStoreError::Concurrency(self.0)
    }
}

/// An occurrence's schedule, schedule revision and due time in milliseconds.
type OccurrenceDueKey = (String, i64, i64);

/// Reads through `schedule_occurrences_schedule_idx` (schedule, due time),
/// an index of every schema version this store opens: the rows of one
/// schedule and one due time, however many occurrences the schedule holds.
const OCCURRENCES_AT_DUE_TIME_SQL: &str = select_occurrences!(
    r"
FROM schedule_occurrences o INDEXED BY schedule_occurrences_schedule_idx
WHERE schedule_id = ?1
  AND due_at_ms = ?2
  AND schedule_revision <= ?3"
);

/// Check the write's own prior, then the due time of a new occurrence.
/// Earlier revisions can have started delivery since planning, even if
/// they have already ended by the time this transaction reads them.
fn verify_occurrence_write_in_txn(
    tx: &rusqlite::Transaction<'_>,
    write: &AuthorizedOccurrenceWrite,
    new_in_batch: &mut std::collections::BTreeSet<OccurrenceDueKey>,
) -> Result<Option<RefusedWrite>, StoreError> {
    let current = read_occurrence(tx, write.occurrence_id())?;
    if let Err(lost_precondition) = write.precondition().check_current(current.as_ref()) {
        return Ok(Some(RefusedWrite(lost_precondition)));
    }
    if write.precondition().needs_dispatch_schedule() {
        let owner = read_schedule_in_txn(tx, &write.occurrence().schedule_id)?;
        if let Err(reason) = write.precondition().check_dispatch_schedule(owner.as_ref()) {
            return Ok(Some(RefusedWrite(reason)));
        }
    }
    if current.is_some() {
        return Ok(None);
    }
    let occurrence = write.occurrence();
    let key: OccurrenceDueKey = (
        occurrence.schedule_id.to_string(),
        i64::try_from(occurrence.schedule_revision.0).unwrap_or(i64::MAX),
        millis(occurrence.due_at_utc),
    );
    let mut stmt = tx.prepare_cached(OCCURRENCES_AT_DUE_TIME_SQL)?;
    let mut held = None;
    for row in stmt.query_and_then(params![key.0, key.2, key.1], indexed_occurrence)? {
        let row = row?;
        let evidence = if row.needs_dispatch_history(occurrence.schedule_revision) {
            read_dispatch_history(tx, &row)?
        } else {
            AdmissionEvidence::None
        };
        if write.due_time_taken_by(&row, evidence) {
            held = Some(row.occurrence_id.to_string());
            break;
        }
    }
    let held = match held {
        Some(held) => Some(held),
        None if new_in_batch.contains(&key) => {
            Some("another new occurrence of this write".to_string())
        }
        None => None,
    };
    if let Some(held) = held {
        return Ok(Some(RefusedWrite(format!(
            "schedule {} already has an occurrence due at {} ({held}), \
             refusing another ({}) under revision {}",
            occurrence.schedule_id,
            occurrence.due_at_utc.to_rfc3339(),
            occurrence.occurrence_id,
            occurrence.schedule_revision.0
        ))));
    }
    new_in_batch.insert(key);
    Ok(None)
}

fn write_schedule_in_txn(
    tx: &rusqlite::Transaction<'_>,
    schedule: &Schedule,
) -> Result<(), StoreError> {
    schedule
        .validate_machine_projection()
        .map_err(StoreError::Internal)?;
    let schedule_json = serde_json::to_vec(schedule)?;
    tx.execute(
        r"
        INSERT INTO schedule_schedules (
            schedule_id,
            phase,
            revision,
            created_at_ms,
            updated_at_ms,
            next_occurrence_ordinal,
            planning_cursor_at_ms,
            next_refill_at_ms,
            schedule_json
        ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7,
            CASE
                WHEN ?2 = 'active'
                THEN CAST((julianday('now') - 2440587.5) * 86400000.0 AS INTEGER)
                ELSE NULL
            END,
            ?8
        )
        ON CONFLICT(schedule_id) DO UPDATE SET
            phase = excluded.phase,
            revision = excluded.revision,
            created_at_ms = excluded.created_at_ms,
            updated_at_ms = excluded.updated_at_ms,
            next_occurrence_ordinal = excluded.next_occurrence_ordinal,
            planning_cursor_at_ms = excluded.planning_cursor_at_ms,
            next_refill_at_ms = CASE
                WHEN excluded.phase <> 'active' THEN NULL
                WHEN schedule_schedules.phase <> 'active'
                  OR schedule_schedules.revision <> excluded.revision
                    THEN CAST((julianday('now') - 2440587.5) * 86400000.0 AS INTEGER)
                ELSE schedule_schedules.next_refill_at_ms
            END,
            schedule_json = excluded.schedule_json
        ",
        params![
            schedule.schedule_id.to_string(),
            schedule_phase_label(schedule.phase),
            i64::try_from(schedule.revision.0).unwrap_or(i64::MAX),
            millis(schedule.config.created_at_utc),
            millis(schedule.config.updated_at_utc),
            i64::try_from(schedule.next_occurrence_ordinal.0).unwrap_or(i64::MAX),
            schedule.planning_cursor_utc.map(millis),
            schedule_json,
        ],
    )?;
    Ok(())
}

fn set_schedule_refill_deadline_in_txn(
    tx: &rusqlite::Transaction<'_>,
    schedule: &Schedule,
    next_refill_at_utc: Option<DateTime<Utc>>,
) -> Result<(), StoreError> {
    let next_refill_at_ms = if schedule.phase == SchedulePhase::Active {
        next_refill_at_utc.map(millis)
    } else {
        None
    };
    let changed = tx.execute(
        r"
        UPDATE schedule_schedules
        SET next_refill_at_ms = ?1
        WHERE schedule_id = ?2 AND revision = ?3
        ",
        params![
            next_refill_at_ms,
            schedule.schedule_id.to_string(),
            i64::try_from(schedule.revision.0).unwrap_or(i64::MAX),
        ],
    )?;
    if changed != 1 {
        return Err(StoreError::Internal(format!(
            "schedule {} changed while recording refill deadline",
            schedule.schedule_id
        )));
    }
    Ok(())
}

fn write_occurrence_in_txn(
    tx: &rusqlite::Transaction<'_>,
    occurrence: &Occurrence,
) -> Result<(), StoreError> {
    occurrence
        .validate_machine_projection()
        .map_err(StoreError::Internal)?;
    let occurrence_json = serde_json::to_vec(occurrence)?;
    let index = OccurrenceColumns::project(occurrence)?;
    tx.execute(
        r"
        INSERT INTO schedule_occurrences (
            occurrence_id,
            schedule_id,
            phase,
            schedule_revision,
            occurrence_ordinal,
            due_at_ms,
            lease_expires_at_ms,
            action_at_ms,
            occurrence_json
        ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7,
            CASE
                WHEN (
                    SELECT phase FROM schedule_schedules WHERE schedule_id = ?2
                ) = 'active'
                THEN ?9
                ELSE NULL
            END,
            ?8
        )
        ON CONFLICT(occurrence_id) DO UPDATE SET
            schedule_id = excluded.schedule_id,
            phase = excluded.phase,
            schedule_revision = excluded.schedule_revision,
            occurrence_ordinal = excluded.occurrence_ordinal,
            due_at_ms = excluded.due_at_ms,
            lease_expires_at_ms = excluded.lease_expires_at_ms,
            action_at_ms = excluded.action_at_ms,
            occurrence_json = excluded.occurrence_json
        ",
        params![
            index.occurrence_id,
            index.schedule_id,
            index.phase,
            index.revision,
            index.ordinal,
            index.due_at_ms,
            index.lease_expires_at_ms,
            occurrence_json,
            occurrence.next_action_at_utc().map(millis),
        ],
    )?;
    Ok(())
}

fn claim_row_fault(
    occurrence: &Occurrence,
    kind: ScheduleStoreRowFaultKind,
    detail: String,
) -> ScheduleStoreRowFault {
    ScheduleStoreRowFault {
        schedule_id: Some(occurrence.schedule_id.to_string()),
        occurrence_id: Some(occurrence.occurrence_id.to_string()),
        kind,
        detail,
    }
}

/// Bound the amount of JSON/machine work performed while holding the claim
/// writer transaction. The budget deliberately exceeds the requested claim
/// count so a small number of poisoned or misfired rows cannot hide healthy
/// neighbors, but has an absolute ceiling so accumulated degraded state
/// cannot starve lease renewals.
fn claim_scan_limit(claim_limit: usize) -> i64 {
    let budget = claim_limit.saturating_mul(4).clamp(64, 4096);
    i64::try_from(budget).unwrap_or(4096)
}

fn claim_candidate_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ClaimCandidateRow> {
    let action_at_ms = row.get(8)?;
    Ok(ClaimCandidateRow {
        cursor: ClaimScanCursor {
            occurrence_id: row.get(1)?,
            action_at_ms,
            due_at_ms: row.get(6)?,
            schedule_revision: row.get(4)?,
            occurrence_ordinal: row.get(5)?,
        },
        schedule_id: row.get(2)?,
        occurrence: indexed_occurrence(row).and_then(|occurrence| {
            if occurrence.next_action_at_utc().map(millis) != Some(action_at_ms) {
                return Err(StoreError::Internal(
                    "occurrence wake disagrees with active row".into(),
                ));
            }
            Ok(occurrence)
        }),
        schedule_json: row.get::<_, JsonColumnBytes>(9)?.into_bytes(),
        schedule_refill_at_ms: row.get(10)?,
    })
}

fn collect_claim_candidates<F>(
    rows: rusqlite::MappedRows<'_, F>,
) -> Result<Vec<ClaimCandidateRow>, StoreError>
where
    F: FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<ClaimCandidateRow>,
{
    let mut candidates = Vec::new();
    for row in rows {
        candidates.push(row?);
    }
    Ok(candidates)
}

fn refill_candidate_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RefillCandidateRow> {
    Ok(RefillCandidateRow {
        cursor: RefillScanCursor {
            schedule_id: row.get(0)?,
            refill_at_ms: row.get(3)?,
        },
        revision: row.get(1)?,
        schedule_json: row.get::<_, JsonColumnBytes>(2)?.into_bytes(),
    })
}

fn collect_refill_candidate_rows<F>(
    rows: rusqlite::MappedRows<'_, F>,
) -> Result<Vec<RefillCandidateRow>, StoreError>
where
    F: FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<RefillCandidateRow>,
{
    let mut candidates = Vec::new();
    for row in rows {
        candidates.push(row?);
    }
    Ok(candidates)
}

fn read_refill_candidate_page_after(
    tx: &Transaction<'_>,
    store_now_ms: i64,
    after: Option<&RefillScanCursor>,
    limit: i64,
) -> Result<Vec<RefillCandidateRow>, StoreError> {
    if let Some(after) = after {
        let mut stmt = tx.prepare(REFILL_CANDIDATE_PAGE_AFTER_SQL)?;
        let rows = stmt.query_map(
            params![
                store_now_ms,
                after.refill_at_ms,
                after.schedule_id.as_str(),
                limit,
            ],
            refill_candidate_from_row,
        )?;
        collect_refill_candidate_rows(rows)
    } else {
        let mut stmt = tx.prepare(REFILL_CANDIDATE_PAGE_START_SQL)?;
        let rows = stmt.query_map(params![store_now_ms, limit], refill_candidate_from_row)?;
        collect_refill_candidate_rows(rows)
    }
}

fn read_refill_candidate_page_through(
    tx: &Transaction<'_>,
    store_now_ms: i64,
    through: &RefillScanCursor,
    limit: i64,
) -> Result<Vec<RefillCandidateRow>, StoreError> {
    let mut stmt = tx.prepare(REFILL_CANDIDATE_PAGE_THROUGH_SQL)?;
    let rows = stmt.query_map(
        params![
            store_now_ms,
            through.refill_at_ms,
            through.schedule_id.as_str(),
            limit,
        ],
        refill_candidate_from_row,
    )?;
    collect_refill_candidate_rows(rows)
}

fn read_pending_occurrences_for_refill(
    tx: &Transaction<'_>,
    schedule_id: &str,
    revision: i64,
) -> Result<(Vec<Occurrence>, Vec<ScheduleStoreRowFault>, bool), StoreError> {
    let mut stmt = tx.prepare(REFILL_PENDING_OCCURRENCES_SQL)?;
    let rows = stmt.query_map(params![schedule_id, revision], |row| {
        Ok((row.get::<_, String>(1)?, indexed_occurrence(row)))
    })?;
    let mut occurrences = Vec::new();
    let mut row_faults = Vec::new();
    let mut poisoned = false;
    for row in rows {
        let (occurrence_id, occurrence) = row?;
        match occurrence {
            Ok(occurrence) => occurrences.push(occurrence),
            Err(error) => {
                poisoned = true;
                row_faults.push(ScheduleStoreRowFault {
                    schedule_id: Some(schedule_id.to_string()),
                    occurrence_id: Some(occurrence_id),
                    kind: ScheduleStoreRowFaultKind::Deserialization,
                    detail: format!("refill pending row: {error}"),
                });
            }
        }
    }
    Ok((occurrences, row_faults, poisoned))
}

fn read_claim_candidate_page_after(
    tx: &Transaction<'_>,
    store_now_ms: i64,
    after: Option<&ClaimScanCursor>,
    limit: i64,
) -> Result<Vec<ClaimCandidateRow>, StoreError> {
    if let Some(after) = after {
        let mut stmt = tx.prepare(CLAIM_CANDIDATE_PAGE_AFTER_SQL)?;
        let rows = stmt.query_map(
            params![
                store_now_ms,
                after.action_at_ms,
                after.due_at_ms,
                after.schedule_revision,
                after.occurrence_ordinal,
                after.occurrence_id.as_str(),
                limit,
            ],
            claim_candidate_from_row,
        )?;
        collect_claim_candidates(rows)
    } else {
        let mut stmt = tx.prepare(CLAIM_CANDIDATE_PAGE_START_SQL)?;
        let rows = stmt.query_map(params![store_now_ms, limit], claim_candidate_from_row)?;
        collect_claim_candidates(rows)
    }
}

fn read_claim_candidate_page_through(
    tx: &Transaction<'_>,
    store_now_ms: i64,
    through: &ClaimScanCursor,
    limit: i64,
) -> Result<Vec<ClaimCandidateRow>, StoreError> {
    let mut stmt = tx.prepare(CLAIM_CANDIDATE_PAGE_THROUGH_SQL)?;
    let rows = stmt.query_map(
        params![
            store_now_ms,
            through.action_at_ms,
            through.due_at_ms,
            through.schedule_revision,
            through.occurrence_ordinal,
            through.occurrence_id.as_str(),
            limit,
        ],
        claim_candidate_from_row,
    )?;
    collect_claim_candidates(rows)
}

/// Latest wins among overdue occurrences: read, once per schedule revision
/// in a scan, the newest pending occurrence that is due, and note it when the
/// occurrence authority classifies it claim eligible. When that newest row
/// does not decode, or its receipt history does not, nothing is known about
/// the revision's newest for this scan: every row of the revision that asks
/// gets the typed fault (`Ok(Err(fault))`) and is neither claimed nor ended,
/// so no older occurrence fires in place of a newest that could not be read.
fn observe_newest_due_in_txn(
    tx: &rusqlite::Transaction<'_>,
    occurrence: &Occurrence,
    store_now_utc: chrono::DateTime<chrono::Utc>,
    store_now_ms: i64,
    newest_due: &mut NewestDueIndex,
    read: &mut std::collections::BTreeMap<
        (String, i64),
        Option<(ScheduleStoreRowFaultKind, String)>,
    >,
) -> Result<Result<(), ScheduleStoreRowFault>, StoreError> {
    let schedule_id = occurrence.schedule_id.to_string();
    let revision = i64::try_from(occurrence.schedule_revision.0).unwrap_or(i64::MAX);
    let key = (schedule_id.clone(), revision);
    if !read.contains_key(&key) {
        let outcome = read_newest_due_in_txn(
            tx,
            &schedule_id,
            revision,
            store_now_utc,
            store_now_ms,
            newest_due,
        )?;
        read.insert(key.clone(), outcome);
    }
    Ok(match read.get(&key).and_then(Option::as_ref) {
        None => Ok(()),
        Some((kind, detail)) => Err(claim_row_fault(occurrence, *kind, detail.clone())),
    })
}

/// The read behind [`observe_newest_due_in_txn`]: `None` when the revision's
/// newest due pending occurrence was read (or there is none), else the kind
/// and detail of what did not decode.
fn read_newest_due_in_txn(
    tx: &rusqlite::Transaction<'_>,
    schedule_id: &str,
    revision: i64,
    store_now_utc: chrono::DateTime<chrono::Utc>,
    store_now_ms: i64,
    newest_due: &mut NewestDueIndex,
) -> Result<Option<(ScheduleStoreRowFaultKind, String)>, StoreError> {
    let newest = tx
        .query_row(
            NEWEST_DUE_PENDING_OCCURRENCE_SQL,
            params![schedule_id, revision, store_now_ms],
            |row| Ok(indexed_occurrence(row)),
        )
        .optional()?;
    let Some(newest) = newest else {
        return Ok(None);
    };
    let newest = match newest {
        Ok(newest) => newest,
        Err(error) => {
            return Ok(Some((
                ScheduleStoreRowFaultKind::Deserialization,
                format!("latest wins: the revision's newest due occurrence row: {error}"),
            )));
        }
    };
    let admission_evidence = match read_admission_evidence(tx, &newest)? {
        Ok(admission_evidence) => admission_evidence,
        Err(fault) => {
            return Ok(Some((
                fault.kind,
                format!(
                    "latest wins: the revision's newest due occurrence {}: {}",
                    newest.occurrence_id, fault.detail
                ),
            )));
        }
    };
    if matches!(
        newest.classify_due_action(store_now_utc, admission_evidence),
        Ok(Some(OccurrenceDueAction::ClaimEligible))
    ) {
        newest_due.observe_claim_eligible(&newest);
    }
    Ok(None)
}

/// Realize a machine-classified due misfire for one row. A machine refusal
/// anywhere in the row's own transition chain surfaces as `Ok(Some(fault))`
/// (nothing is written for the row); a store WRITE failure returns `Err` so
/// the whole claim transaction aborts — a half-written misfire (receipt
/// committed, occurrence row not terminalized) must never commit.
fn resolve_due_misfire_in_txn(
    tx: &rusqlite::Transaction<'_>,
    occurrence: &Occurrence,
    store_now_utc: chrono::DateTime<chrono::Utc>,
) -> Result<Result<AuthorizedOccurrenceWrite, ScheduleStoreRowFault>, StoreError> {
    let detail = Some(occurrence.due_misfire_detail_at(store_now_utc));
    resolve_due_terminal_in_txn(
        tx,
        occurrence,
        occurrence
            .clone()
            .apply(OccurrenceLifecycleInput::ResolveDueMisfire {
                detail,
                at_utc: store_now_utc,
            }),
        "misfire",
    )
}

/// Realize a machine-classified reclaim exhaustion for one row: a Pending
/// occurrence past its misfire deadline whose recorded dispatch used up its
/// reclaims. Same write and fault contract as [`resolve_due_misfire_in_txn`].
fn resolve_reclaim_exhausted_in_txn(
    tx: &rusqlite::Transaction<'_>,
    occurrence: &Occurrence,
    admission_evidence: AdmissionEvidence,
    store_now_utc: chrono::DateTime<chrono::Utc>,
) -> Result<Result<AuthorizedOccurrenceWrite, ScheduleStoreRowFault>, StoreError> {
    let detail = Some(occurrence.reclaim_exhausted_detail(admission_evidence));
    resolve_due_terminal_in_txn(
        tx,
        occurrence,
        occurrence
            .clone()
            .apply(OccurrenceLifecycleInput::ResolveReclaimExhausted {
                admission_evidence,
                detail,
                at_utc: store_now_utc,
            }),
        "reclaim exhaustion",
    )
}

/// Apply one due resolution (`resolution`) to a row and record its canonical
/// receipt. `label` names the resolution in the row's typed faults.
fn resolve_due_terminal_in_txn(
    tx: &rusqlite::Transaction<'_>,
    occurrence: &Occurrence,
    resolved: Result<OccurrenceLifecycleMutator, OccurrenceLifecycleError>,
    label: &str,
) -> Result<Result<AuthorizedOccurrenceWrite, ScheduleStoreRowFault>, StoreError> {
    let mut mutator = match resolved {
        Ok(mutator) => mutator,
        Err(error) => {
            return Ok(Err(claim_row_fault(
                occurrence,
                ScheduleStoreRowFaultKind::DueClassification,
                format!("{label} resolution: {error}"),
            )));
        }
    };
    let receipt = match mutator.occurrence().delivery_receipt_from_authority(None) {
        Ok(receipt) => receipt,
        Err(error) => {
            return Ok(Err(claim_row_fault(
                occurrence,
                ScheduleStoreRowFaultKind::DueClassification,
                format!("{label} receipt: {error}"),
            )));
        }
    };
    let receipt_mutator =
        match mutator
            .occurrence()
            .clone()
            .apply(OccurrenceLifecycleInput::RecordReceipt {
                runtime_outcome: receipt.runtime_outcome.clone(),
                receipt: receipt.clone(),
            }) {
            Ok(mutator) => mutator,
            Err(error) => {
                return Ok(Err(claim_row_fault(
                    occurrence,
                    ScheduleStoreRowFaultKind::DueClassification,
                    format!("{label} receipt record: {error}"),
                )));
            }
        };
    if let Err(error) = mutator.absorb_followup(receipt_mutator) {
        return Ok(Err(claim_row_fault(
            occurrence,
            ScheduleStoreRowFaultKind::DueClassification,
            format!("{label} receipt record: {error}"),
        )));
    }
    let write = mutator.into_authorized_write();
    write_receipt_in_txn(tx, &receipt)?;
    write_occurrence_in_txn(tx, write.occurrence())?;
    Ok(Ok(write))
}

/// A failed receipt read must stop the plan or commit. Only a claim scan
/// can isolate a faulty row and continue with its neighbors.
fn read_dispatch_history(
    conn: &Connection,
    occurrence: &Occurrence,
) -> Result<AdmissionEvidence, StoreError> {
    read_admission_evidence(conn, occurrence)?.map_err(|fault| {
        StoreError::Internal(format!(
            "occurrence {}: {}",
            occurrence.occurrence_id, fault.detail
        ))
    })
}

/// What one row's receipt history proves about its earlier attempts' target
/// admission ([`AdmissionEvidence::from_receipt_stages`]). The receipts have
/// no stage column, so this decodes the stage of each receipt of the
/// occurrence ([`StoredReceiptStage`]) through the tolerant JSON column codec
/// (TEXT or BLOB), read through the `(occurrence_id, recorded_at_ms)` index
/// within the calling transaction when claiming or committing. A row that was never claimed
/// (`attempt_count == 0`) has no dispatch receipt and is not read. A receipt
/// whose stage does not decode is the row's typed fault (`Ok(Err(fault))`),
/// never skipped; a store read failure returns `Err`.
fn read_admission_evidence(
    conn: &Connection,
    occurrence: &Occurrence,
) -> Result<Result<AdmissionEvidence, ScheduleStoreRowFault>, StoreError> {
    if occurrence.attempt_count == 0 {
        return Ok(Ok(AdmissionEvidence::None));
    }
    let mut stmt = conn.prepare(
        "SELECT receipt_json FROM schedule_receipts WHERE occurrence_id = ?1 ORDER BY recorded_at_ms ASC, receipt_id ASC",
    )?;
    let rows = stmt.query_map(params![occurrence.occurrence_id.to_string()], |row| {
        Ok(row.get::<_, JsonColumnBytes>(0)?.into_bytes())
    })?;
    let mut stages = Vec::new();
    for row in rows {
        let bytes = row?;
        match serde_json::from_slice::<StoredReceiptStage>(&bytes) {
            Ok(receipt) => stages.push(receipt.stage),
            Err(error) => {
                return Ok(Err(claim_row_fault(
                    occurrence,
                    ScheduleStoreRowFaultKind::Deserialization,
                    format!("receipt history: {error}"),
                )));
            }
        }
    }
    Ok(Ok(AdmissionEvidence::from_receipt_stages(stages)))
}

/// The one field of a stored [`DeliveryReceipt`] the admission evidence
/// reads. Its other fields are skipped unread, so a receipt whose other
/// fields this build cannot decode (a newer release's variant, a corrupt
/// timestamp) still yields its stage and no longer pins its row as a fault;
/// a stage that does not decode still does.
#[derive(serde::Deserialize)]
struct StoredReceiptStage {
    stage: meerkat_schedule::DeliveryReceiptStage,
}

fn write_raw_occurrence_in_txn(
    tx: &rusqlite::Transaction<'_>,
    write: &AuthorizedOccurrenceWrite,
) -> Result<(), StoreError> {
    write_occurrence_in_txn(tx, write.occurrence())?;
    for receipt in write.dispatch_receipts() {
        write_receipt_in_txn(tx, receipt)?;
    }
    Ok(())
}

fn write_receipt_in_txn(
    tx: &rusqlite::Transaction<'_>,
    receipt: &DeliveryReceipt,
) -> Result<(), StoreError> {
    let receipt_json = serde_json::to_vec(receipt)?;
    tx.execute(
        r"
        INSERT INTO schedule_receipts (
            receipt_id,
            occurrence_id,
            recorded_at_ms,
            receipt_json
        ) VALUES (?1, ?2, ?3, ?4)
        ON CONFLICT(receipt_id) DO UPDATE SET
            occurrence_id = excluded.occurrence_id,
            recorded_at_ms = excluded.recorded_at_ms,
            receipt_json = excluded.receipt_json
        ",
        params![
            receipt.receipt_id.to_string(),
            receipt.occurrence_id.to_string(),
            millis(receipt.recorded_at_utc),
            receipt_json,
        ],
    )?;
    Ok(())
}

fn expire_occurrence_lease_for_sqlite(
    occurrence: Occurrence,
    at_utc: DateTime<Utc>,
) -> Result<(OccurrenceLifecycleMutator, DeliveryReceipt), StoreError> {
    let mut mutator = occurrence
        .apply(OccurrenceLifecycleInput::LeaseExpired { at_utc })
        .map_err(|error: OccurrenceLifecycleError| StoreError::Internal(error.to_string()))?;
    let expired = mutator.occurrence().clone();
    let receipt = expired
        .delivery_receipt_from_authority(None)
        .map_err(|error: OccurrenceLifecycleError| StoreError::Internal(error.to_string()))?;
    let receipt_mutator = expired
        .apply(OccurrenceLifecycleInput::RecordReceipt {
            runtime_outcome: receipt.runtime_outcome.clone(),
            receipt: receipt.clone(),
        })
        .map_err(|error: OccurrenceLifecycleError| StoreError::Internal(error.to_string()))?;
    mutator
        .absorb_followup(receipt_mutator)
        .map_err(|error| StoreError::Internal(error.to_string()))?;
    Ok((mutator, receipt))
}

fn claim_occurrence_for_sqlite(
    occurrence: Occurrence,
    request: &ClaimDueRequest,
    at_utc: DateTime<Utc>,
    admission_evidence: AdmissionEvidence,
    replaced_due_times: Option<u64>,
) -> Result<OccurrenceLifecycleMutator, StoreError> {
    occurrence
        .claim_standing_for(
            request.owner_id.clone(),
            at_utc,
            at_utc + request.lease_duration,
            Uuid::now_v7(),
            admission_evidence,
            replaced_due_times,
        )
        .map_err(|error: OccurrenceLifecycleError| StoreError::Internal(error.to_string()))
}

/// Latest wins among overdue occurrences: before the first claim of
/// `claimed`, end for it every older never-claimed occurrence of its
/// schedule revision that the occurrence authority classifies claim
/// eligible (`meerkat_schedule::older_never_claimed`), inside the claim's
/// transaction. One past its window is left to the scan, which misfires
/// it. Each end is one of the scan's writes and its id is noted, so the
/// scan passes over its own older copy of the row. Nothing is read for an
/// occurrence whose schedule fires each overdue one, or that was claimed
/// before. An older row that does not decode, cannot be classified or is
/// refused its end is the typed fault (`Ok(Err(fault))`) and the claimed
/// row is not claimed by this scan; a store failure returns `Err`.
fn end_older_for_first_claim_in_txn(
    tx: &rusqlite::Transaction<'_>,
    claimed: &Occurrence,
    store_now_utc: DateTime<Utc>,
    transition_writes: &mut Vec<AuthorizedOccurrenceWrite>,
    ended_at_a_claim: &mut std::collections::BTreeSet<OccurrenceId>,
) -> Result<Result<(), ScheduleStoreRowFault>, StoreError> {
    if !claimed.overdue().is_latest_only() || claimed.attempt_count != 0 {
        return Ok(Ok(()));
    }
    let revision = i64::try_from(claimed.schedule_revision.0).unwrap_or(i64::MAX);
    let mut stmt = tx.prepare(PENDING_OCCURRENCES_DUE_BEFORE_SQL)?;
    let rows = stmt.query_map(
        params![
            claimed.schedule_id.to_string(),
            revision,
            millis(claimed.due_at_utc)
        ],
        |row| Ok(indexed_occurrence(row)),
    )?;
    let mut decoded = Vec::new();
    for row in rows {
        match row? {
            Ok(occurrence) => decoded.push(occurrence),
            Err(error) => {
                return Ok(Err(claim_row_fault(
                    claimed,
                    ScheduleStoreRowFaultKind::Deserialization,
                    format!(
                        "latest wins: an older pending occurrence of the revision does not read, so what this one's wake replaces is unknown: {error}"
                    ),
                )));
            }
        }
    }
    let later = meerkat_schedule::LaterDueOccurrence::of(claimed);
    for stale in meerkat_schedule::older_never_claimed(claimed, decoded.iter()) {
        match stale.classify_due_action(store_now_utc, AdmissionEvidence::None) {
            Ok(Some(OccurrenceDueAction::ClaimEligible)) => {}
            // Past its window, or not due: the scan's own visit of the
            // row resolves it.
            Ok(_) => continue,
            Err(error) => {
                return Ok(Err(claim_row_fault(
                    stale,
                    ScheduleStoreRowFaultKind::DueClassification,
                    format!(
                        "latest wins, before the newest is claimed: due classification: {error}"
                    ),
                )));
            }
        }
        match resolve_due_terminal_in_txn(
            tx,
            stale,
            stale.clone().supersede_for_later_due(&later, store_now_utc),
            "latest wins",
        )? {
            Ok(write) => {
                ended_at_a_claim.insert(stale.occurrence_id.clone());
                transition_writes.push(write);
            }
            Err(fault) => return Ok(Err(fault)),
        }
    }
    Ok(Ok(()))
}

/// Latest wins among overdue occurrences: how many due times the wake of
/// `claimed` replaces (`meerkat_schedule::replaced_due_times`), read inside
/// the claim's transaction from the occurrences of its schedule revision
/// that ended superseded, were due before it and are due after the newest
/// occurrence of the revision claimed before it. That bound keeps the read
/// to what ended since the revision last fired: the revision's earlier
/// occurrences are never decoded, and a claim that replaces nothing reads
/// none. Nothing is read for an occurrence whose schedule fires each
/// overdue one, or that was claimed before. A row that does not decode
/// leaves the number unknown: the claimed row gets the typed fault
/// (`Ok(Err(fault))`) and is not claimed by this scan; a store read
/// failure returns `Err`.
fn read_replaced_due_times_in_txn(
    tx: &rusqlite::Transaction<'_>,
    claimed: &Occurrence,
) -> Result<Result<Option<u64>, ScheduleStoreRowFault>, StoreError> {
    if !claimed.overdue().is_latest_only() || claimed.attempt_count != 0 {
        return Ok(Ok(None));
    }
    let revision = i64::try_from(claimed.schedule_revision.0).unwrap_or(i64::MAX);
    let schedule_id = claimed.schedule_id.to_string();
    let due_ms = millis(claimed.due_at_utc);
    let newest_claimed_before_ms: Option<i64> = tx
        .query_row(
            NEWEST_CLAIMED_DUE_BEFORE_SQL,
            params![schedule_id, revision, due_ms],
            |row| row.get(0),
        )
        .optional()?;
    let mut stmt = tx.prepare(SUPERSEDED_OCCURRENCES_DUE_BETWEEN_SQL)?;
    let rows = stmt.query_map(
        params![
            schedule_id,
            revision,
            due_ms,
            newest_claimed_before_ms.unwrap_or(i64::MIN)
        ],
        |row| Ok(indexed_occurrence(row)),
    )?;
    let mut ended = Vec::new();
    for row in rows {
        match row? {
            Ok(occurrence) => ended.push(occurrence),
            Err(error) => {
                return Ok(Err(claim_row_fault(
                    claimed,
                    ScheduleStoreRowFaultKind::Deserialization,
                    format!(
                        "latest wins: an occurrence that ended before this one does not read, so what its wake replaces is unknown: {error}"
                    ),
                )));
            }
        }
    }
    Ok(Ok(meerkat_schedule::replaced_due_times(
        claimed,
        ended.iter(),
    )))
}

fn supersede_outstanding_occurrences_in_txn(
    tx: &rusqlite::Transaction<'_>,
    schedule: &Schedule,
    supersession: PendingSupersession,
) -> Result<Vec<AuthorizedOccurrenceWrite>, StoreError> {
    let mut stmt = tx.prepare(select_occurrences!(
        "FROM schedule_occurrences o
         WHERE schedule_id = ?1
         ORDER BY due_at_ms ASC, schedule_revision ASC, occurrence_ordinal ASC"
    ))?;
    let rows = stmt.query_and_then(
        params![schedule.schedule_id.to_string()],
        indexed_occurrence,
    )?;
    let mut writes = Vec::new();
    for row in rows {
        let occurrence = row?;
        // 0.7.2 D1: supersede every non-terminal row regardless of phase
        // (Pending, Claimed, Dispatching, AwaitingCompletion). The old
        // `phase != Pending → continue` filter was shell policy narrowing
        // machine-declared acceptance; the machine's Supersede transition
        // accepts all non-terminal phases.
        if occurrence.is_terminal()
            || occurrence.schedule_revision >= supersession.superseded_by_revision()
        {
            continue;
        }
        let write = occurrence
            .apply(OccurrenceLifecycleInput::Supersede {
                superseded_by_revision: supersession.superseded_by_revision(),
                at_utc: supersession.at_utc(),
            })
            .map_err(|error: OccurrenceLifecycleError| StoreError::Internal(error.to_string()))?
            .into_authorized_write();
        let updated = write.occurrence();
        // The commit-time sweep is the sole receipt minter for supersession
        // (0.7.2 D1): mint exactly one superseded receipt per swept row.
        let receipt = updated
            .delivery_receipt_from_authority(None)
            .map_err(|error: OccurrenceLifecycleError| StoreError::Internal(error.to_string()))?;
        write_receipt_in_txn(tx, &receipt)?;
        write_occurrence_in_txn(tx, updated)?;
        writes.push(write);
    }
    Ok(writes)
}

fn schedule_phase_label(phase: meerkat_schedule::SchedulePhase) -> &'static str {
    match phase {
        meerkat_schedule::SchedulePhase::Active => "active",
        meerkat_schedule::SchedulePhase::Paused => "paused",
        meerkat_schedule::SchedulePhase::Deleted => "deleted",
    }
}

/// Render the typed index projection once per schema build. All labels are
/// the schedule crate's canonical persisted labels. Keep the existing spelling
/// of singleton / multi-value predicates for the released schema fingerprint.
fn phase_predicate(
    include: impl Fn(Option<meerkat_schedule::OccurrenceActionClock>) -> bool,
) -> String {
    let labels: Vec<_> = meerkat_schedule::OccurrencePhase::declared()
        .filter(|phase| include(phase.action_clock()))
        .map(|phase| format!("'{}'", phase.storage_label().replace('\'', "''")))
        .collect();
    match labels.as_slice() {
        [] => "IN (NULL)".into(),
        [label] => format!("= {label}"),
        many => format!("IN ({})", many.join(", ")),
    }
}

fn occurrence_action_sql(template: &str) -> String {
    use meerkat_schedule::OccurrenceActionClock::{Due, LeaseExpiry};
    template
        .replace("{due_clock}", &phase_predicate(|clock| clock == Some(Due)))
        .replace(
            "{lease_clock}",
            &phase_predicate(|clock| clock == Some(LeaseExpiry)),
        )
}

static LIVE_PHASES: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| phase_predicate(|clock| clock.is_some()));

/// Build the occurrence-listing query with every filter predicate SQL can
/// express pushed onto the indexed projection columns, in canonical order.
///
/// Pushdown honesty notes (the Rust chain in `list_occurrences_impl` stays
/// the deciding authority for every admitted row):
/// - `schedule_id` and `phase` columns are write-coherent projections of the
///   canonical JSON (`write_occurrence_in_txn` sets them from the same
///   occurrence), so those predicates are exact.
/// - terminal exclusion projects the same declared terminal set used by
///   decoded occurrences. Recovery validates the machine checkpoint before
///   the Rust check. An invalid checkpoint still returns an error.
/// - the due bounds compare truncated milliseconds while the Rust check
///   compares full-precision timestamps, so they are conservative supersets
///   (`millis` floors, and flooring is monotone).
/// - `LIMIT` is pushed only when every active predicate is exact in SQL —
///   a limit over a conservative superset could return fewer rows than the
///   unpushed path even though more matching rows exist. A zero limit
///   is always exact.
fn occurrence_list_query(filter: &OccurrenceFilter) -> (String, Vec<rusqlite::types::Value>) {
    use rusqlite::types::Value;
    let mut sql = String::from(select_occurrences!("FROM schedule_occurrences o"));
    let mut sql_params: Vec<Value> = Vec::new();
    let mut conditions: Vec<String> = Vec::new();
    if let Some(schedule_id) = &filter.schedule_id {
        sql_params.push(Value::Text(schedule_id.to_string()));
        conditions.push(format!("schedule_id = ?{}", sql_params.len()));
    }
    if let Some(phase) = filter.phase {
        sql_params.push(Value::Text(phase.storage_label().to_string()));
        conditions.push(format!("phase = ?{}", sql_params.len()));
    }
    if !filter.include_terminal {
        conditions.push(format!("phase {}", *LIVE_PHASES));
    }
    if let Some(due_after) = filter.due_after_utc {
        sql_params.push(Value::Integer(millis(due_after)));
        conditions.push(format!("due_at_ms >= ?{}", sql_params.len()));
    }
    if let Some(due_before) = filter.due_before_utc {
        sql_params.push(Value::Integer(millis(due_before)));
        conditions.push(format!("due_at_ms <= ?{}", sql_params.len()));
    }
    if !conditions.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&conditions.join(" AND "));
    }
    sql.push_str(" ORDER BY due_at_ms ASC, schedule_revision ASC, occurrence_ordinal ASC");
    let limit_pushdown_is_exact = filter.limit == Some(0)
        || (filter.due_after_utc.is_none() && filter.due_before_utc.is_none());
    if let Some(limit) = filter.limit
        && limit_pushdown_is_exact
    {
        sql_params.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
        sql.push_str(&format!(" LIMIT ?{}", sql_params.len()));
    }
    (sql, sql_params)
}

fn select_store_now_ms(conn: &Connection) -> Result<i64, StoreError> {
    conn.query_row(STORE_CLOCK_SQL, [], |row| row.get::<_, i64>(0))
        .map_err(StoreError::from)
}

fn millis(value: DateTime<Utc>) -> i64 {
    value.timestamp_millis()
}

fn utc_from_millis(value: i64) -> Result<DateTime<Utc>, StoreError> {
    Utc.timestamp_millis_opt(value).single().ok_or_else(|| {
        StoreError::Internal(format!(
            "schedule timestamp is outside the supported UTC range: {value}"
        ))
    })
}

fn into_schedule_store_error(error: StoreError) -> ScheduleStoreError {
    match error {
        StoreError::Io(err) => ScheduleStoreError::Io(err.to_string()),
        StoreError::Serialization(err) => ScheduleStoreError::Serialization(err.to_string()),
        // Bounded busy-handler exhaustion is a mechanism-level retry class,
        // distinct from semantic concurrency (stale claim/CAS evidence).
        StoreError::Busy(err) => ScheduleStoreError::Transient(err.to_string()),
        StoreError::ScheduleExecutorLeaseStale => ScheduleStoreError::ExecutorLeaseStale,
        other => ScheduleStoreError::Internal(other.to_string()),
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;

    fn explain_query_plan<P: rusqlite::Params>(
        conn: &Connection,
        sql: &str,
        params: P,
    ) -> Vec<String> {
        let explain_sql = format!("EXPLAIN QUERY PLAN {sql}");
        let mut stmt = conn.prepare(&explain_sql).expect("prepare query plan");
        stmt.query_map(params, |row| row.get::<_, String>(3))
            .expect("read query plan")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect query plan")
    }

    fn assert_action_index_plan(plan: &[String], require_range_search: bool) {
        let rendered = plan.join("\n");
        assert!(
            plan.iter()
                .any(|detail| detail.contains("schedule_occurrences_action_idx")),
            "action index missing from query plan:\n{rendered}"
        );
        if require_range_search {
            assert!(
                plan.iter().any(|detail| {
                    detail.contains("SEARCH o USING INDEX schedule_occurrences_action_idx")
                }),
                "claim page must be an action-index range search:\n{rendered}"
            );
        }
        assert!(
            !plan.iter().any(|detail| detail.contains("USE TEMP B-TREE")),
            "action query must not sort or group through a temp B-tree:\n{rendered}"
        );
        assert!(
            !plan.iter().any(|detail| detail == "SCAN o"),
            "action query must not scan the occurrence table:\n{rendered}"
        );
        assert!(
            plan.iter().any(|detail| {
                detail.contains("SEARCH s USING INDEX") && detail.contains("schedule_id=?")
            }),
            "each candidate must use one schedule primary-key lookup:\n{rendered}"
        );
        assert!(
            !plan.iter().any(|detail| detail == "SCAN s"),
            "action query must not scan the schedule table:\n{rendered}"
        );
    }

    #[test]
    fn action_queries_pin_one_index_order_without_computed_predicates() {
        const ORDER: &str = "ORDER BY o.action_at_ms ASC, o.due_at_ms ASC, \
             o.schedule_revision ASC,\n         o.occurrence_ordinal ASC, o.occurrence_id ASC";

        for sql in [
            CLAIM_CANDIDATE_PAGE_START_SQL,
            CLAIM_CANDIDATE_PAGE_AFTER_SQL,
            CLAIM_CANDIDATE_PAGE_THROUGH_SQL,
        ] {
            assert!(sql.contains("INDEXED BY schedule_occurrences_action_idx"));
            assert!(sql.contains("CROSS JOIN schedule_schedules s"));
            assert!(sql.contains(ORDER), "{sql}");
            assert!(!sql.contains("CASE"), "{sql}");
            assert!(!sql.contains(" OR "), "{sql}");
        }
        assert!(
            NEXT_OCCURRENCE_ACTION_TIME_SQL.contains("INDEXED BY schedule_occurrences_action_idx")
        );
        assert!(NEXT_OCCURRENCE_ACTION_TIME_SQL.contains("CROSS JOIN schedule_schedules s"));
        assert!(NEXT_OCCURRENCE_ACTION_TIME_SQL.contains(ORDER));
        assert!(NEXT_OCCURRENCE_ACTION_TIME_SQL.contains("LIMIT 1"));
        assert!(!NEXT_OCCURRENCE_ACTION_TIME_SQL.contains("MIN("));
        assert!(!NEXT_OCCURRENCE_ACTION_TIME_SQL.contains("CASE"));
    }

    #[test]
    fn action_queries_have_bounded_index_plans_without_temp_sorting() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("schedule.sqlite3");
        let _store = SqliteScheduleStore::open(&path).expect("open store");
        let conn = open_schedule_operation_connection(&path).expect("open operation connection");

        assert_action_index_plan(
            &explain_query_plan(
                &conn,
                CLAIM_CANDIDATE_PAGE_START_SQL,
                params![1_000_i64, 64_i64],
            ),
            true,
        );
        assert_action_index_plan(
            &explain_query_plan(
                &conn,
                CLAIM_CANDIDATE_PAGE_AFTER_SQL,
                params![1_000_i64, 0_i64, 0_i64, 0_i64, 0_i64, "", 64_i64],
            ),
            true,
        );
        assert_action_index_plan(
            &explain_query_plan(
                &conn,
                CLAIM_CANDIDATE_PAGE_THROUGH_SQL,
                params![
                    1_000_i64,
                    1_000_i64,
                    1_000_i64,
                    1_000_i64,
                    1_000_i64,
                    "occurrence-z",
                    64_i64
                ],
            ),
            true,
        );
        // With no upper bound, next_action starts at the head of the same
        // ordered index and LIMIT 1 stops on the first coherent active row.
        assert_action_index_plan(&explain_query_plan(&conn, &NEXT_ACTION_TIME_SQL, []), false);
    }

    /// The check a new occurrence's write makes for a second occurrence of
    /// its schedule, revision and due time is one search of the schedule and
    /// due time index, not a scan of the schedule's occurrences.
    #[test]
    fn the_second_occurrence_check_searches_the_schedule_and_due_time_index() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("schedule.sqlite3");
        let _store = SqliteScheduleStore::open(&path).expect("open store");
        let conn = open_schedule_operation_connection(&path).expect("open operation connection");

        let plan = explain_query_plan(
            &conn,
            OCCURRENCES_AT_DUE_TIME_SQL,
            params!["schedule", 1_000_i64, 1_i64],
        );
        let rendered = plan.join("\n");
        assert!(
            plan.iter().any(|detail| {
                detail.contains("USING INDEX schedule_occurrences_schedule_idx")
                    && detail.contains("schedule_id=?")
                    && detail.contains("due_at_ms=?")
            }),
            "the check must search the index by schedule and due time:\n{rendered}"
        );
        assert!(
            !plan.iter().any(|detail| detail.starts_with("SCAN")),
            "the check must not scan the occurrence table:\n{rendered}"
        );
    }

    #[test]
    fn refill_queries_have_bounded_index_plans_without_temp_sorting() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("schedule.sqlite3");
        let _store = SqliteScheduleStore::open(&path).expect("open store");
        let conn = open_schedule_operation_connection(&path).expect("open operation connection");

        for (sql, plan) in [
            (
                REFILL_CANDIDATE_PAGE_START_SQL,
                explain_query_plan(
                    &conn,
                    REFILL_CANDIDATE_PAGE_START_SQL,
                    params![1_000_i64, 32_i64],
                ),
            ),
            (
                REFILL_CANDIDATE_PAGE_AFTER_SQL,
                explain_query_plan(
                    &conn,
                    REFILL_CANDIDATE_PAGE_AFTER_SQL,
                    params![1_000_i64, 0_i64, "", 32_i64],
                ),
            ),
            (
                REFILL_CANDIDATE_PAGE_THROUGH_SQL,
                explain_query_plan(
                    &conn,
                    REFILL_CANDIDATE_PAGE_THROUGH_SQL,
                    params![1_000_i64, 1_000_i64, "schedule-z", 32_i64],
                ),
            ),
        ] {
            let rendered = plan.join("\n");
            assert!(sql.contains("INDEXED BY schedule_schedules_refill_idx"));
            assert!(!sql.contains("CASE"));
            assert!(!sql.contains(" OR "));
            assert!(
                plan.iter().any(|detail| {
                    detail.contains(
                        "SEARCH schedule_schedules USING INDEX schedule_schedules_refill_idx",
                    )
                }),
                "refill page must be an indexed due-time range:\n{rendered}"
            );
            assert!(
                !plan.iter().any(|detail| detail.contains("USE TEMP B-TREE")),
                "refill page must not use a temp sort:\n{rendered}"
            );
        }

        let pending_plan = explain_query_plan(
            &conn,
            REFILL_PENDING_OCCURRENCES_SQL,
            params!["schedule-a", 1_i64],
        );
        let rendered = pending_plan.join("\n");
        assert!(
            pending_plan.iter().any(|detail| {
                detail.contains("SEARCH o USING INDEX schedule_occurrences_refill_pending_idx")
                    && detail.contains("(schedule_id=? AND schedule_revision=?)")
            }),
            "pending snapshot must not scan schedule history:\n{rendered}"
        );
        assert!(
            !pending_plan
                .iter()
                .any(|detail| detail.contains("USE TEMP B-TREE")),
            "pending snapshot must not use a temp sort:\n{rendered}"
        );

        let next_plan = explain_query_plan(&conn, &NEXT_ACTION_TIME_SQL, []);
        let rendered = next_plan.join("\n");
        assert!(
            next_plan
                .iter()
                .any(|detail| detail.contains("schedule_schedules_refill_idx")),
            "next refill must read the refill index head:\n{rendered}"
        );
        assert!(
            !next_plan
                .iter()
                .any(|detail| detail.contains("USE TEMP B-TREE")),
            "next refill must not use a temp sort:\n{rendered}"
        );
    }

    #[test]
    fn released_v1_rows_backfill_directly_into_final_v2_work_indexes() {
        let mut conn = Connection::open_in_memory().expect("open in-memory database");
        {
            let tx = conn.transaction().expect("begin v1 schema transaction");
            migration_0001_schedule_schema(&tx).expect("apply base schema");
            tx.execute(
                r"
                INSERT INTO schedule_schedules (
                    schedule_id, phase, revision, created_at_ms, updated_at_ms,
                    next_occurrence_ordinal, planning_cursor_at_ms, schedule_json
                ) VALUES ('schedule-a', 'active', 1, 0, 0, 1, NULL, ?1)
                ",
                params![b"{}".as_slice()],
            )
            .expect("insert v1 schedule");
            tx.execute(
                r"
                INSERT INTO schedule_occurrences (
                    occurrence_id, schedule_id, phase, schedule_revision,
                    occurrence_ordinal, due_at_ms, lease_expires_at_ms,
                    occurrence_json
                ) VALUES
                    ('pending-a', 'schedule-a', 'pending', 1, 0, 100, NULL, ?1),
                    ('claimed-a', 'schedule-a', 'claimed', 1, 1, 50, 200, ?1),
                    ('completed-a', 'schedule-a', 'completed', 1, 2, 25, NULL, ?1)
                ",
                params![b"{}".as_slice()],
            )
            .expect("insert v1 occurrences");
            tx.commit().expect("commit v1 fixture");
        }

        {
            let tx = conn.transaction().expect("begin final v2 migration");
            migration_0002_schedule_work_projections(&tx)
                .expect("apply final work-projection migration");
            tx.commit().expect("commit final v2 migration");
        }

        let projected = {
            let mut stmt = conn
                .prepare(
                    r"
                    SELECT occurrence_id, action_at_ms
                    FROM schedule_occurrences
                    ORDER BY occurrence_id
                    ",
                )
                .expect("prepare projections");
            stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?))
            })
            .expect("query projections")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect projections")
        };
        assert_eq!(
            projected,
            vec![
                ("claimed-a".to_string(), Some(200)),
                ("completed-a".to_string(), None),
                ("pending-a".to_string(), Some(100)),
            ]
        );

        let next_refill_at_ms: Option<i64> = conn
            .query_row(
                "SELECT next_refill_at_ms FROM schedule_schedules WHERE schedule_id = 'schedule-a'",
                [],
                |row| row.get(0),
            )
            .expect("read refill projection");
        assert!(next_refill_at_ms.is_some());
    }

    #[test]
    fn released_v2_action_projection_is_byte_exact() {
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        for template in [
            BACKFILL_OCCURRENCES_ACTION_AT_SQL,
            CREATE_OCCURRENCES_ACTION_COHERENCE_TRIGGERS_SQL,
        ] {
            digest.update(occurrence_action_sql(template));
        }
        // Existing databases recognize these objects by their released DDL.
        // A change needs a new migration and a frozen v2 predecessor.
        assert_eq!(
            format!("{:x}", digest.finalize()),
            "74e6684b0801393e5a96a9cc21304b24457b59a7e1e1e48e89e0b820ad09dfc5"
        );
    }

    #[test]
    fn action_projection_triggers_cover_raw_sql_repairs_and_schedule_pauses() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("schedule.sqlite3");
        let _store = SqliteScheduleStore::open(&path).expect("open store");
        let conn = open_schedule_operation_connection(&path).expect("open operation connection");

        conn.execute(
            r"
            INSERT INTO schedule_schedules (
                schedule_id, phase, revision, created_at_ms, updated_at_ms,
                next_occurrence_ordinal, planning_cursor_at_ms, schedule_json
            ) VALUES ('schedule-a', 'active', 1, 0, 0, 1, NULL, ?1)
            ",
            params![b"{}".as_slice()],
        )
        .expect("insert schedule");
        conn.execute(
            r"
            INSERT INTO schedule_occurrences (
                occurrence_id, schedule_id, phase, schedule_revision,
                occurrence_ordinal, due_at_ms, lease_expires_at_ms,
                occurrence_json
            ) VALUES ('occurrence-a', 'schedule-a', 'pending', 1, 0, 100, NULL, ?1)
            ",
            params![b"{}".as_slice()],
        )
        .expect("insert pending occurrence");

        let action_at = || {
            conn.query_row(
                "SELECT action_at_ms FROM schedule_occurrences WHERE occurrence_id = 'occurrence-a'",
                [],
                |row| row.get::<_, Option<i64>>(0),
            )
            .expect("read action projection")
        };
        let next_refill_at = || {
            conn.query_row(
                "SELECT next_refill_at_ms FROM schedule_schedules WHERE schedule_id = 'schedule-a'",
                [],
                |row| row.get::<_, Option<i64>>(0),
            )
            .expect("read refill projection")
        };
        assert_eq!(action_at(), Some(100));
        assert!(next_refill_at().is_some());

        conn.execute(
            r"
            UPDATE schedule_schedules
            SET next_refill_at_ms = 9223372036854775807
            WHERE schedule_id = 'schedule-a'
            ",
            [],
        )
        .expect("move refill deadline into the future");
        conn.execute(
            r"
            UPDATE schedule_occurrences
            SET phase = 'claimed', lease_expires_at_ms = 200
            WHERE occurrence_id = 'occurrence-a'
            ",
            [],
        )
        .expect("claim occurrence");
        assert_eq!(action_at(), Some(200));
        assert!(
            next_refill_at().is_some_and(|deadline| deadline < i64::MAX),
            "Pending departure must enqueue an immediate bounded refill"
        );

        conn.execute(
            "UPDATE schedule_schedules SET phase = 'paused' WHERE schedule_id = 'schedule-a'",
            [],
        )
        .expect("pause schedule");
        assert_eq!(action_at(), None);
        assert_eq!(next_refill_at(), None);

        conn.execute(
            "UPDATE schedule_schedules SET phase = 'active' WHERE schedule_id = 'schedule-a'",
            [],
        )
        .expect("resume schedule");
        assert_eq!(action_at(), Some(200));
        assert!(next_refill_at().is_some());

        conn.execute(
            r"
            UPDATE schedule_occurrences
            SET phase = 'completed'
            WHERE occurrence_id = 'occurrence-a'
            ",
            [],
        )
        .expect("complete occurrence");
        assert_eq!(action_at(), None);

        use meerkat_schedule::OccurrenceActionClock::{Due, LeaseExpiry};
        for phase in meerkat_schedule::OccurrencePhase::declared() {
            for expiry in [None, Some(250_i64)] {
                conn.execute(
                    "UPDATE schedule_occurrences SET phase = ?1, lease_expires_at_ms = ?2,
                     action_at_ms = -1 WHERE occurrence_id = 'occurrence-a'",
                    params![phase.storage_label(), expiry],
                )
                .expect("repair an occurrence");
                let expected = match phase.action_clock() {
                    Some(Due) => Some(100),
                    Some(LeaseExpiry) => expiry,
                    None => None,
                };
                assert_eq!(action_at(), expected, "repair {phase:?}");
                conn.execute("UPDATE schedule_schedules SET phase = 'paused'", [])
                    .unwrap();
                assert_eq!(action_at(), None);
                conn.execute("UPDATE schedule_schedules SET phase = 'active'", [])
                    .unwrap();
                assert_eq!(action_at(), expected, "resume {phase:?}");
                let present: bool = conn
                    .query_row(
                        &format!("SELECT phase {} FROM schedule_occurrences", *LIVE_PHASES),
                        [],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert_eq!(present, phase.action_clock().is_some(), "{phase:?}");
            }
        }
    }

    fn sqlite_failure(code: rusqlite::ErrorCode) -> rusqlite::Error {
        rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error {
                code,
                extended_code: 0,
            },
            None,
        )
    }

    #[test]
    fn classified_busy_maps_to_the_typed_transient_class() {
        for code in [
            rusqlite::ErrorCode::DatabaseBusy,
            rusqlite::ErrorCode::DatabaseLocked,
        ] {
            let err = into_schedule_store_error(StoreError::from(sqlite_failure(code)));
            assert!(
                matches!(err, ScheduleStoreError::Transient(_)),
                "unexpected error: {err:?}"
            );
        }
    }

    #[test]
    fn classified_corruption_stays_terminal() {
        let err = into_schedule_store_error(StoreError::from(sqlite_failure(
            rusqlite::ErrorCode::DatabaseCorrupt,
        )));
        assert!(
            matches!(err, ScheduleStoreError::Internal(_)),
            "unexpected error: {err:?}"
        );
    }

    fn sample_schedule_mutator() -> meerkat_schedule::ScheduleLifecycleMutator {
        Schedule::apply(
            None,
            meerkat_schedule::ScheduleLifecycleInput::Create(
                meerkat_schedule::CreateScheduleRequest {
                    name: Some("held-connection".to_string()),
                    description: None,
                    trigger: meerkat_schedule::TriggerSpec::Interval(
                        meerkat_schedule::IntervalTriggerSpec {
                            start_at_utc: Utc::now(),
                            every_seconds: 60,
                            end_at_utc: None,
                        },
                    ),
                    target: meerkat_schedule::TargetBinding::session(
                        meerkat_schedule::SessionTargetBinding::ExactSession {
                            session_id: meerkat_core::SessionId::new(),
                            action: meerkat_schedule::ScheduledSessionAction::Prompt {
                                prompt: meerkat_core::ContentInput::from("scheduled prompt"),
                                system_prompt: None,
                                render_metadata: None,
                                skill_refs: Vec::new(),
                                additional_instructions: Vec::new(),
                            },
                        },
                    ),
                    misfire_policy: meerkat_schedule::MisfirePolicy::Skip,
                    overlap_policy: meerkat_schedule::OverlapPolicy::SkipIfRunning,
                    missing_target_policy: meerkat_schedule::MissingTargetPolicy::MarkMisfired,
                    labels: std::collections::BTreeMap::new(),
                    planning_horizon_days: Some(1),
                    planning_horizon_occurrences: Some(1),
                },
            ),
        )
        .expect("sample schedule creation should pass generated authority")
    }

    #[tokio::test]
    async fn one_host_tick_burst_reuses_one_bounded_worker_connection() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("schedule.sqlite3");
        let store = SqliteScheduleStore::open(&path).expect("open store");
        assert_eq!(store.worker.connection_open_count(), 0);
        let executor_lease = match store
            .acquire_executor_lease(AcquireScheduleExecutorLeaseRequest {
                owner_id: "connection-reuse-executor".into(),
                lease_duration: chrono::Duration::minutes(5),
            })
            .await
            .expect("acquire executor lease")
        {
            AcquireScheduleExecutorLeaseOutcome::Acquired(lease) => lease,
            AcquireScheduleExecutorLeaseOutcome::Busy { .. } => unreachable!(),
        };

        let (refill, claims, next_action) = tokio::join!(
            store.read_due_refill_candidates(16),
            store.claim_due_occurrences(
                &executor_lease,
                ClaimDueRequest {
                    owner_id: "connection-reuse-test".to_string(),
                    limit: 16,
                    lease_duration: chrono::Duration::seconds(30),
                }
            ),
            store.next_action_time_utc(),
        );
        refill.expect("read refill candidates");
        claims.expect("claim due occurrences");
        next_action.expect("read next action");

        assert_eq!(
            store.worker.connection_open_count(),
            1,
            "the three ordinary host-tick verbs must share one SQLite open"
        );
        assert!(
            SCHEDULE_CONNECTION_IDLE_TIMEOUT < StdDuration::from_secs(1),
            "idle connection retention must stay below the maintenance drain deadline"
        );
    }

    /// A live store may retain one guarded connection for a short operation
    /// burst. The worker must close it within the bounded idle timeout so an
    /// exclusive fence can drain, rename/archive the database, and prevent the
    /// old store from following the renamed inode through a cached handle.
    #[tokio::test]
    async fn maintenance_fence_drains_all_schedule_connections_before_archive() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("schedule.sqlite3");
        let store = SqliteScheduleStore::open(&path).expect("open store");

        let mutator = sample_schedule_mutator();
        let schedule = mutator.schedule().clone();
        let _commit = store
            .commit_schedule_write(mutator.into_authorized_write())
            .await
            .expect("commit schedule");
        store
            .get_schedule(&schedule.schedule_id)
            .await
            .expect("get schedule");

        let fence =
            meerkat_sqlite::ExclusiveFence::acquire(&path, std::time::Duration::from_secs(1))
                .expect("all operation connections must have drained");
        let archived = dir.path().join("schedule.archived.sqlite3");
        std::fs::rename(&path, &archived).expect("archive rename");
        drop(fence);

        let error = store
            .get_schedule(&schedule.schedule_id)
            .await
            .expect_err("old store path must not follow the archived inode");
        assert!(
            matches!(error, ScheduleStoreError::Internal(_)),
            "unexpected old-path error: {error:?}"
        );
        assert!(
            !path.exists(),
            "no-create operation open must not recreate the archived path"
        );

        let archived_store = SqliteScheduleStore::open(&archived).expect("open archived store");
        assert!(
            archived_store
                .get_schedule(&schedule.schedule_id)
                .await
                .expect("read archived schedule")
                .is_some()
        );
    }

    /// The SQL predicates `occurrence_list_query` builds must mirror the
    /// filter exactly, and LIMIT must only be pushed when every active
    /// predicate is exact in SQL (a limit over a conservative superset could
    /// under-return).
    #[test]
    fn occurrence_list_query_pushes_only_exact_limits() {
        let unbounded = occurrence_list_query(&OccurrenceFilter {
            include_terminal: true,
            limit: Some(5),
            ..OccurrenceFilter::default()
        });
        assert!(unbounded.0.contains("LIMIT"), "{}", unbounded.0);

        // SQL and the decoded row now share the declared terminal set.
        // A live-only page needs no unbounded scan.
        let live_only = occurrence_list_query(&OccurrenceFilter {
            limit: Some(5),
            ..OccurrenceFilter::default()
        });
        assert!(live_only.0.contains("LIMIT"), "{}", live_only.0);
        assert!(live_only.0.contains("phase IN ("), "{}", live_only.0);

        // Due bounds compare truncated milliseconds (conservative), so a
        // limit must not be pushed alongside them either.
        let due_bounded = occurrence_list_query(&OccurrenceFilter {
            include_terminal: true,
            due_after_utc: Some(Utc::now()),
            limit: Some(5),
            ..OccurrenceFilter::default()
        });
        assert!(!due_bounded.0.contains("LIMIT"), "{}", due_bounded.0);
        assert!(
            due_bounded.0.contains("due_at_ms >= ?"),
            "{}",
            due_bounded.0
        );
    }
}

/// The store's own rule on new occurrences: one schedule revision holds one
/// occurrence for one due time. The in-memory store has the same two first
/// rows in its own crate; the third is this store's: a file written before
/// the rule. The fourth is the planner's side on this store: a refill the
/// rule refused plans again from what the store holds. The fifth is what
/// this store answers a refill that another writer overtook: a concurrency
/// loss, like the in-memory store. The sixth is the read a planner makes of
/// the due times an earlier revision fired, from a due time on: this store
/// answers it as the in-memory store does.
#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod one_occurrence_per_due_time_tests {
    use super::*;
    use meerkat_schedule::{
        CreateScheduleRequest, IntervalTriggerSpec, MemoryScheduleStore, MisfirePolicy,
        MissingTargetPolicy, OccurrenceOrdinal, OccurrencePhase, OverlapPolicy, ScheduleId,
        ScheduleLifecycleInput, ScheduleRevision, ScheduleService, ScheduledSessionAction,
        SessionTargetBinding, TargetBinding, TriggerSpec, UpdateScheduleRequest,
    };
    use std::collections::BTreeMap;
    use std::sync::Arc;

    fn prompt_target(prompt: &str) -> TargetBinding {
        TargetBinding::session(SessionTargetBinding::ExactSession {
            session_id: meerkat_core::SessionId::new(),
            action: ScheduledSessionAction::Prompt {
                prompt: meerkat_core::ContentInput::from(prompt),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        })
    }

    /// Every hour from `start_at_utc`, with a horizon of one occurrence.
    fn hourly(start_at_utc: DateTime<Utc>) -> CreateScheduleRequest {
        CreateScheduleRequest {
            name: Some("hourly".to_string()),
            description: None,
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc,
                every_seconds: 3600,
                end_at_utc: None,
            }),
            target: prompt_target("scheduled prompt"),
            misfire_policy: MisfirePolicy::CatchUpWithin { window_seconds: 60 },
            overlap_policy: OverlapPolicy::AllowConcurrent,
            missing_target_policy: MissingTargetPolicy::MarkMisfired,
            labels: BTreeMap::new(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(1),
        }
    }

    fn whole_milliseconds(value: DateTime<Utc>) -> DateTime<Utc> {
        DateTime::<Utc>::from_timestamp_millis(value.timestamp_millis()).expect("a timestamp")
    }

    fn open(path: &Path) -> Arc<dyn ScheduleStore> {
        Arc::new(SqliteScheduleStore::open(path).expect("open store"))
    }

    /// Everything the store holds of the schedule: the schedule and all its
    /// occurrences, ended ones included.
    async fn held(
        store: &Arc<dyn ScheduleStore>,
        schedule_id: &ScheduleId,
    ) -> (Schedule, Vec<Occurrence>) {
        let schedule = store
            .get_schedule(schedule_id)
            .await
            .expect("read schedule")
            .expect("the schedule");
        let occurrences = store
            .list_occurrences(OccurrenceFilter {
                schedule_id: Some(schedule_id.clone()),
                include_terminal: true,
                ..OccurrenceFilter::default()
            })
            .await
            .expect("list occurrences");
        (schedule, occurrences)
    }

    fn assert_refused<T: std::fmt::Debug>(call: &str, result: Result<T, ScheduleStoreError>) {
        assert!(
            matches!(
                &result,
                Err(ScheduleStoreError::Concurrency(detail))
                    if detail.contains("already has an occurrence due at")
            ),
            "{call}: a second occurrence for one due time is refused as a failed write \
             precondition: {result:?}"
        );
    }

    /// A schedule revision already holds an occurrence for a due time. Each
    /// of the four calls that write occurrences refuses a second new one for
    /// that revision and due time, and writes nothing of its batch: not the
    /// other occurrence beside it, and not the schedule write it came with.
    /// Two new occurrences of one due time in one batch are refused the same.
    #[tokio::test]
    async fn a_second_occurrence_for_one_due_time_is_refused_and_nothing_of_its_batch_is_written() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = open(&dir.path().join("schedule.sqlite3"));
        let service = ScheduleService::new(Arc::clone(&store));
        let start_at_utc = whole_milliseconds(Utc::now() + chrono::Duration::hours(1));
        let created = service
            .create(hourly(start_at_utc))
            .await
            .expect("create the schedule");
        let schedule_id = created.schedule_id.clone();
        let (schedule, occurrences) = held(&store, &schedule_id).await;
        assert_eq!(
            occurrences
                .iter()
                .map(|occurrence| occurrence.due_at_utc)
                .collect::<Vec<_>>(),
            [start_at_utc],
            "the create planned the first due time"
        );
        let before = (schedule.clone(), occurrences);
        let later_due_utc = start_at_utc + chrono::Duration::hours(1);
        let ordinal = schedule.next_occurrence_ordinal;
        let planned = |ordinal: OccurrenceOrdinal, due_at_utc: DateTime<Utc>| {
            Occurrence::planned_write_from_schedule(&schedule, ordinal, due_at_utc)
                .expect("a planned occurrence")
        };

        assert_refused(
            "commit_occurrence_write",
            store
                .commit_occurrence_write(planned(ordinal, start_at_utc))
                .await,
        );
        assert_eq!(held(&store, &schedule_id).await, before);

        assert_refused(
            "commit_occurrence_writes",
            store
                .commit_occurrence_writes(vec![
                    planned(ordinal, later_due_utc),
                    planned(ordinal.next(), start_at_utc),
                ])
                .await,
        );
        assert_eq!(
            held(&store, &schedule_id).await,
            before,
            "commit_occurrence_writes wrote nothing of the refused batch"
        );

        let pause = Schedule::apply(
            Some(schedule.clone()),
            ScheduleLifecycleInput::Pause { at_utc: Utc::now() },
        )
        .expect("a pause");
        assert_refused(
            "commit_schedule_mutation",
            store
                .commit_schedule_mutation(
                    pause.into_authorized_write(),
                    vec![planned(ordinal, start_at_utc)],
                )
                .await,
        );
        assert_eq!(
            held(&store, &schedule_id).await,
            before,
            "commit_schedule_mutation wrote neither the schedule nor the occurrence"
        );

        let window = Schedule::apply(
            Some(schedule.clone()),
            ScheduleLifecycleInput::RecordPlanningWindow {
                planning_cursor_utc: later_due_utc,
                next_occurrence_ordinal: ordinal.next().next(),
            },
        )
        .expect("a planning window");
        assert_refused(
            "commit_schedule_refill",
            store
                .commit_schedule_refill(
                    window.into_authorized_write(),
                    vec![
                        planned(ordinal, later_due_utc),
                        planned(ordinal.next(), start_at_utc),
                    ],
                    None,
                )
                .await,
        );
        assert_eq!(
            held(&store, &schedule_id).await,
            before,
            "commit_schedule_refill wrote nothing of the refused batch"
        );

        // Two new occurrences of one due time that the store does not hold
        // yet, in one batch.
        assert_refused(
            "commit_occurrence_writes, both new",
            store
                .commit_occurrence_writes(vec![
                    planned(ordinal, later_due_utc),
                    planned(ordinal.next(), later_due_utc),
                ])
                .await,
        );
        assert_eq!(held(&store, &schedule_id).await, before);

        // One new occurrence for a due time the revision does not hold is
        // written as before.
        let _written = store
            .commit_occurrence_write(planned(ordinal, later_due_utc))
            .await
            .expect("a first occurrence for a due time is written");
        assert_eq!(held(&store, &schedule_id).await.1.len(), 2);
    }

    /// The rule is the revision's own. A revise plans the new revision's
    /// occurrences while the old revision's still stand, so a due time has an
    /// occurrence of each revision: the new one is written, and the old one is
    /// superseded in the same commit.
    #[tokio::test]
    async fn a_new_revisions_occurrence_for_one_due_time_is_written() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = open(&dir.path().join("schedule.sqlite3"));
        let service = ScheduleService::new(Arc::clone(&store));
        let start_at_utc = whole_milliseconds(Utc::now() + chrono::Duration::hours(1));
        let created = service
            .create(hourly(start_at_utc))
            .await
            .expect("create the schedule");

        let revised = service
            .update(
                &created.schedule_id,
                UpdateScheduleRequest {
                    target: Some(prompt_target("another prompt")),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("a revise plans the same due time under its new revision");
        assert!(revised.revision > created.revision);

        let (_, occurrences) = held(&store, &created.schedule_id).await;
        let of_the_due_time: Vec<_> = occurrences
            .iter()
            .filter(|occurrence| occurrence.due_at_utc == start_at_utc)
            .map(|occurrence| (occurrence.schedule_revision, occurrence.phase))
            .collect();
        assert_eq!(
            of_the_due_time,
            [
                (created.revision, OccurrencePhase::Superseded),
                (revised.revision, OccurrencePhase::Pending),
            ],
            "one occurrence of each revision for the due time"
        );
    }

    /// A store file written before the rule can hold two occurrences of one
    /// revision and one due time. Nothing changes for it: it opens, lists
    /// both and claims both, as before. Only a further one is refused.
    #[tokio::test]
    async fn a_file_that_already_holds_a_pair_of_one_due_time_opens_serves_and_claims_as_before() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("schedule.sqlite3");
        // Due five seconds ago, inside the catch-up window: claimable.
        let start_at_utc = whole_milliseconds(Utc::now() - chrono::Duration::seconds(5));
        let (schedule, first_id, second_id) = {
            let store = open(&path);
            let service = ScheduleService::new(Arc::clone(&store));
            let created = service
                .create(hourly(start_at_utc))
                .await
                .expect("create the schedule");
            let (schedule, occurrences) = held(&store, &created.schedule_id).await;
            assert_eq!(occurrences.len(), 1);
            assert_eq!(occurrences[0].due_at_utc, start_at_utc);
            // The second row, written as a release without the rule wrote
            // it: by the store's own row writer, with no check before it.
            let second = Occurrence::planned_write_from_schedule(
                &schedule,
                schedule.next_occurrence_ordinal,
                start_at_utc,
            )
            .expect("a planned occurrence");
            let mut conn = open_schedule_operation_connection(&path).expect("open connection");
            let tx = begin_immediate_transaction(&mut conn).expect("begin");
            write_occurrence_in_txn(&tx, second.occurrence()).expect("write the second row");
            tx.commit().expect("commit");
            (
                schedule,
                occurrences[0].occurrence_id.clone(),
                second.occurrence().occurrence_id.clone(),
            )
        };

        // The file opens and serves.
        let store = open(&path);
        let (_, occurrences) = held(&store, &schedule.schedule_id).await;
        assert_eq!(
            occurrences
                .iter()
                .map(|occurrence| (occurrence.due_at_utc, occurrence.phase))
                .collect::<Vec<_>>(),
            [
                (start_at_utc, OccurrencePhase::Pending),
                (start_at_utc, OccurrencePhase::Pending),
            ],
            "both occurrences of the due time are listed"
        );

        // Both are claimed, as before.
        let executor_lease = match store
            .acquire_executor_lease(AcquireScheduleExecutorLeaseRequest {
                owner_id: "pair-row-executor".into(),
                lease_duration: chrono::Duration::minutes(5),
            })
            .await
            .expect("acquire executor lease")
        {
            AcquireScheduleExecutorLeaseOutcome::Acquired(lease) => lease,
            AcquireScheduleExecutorLeaseOutcome::Busy { .. } => unreachable!(),
        };
        let claimed = store
            .claim_due_occurrences(
                &executor_lease,
                ClaimDueRequest {
                    owner_id: "pair-row".to_string(),
                    limit: 16,
                    lease_duration: chrono::Duration::seconds(30),
                },
            )
            .await
            .expect("claim due occurrences");
        assert!(claimed.row_faults.is_empty(), "{:?}", claimed.row_faults);
        let mut claimed_ids: Vec<_> = claimed
            .transitions
            .iter()
            .map(|commit| {
                let successor = commit.successor();
                assert_eq!(successor.phase, OccurrencePhase::Claimed);
                successor.occurrence_id.clone()
            })
            .collect();
        claimed_ids.sort();
        let mut expected = vec![first_id, second_id];
        expected.sort();
        assert_eq!(
            claimed_ids, expected,
            "both occurrences of the pair are claimed"
        );

        // A further one is refused.
        let third = Occurrence::planned_write_from_schedule(
            &schedule,
            schedule.next_occurrence_ordinal.next(),
            start_at_utc,
        )
        .expect("a planned occurrence");
        assert_refused(
            "commit_occurrence_write",
            store.commit_occurrence_write(third).await,
        );
    }

    /// The planner's side of the rule on this store. A refill plans from a
    /// schedule's pending occurrences and its planning cursor; an occurrence
    /// of the revision that is beyond the cursor and no longer pending is
    /// outside that. Here another writer wrote the due time after the
    /// cursor straight through the store, and it was claimed. The refill's
    /// first plan is that due time and the store refuses it; the refill then
    /// reads what the revision holds from the walk's start on, of every
    /// phase, and plans the due time after it.
    #[tokio::test]
    async fn a_refused_refill_plans_again_from_what_this_store_holds() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = open(&dir.path().join("schedule.sqlite3"));
        let service = ScheduleService::new(Arc::clone(&store));
        // Every ten seconds, started far enough back that the due times of
        // this row are in the past and inside the catch-up window.
        let start_at_utc = whole_milliseconds(Utc::now() - chrono::Duration::seconds(100));
        let created = service
            .create(CreateScheduleRequest {
                name: Some("every-ten-seconds".to_string()),
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc,
                    every_seconds: 10,
                    end_at_utc: None,
                }),
                ..hourly(start_at_utc)
            })
            .await
            .expect("create the schedule");
        let (schedule, occurrences) = held(&store, &created.schedule_id).await;
        assert_eq!(occurrences.len(), 1);
        let first_due_utc = occurrences[0].due_at_utc;
        assert_eq!(schedule.planning_cursor_utc, Some(first_due_utc));

        let held_due_utc = first_due_utc + chrono::Duration::seconds(10);
        let foreign = Occurrence::planned_write_from_schedule(
            &schedule,
            schedule.next_occurrence_ordinal,
            held_due_utc,
        )
        .expect("a planned occurrence");
        let held_id = foreign.occurrence().occurrence_id.clone();
        let _written = store
            .commit_occurrence_write(foreign)
            .await
            .expect("the next due time's first occurrence is written");

        // Both due times are claimed: the schedule holds no pending
        // occurrence, and its planning cursor still stands at the first.
        let executor_lease = match store
            .acquire_executor_lease(AcquireScheduleExecutorLeaseRequest {
                owner_id: "refused-refill-executor".into(),
                lease_duration: chrono::Duration::minutes(5),
            })
            .await
            .expect("acquire executor lease")
        {
            AcquireScheduleExecutorLeaseOutcome::Acquired(lease) => lease,
            AcquireScheduleExecutorLeaseOutcome::Busy { .. } => unreachable!(),
        };
        let claimed = store
            .claim_due_occurrences(
                &executor_lease,
                ClaimDueRequest {
                    owner_id: "refused-refill".to_string(),
                    limit: 16,
                    lease_duration: chrono::Duration::seconds(30),
                },
            )
            .await
            .expect("claim due occurrences");
        assert!(claimed.row_faults.is_empty(), "{:?}", claimed.row_faults);
        assert_eq!(claimed.transitions.len(), 2, "both due times are claimed");
        let (schedule, _) = held(&store, &created.schedule_id).await;
        assert_eq!(schedule.planning_cursor_utc, Some(first_due_utc));

        let planned = service
            .refill_horizon(&created.schedule_id)
            .await
            .expect("a refused first plan is planned again from the store");
        assert_eq!(
            planned
                .iter()
                .map(|occurrence| occurrence.due_at_utc)
                .collect::<Vec<_>>(),
            [held_due_utc + chrono::Duration::seconds(10)],
            "the due time after the held one is planned"
        );
        let (schedule, occurrences) = held(&store, &created.schedule_id).await;
        assert_eq!(
            schedule.planning_cursor_utc,
            Some(held_due_utc + chrono::Duration::seconds(10)),
            "the planning cursor is past the held due time"
        );
        assert_eq!(
            occurrences
                .iter()
                .map(|occurrence| (occurrence.due_at_utc, occurrence.phase))
                .collect::<Vec<_>>(),
            [
                (first_due_utc, OccurrencePhase::Claimed),
                (held_due_utc, OccurrencePhase::Claimed),
                (
                    held_due_utc + chrono::Duration::seconds(10),
                    OccurrencePhase::Pending
                ),
            ],
            "one occurrence for each due time"
        );
        assert_eq!(
            occurrences[1].occurrence_id, held_id,
            "the held due time keeps the occurrence it had"
        );
    }

    /// What a refill that another writer overtook gets from this store.
    /// Another writer's commit moved the schedule's planning cursor; a
    /// refill planned from the schedule as it was before carries a schedule
    /// write whose precondition no longer holds, and an occurrence for a
    /// due time the other writer planned. This store answers the lost
    /// precondition as `ScheduleStoreError::Concurrency`, as the in-memory
    /// store does, and writes nothing of the refill: the class a refill
    /// reads to plan once more from the store. (The rows of every call on
    /// both stores, and of the refill planned again in a driver tick, are in
    /// `tests/schedule_lost_precondition_class.rs`.)
    #[tokio::test]
    async fn a_refill_planned_from_an_overtaken_schedule_is_a_concurrency_loss() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = open(&dir.path().join("schedule.sqlite3"));
        let service = ScheduleService::new(Arc::clone(&store));
        let start_at_utc = whole_milliseconds(Utc::now() + chrono::Duration::hours(1));
        let created = service
            .create(CreateScheduleRequest {
                planning_horizon_occurrences: Some(2),
                ..hourly(start_at_utc)
            })
            .await
            .expect("create the schedule");
        let (overtaken, _) = held(&store, &created.schedule_id).await;

        // The other writer's commit of the schedule: a wider horizon, planned.
        let winner = service
            .update(
                &created.schedule_id,
                UpdateScheduleRequest {
                    planning_horizon_occurrences: Some(3),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("the winner's write");
        assert_eq!(
            winner.revision, overtaken.revision,
            "a planning change is no revision"
        );
        assert_ne!(winner.planning_cursor_utc, overtaken.planning_cursor_utc);
        let before = held(&store, &created.schedule_id).await;

        let stale_due_utc = start_at_utc + chrono::Duration::hours(2);
        let window = Schedule::apply(
            Some(overtaken.clone()),
            ScheduleLifecycleInput::RecordPlanningWindow {
                planning_cursor_utc: stale_due_utc,
                next_occurrence_ordinal: overtaken.next_occurrence_ordinal.next(),
            },
        )
        .expect("a planning window on the overtaken schedule");
        let occurrence = Occurrence::planned_write_from_schedule(
            &overtaken,
            overtaken.next_occurrence_ordinal,
            stale_due_utc,
        )
        .expect("a planned occurrence");
        let answer = store
            .commit_schedule_refill(window.into_authorized_write(), vec![occurrence], None)
            .await;
        assert!(
            matches!(
                &answer,
                Err(ScheduleStoreError::Concurrency(detail))
                    if detail.contains("schedule write precondition")
            ),
            "this store answers an overtaken schedule write as a concurrency loss: {answer:?}"
        );
        assert_eq!(
            held(&store, &created.schedule_id).await,
            before,
            "nothing of the overtaken refill is written"
        );
    }

    /// The cleanup pass inspected a Claimed timer. Dispatch won the
    /// race before the delete transaction. Even settled wake debt cannot
    /// supersede this run. Also exercise the positive orphan evidence and
    /// replacement checks on both production backends.
    #[tokio::test]
    async fn wait_timer_retirement_checks_the_exact_revision_and_dispatch_in_the_commit() {
        use meerkat_schedule::{
            HostRunnableName, HostRunnableTargetBinding, ScheduleDomainError,
            WORKGRAPH_WAIT_CARRIER_RUNNABLE, WORKGRAPH_WAIT_RUNNABLE,
            WaitTimerEvidence::{NoStoredWait, ReleasedCarrier, Settled},
        };
        for (runnable, release, wrong_release) in [
            (WORKGRAPH_WAIT_RUNNABLE, Settled, ReleasedCarrier),
            (WORKGRAPH_WAIT_CARRIER_RUNNABLE, ReleasedCarrier, Settled),
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            let memory: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
            for store in [memory, open(&dir.path().join("wait-timer.sqlite3"))] {
                let service = ScheduleService::new(Arc::clone(&store));
                let due_at_utc = whole_milliseconds(Utc::now() - chrono::Duration::seconds(1));
                let mut request = hourly(due_at_utc);
                request.trigger = TriggerSpec::Once { due_at_utc };
                request.target = TargetBinding::host_runnable(HostRunnableTargetBinding {
                    runnable: HostRunnableName::parse(runnable).expect("runnable"),
                    params: Some(
                        meerkat_schedule::HostRunnableParams::try_from(serde_json::json!({
                            "realm_id": "realm",
                            "namespace": "work",
                            "wait_id": "wait_retirement",
                        }))
                        .expect("wait target"),
                    ),
                });
                let created = service.create(request.clone()).await.expect("timer");
                let id = &created.schedule_id;
                let (before, pending) = held(&store, id).await;
                assert!(matches!(
                    service
                        .retire_wait_timer(before.clone(), wrong_release)
                        .await,
                    Err(ScheduleDomainError::InvalidSchedule(_))
                ));
                if release == Settled {
                    assert!(NoStoredWait.check_retirement(&before, &[]).is_err());
                    assert!(NoStoredWait.check_retirement(&before, &pending).is_err());
                    assert!(matches!(
                        service.retire_wait_timer(before, NoStoredWait).await,
                        Err(ScheduleDomainError::Store(ScheduleStoreError::Concurrency(
                            _
                        )))
                    ));
                }
                let AcquireScheduleExecutorLeaseOutcome::Acquired(lease) = store
                    .acquire_executor_lease(AcquireScheduleExecutorLeaseRequest {
                        owner_id: "wait-executor".into(),
                        lease_duration: chrono::Duration::minutes(5),
                    })
                    .await
                    .expect("lease")
                else {
                    unreachable!("no other executor")
                };
                let claimed = store
                    .claim_due_occurrences(
                        &lease,
                        ClaimDueRequest {
                            owner_id: "wait-dispatch".into(),
                            limit: 1,
                            lease_duration: chrono::Duration::seconds(60),
                        },
                    )
                    .await
                    .expect("claim");
                let now = claimed.store_now_utc;
                let (inspected, rows) = held(&store, id).await;
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].phase, OccurrencePhase::Claimed);
                release
                    .check_retirement(&inspected, &rows)
                    .expect("a claim alone may be superseded");
                let start = rows[0]
                    .clone()
                    .apply(OccurrenceLifecycleInput::DispatchStarted {
                        correlation_id: Some("wait-race".into()),
                        at_utc: now,
                    })
                    .expect("dispatch");
                let started = store
                    .commit_occurrence_write(start.into_authorized_write())
                    .await
                    .expect("commit dispatch");
                let running = held(&store, id).await;
                assert_eq!(running.0, inspected);
                for evidence in [release, NoStoredWait] {
                    if release == ReleasedCarrier && evidence == NoStoredWait {
                        continue;
                    }
                    assert!(matches!(
                        service.retire_wait_timer(inspected.clone(), evidence).await,
                        Err(ScheduleDomainError::Store(ScheduleStoreError::Concurrency(
                            _
                        )))
                    ));
                    assert_eq!(held(&store, id).await, running);
                }
                let complete = started
                    .successor()
                    .clone()
                    .apply(OccurrenceLifecycleInput::Complete { at_utc: now })
                    .expect("complete");
                let _completed = store
                    .commit_occurrence_write(complete.into_authorized_write())
                    .await
                    .expect("commit completion");
                let deleted = service
                    .retire_wait_timer(
                        inspected,
                        if release == Settled {
                            NoStoredWait
                        } else {
                            release
                        },
                    )
                    .await
                    .expect("this revision has terminal evidence");
                assert_eq!(deleted.phase, SchedulePhase::Deleted);
                assert_eq!(
                    held(&store, id).await.1[0].phase,
                    OccurrencePhase::Completed
                );

                let original = service.create(request).await.expect("another timer");
                let replacement = service
                    .update(
                        &original.schedule_id,
                        UpdateScheduleRequest {
                            target: Some(prompt_target("replacement")),
                            ..UpdateScheduleRequest::default()
                        },
                    )
                    .await
                    .expect("replace timer");
                assert!(matches!(
                    service.retire_wait_timer(original, release).await,
                    Err(ScheduleDomainError::Store(ScheduleStoreError::Concurrency(
                        _
                    )))
                ));
                assert_eq!(held(&store, &replacement.schedule_id).await.0, replacement);
                store.release_executor_lease(lease).await.expect("release");
            }
        }
    }

    /// What a revise leaves of a due time that fired, in `store`: the
    /// schedule's first due time is claimed and its dispatch start is
    /// recorded, and then the schedule is revised. Answers the revised
    /// schedule.
    async fn a_due_time_fired_and_then_a_revise(
        store: &Arc<dyn ScheduleStore>,
        due_at_utc: DateTime<Utc>,
    ) -> Schedule {
        let service = ScheduleService::new(Arc::clone(store));
        let created = service
            .create(hourly(due_at_utc))
            .await
            .expect("create the schedule");
        let AcquireScheduleExecutorLeaseOutcome::Acquired(executor_lease) = store
            .acquire_executor_lease(AcquireScheduleExecutorLeaseRequest {
                owner_id: "fired-read-executor".into(),
                lease_duration: chrono::Duration::minutes(5),
            })
            .await
            .expect("acquire the executor lease")
        else {
            unreachable!("no other executor holds this store")
        };
        let claimed = store
            .claim_due_occurrences(
                &executor_lease,
                ClaimDueRequest {
                    owner_id: "fired-read".into(),
                    limit: 1,
                    lease_duration: chrono::Duration::seconds(60),
                },
            )
            .await
            .expect("claim the due time");
        store
            .release_executor_lease(executor_lease)
            .await
            .expect("release the executor lease");
        let occurrence = claimed
            .transitions
            .into_iter()
            .next()
            .expect("the due time is claimed")
            .successor()
            .clone();
        assert_eq!(occurrence.due_at_utc, due_at_utc);
        let dispatch_start = occurrence
            .apply(OccurrenceLifecycleInput::DispatchStarted {
                correlation_id: Some("fired-read-dispatch".to_string()),
                at_utc: claimed.store_now_utc,
            })
            .expect("a dispatch start");
        let _started = store
            .commit_occurrence_write(dispatch_start.into_authorized_write())
            .await
            .expect("the dispatch start is written");

        let revised = service
            .update(
                &created.schedule_id,
                UpdateScheduleRequest {
                    target: Some(prompt_target("another prompt")),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("revise");
        assert!(revised.revision > created.revision);
        revised
    }

    /// The read a planner makes for the due times an earlier revision fired:
    /// every occurrence of the schedule, ended ones included, that is due at
    /// or after `from_utc`. Each as its revision, its due time, its phase and
    /// whether a delivery was started for it.
    async fn occurrences_due_from(
        store: &Arc<dyn ScheduleStore>,
        schedule_id: &ScheduleId,
        from_utc: DateTime<Utc>,
    ) -> Vec<(ScheduleRevision, DateTime<Utc>, OccurrencePhase, bool)> {
        store
            .list_occurrences(OccurrenceFilter {
                schedule_id: Some(schedule_id.clone()),
                include_terminal: true,
                due_after_utc: Some(from_utc),
                ..OccurrenceFilter::default()
            })
            .await
            .expect("list occurrences")
            .into_iter()
            .map(|occurrence| {
                (
                    occurrence.schedule_revision,
                    occurrence.due_at_utc,
                    occurrence.phase,
                    occurrence.dispatched_at_utc.is_some(),
                )
            })
            .collect()
    }

    /// A planner reads the due times an earlier revision fired from the start
    /// of its walk on, so that none of them is planned again. A due time
    /// fired and the schedule was revised. Read from before the due time, or
    /// from exactly the due time, the old revision's delivered occurrence is
    /// in the answer; read from after it, by a second or by less than a
    /// millisecond, it is not. The in-memory store, given the same schedule
    /// and the same calls, answers each read the same.
    #[tokio::test]
    async fn a_read_from_a_due_time_on_holds_what_an_earlier_revision_fired_as_in_memory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = open(&dir.path().join("schedule.sqlite3"));
        let in_memory: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        // Due five seconds ago, inside the catch-up window: claimable.
        let fired_due_utc = whole_milliseconds(Utc::now() - chrono::Duration::seconds(5));
        let revised = a_due_time_fired_and_then_a_revise(&store, fired_due_utc).await;
        let revised_in_memory = a_due_time_fired_and_then_a_revise(&in_memory, fired_due_utc).await;
        assert_eq!(revised.revision, revised_in_memory.revision);

        let reads = [
            (
                "one second before the due time",
                fired_due_utc - chrono::Duration::seconds(1),
                vec![fired_due_utc],
            ),
            ("exactly the due time", fired_due_utc, vec![fired_due_utc]),
            (
                "half a millisecond after the due time",
                fired_due_utc + chrono::Duration::microseconds(500),
                Vec::new(),
            ),
            (
                "one second after the due time",
                fired_due_utc + chrono::Duration::seconds(1),
                Vec::new(),
            ),
        ];
        for (from, from_utc, fired) in reads {
            let listed = occurrences_due_from(&store, &revised.schedule_id, from_utc).await;
            let fired_by_an_earlier_revision: Vec<_> = listed
                .iter()
                .filter(|(revision, _due_at_utc, _phase, dispatched)| {
                    *revision < revised.revision && *dispatched
                })
                .map(|(_revision, due_at_utc, _phase, _dispatched)| *due_at_utc)
                .collect();
            assert_eq!(
                fired_by_an_earlier_revision, fired,
                "the due times an earlier revision fired, read from {from}: {listed:?}"
            );
            assert_eq!(
                listed,
                occurrences_due_from(&in_memory, &revised_in_memory.schedule_id, from_utc).await,
                "the in-memory store answers the read from {from} the same"
            );
        }
    }
}
