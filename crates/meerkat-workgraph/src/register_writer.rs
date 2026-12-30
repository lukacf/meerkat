//! An enrolled register can only serve through its current writer. The host
//! owns one witness outside the database's restore set. A second host cannot
//! acquire the same lease. A copied database with another witness cannot
//! silently enroll because enrollment lives in the database too.
//!
//! Before committing a change, publish and sync its next identity, retaining
//! the previous one for incident review. A crash after SQLite commits is
//! recoverable on open: the database already matches the announced head.
//! A database matching only the previous identity could equally be a restored
//! copy of a decision that was spent. Never infer rollback from that match.
//! Stop writers, preserve both files and recover the matching database from
//! independent history. Do not delete the witness or silently move it back.
//! Restoring both together defeats the independent evidence. The host must
//! keep its witness outside copies, including copies made for promotion.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use meerkat_sqlite::{Migration, SchemaDomain, SchemaObject, SchemaObjectKind};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{SqliteWorkGraphStore, WorkGraphError, store_error};

const DOMAIN: SchemaDomain = SchemaDomain {
    name: "workgraph-register-writer",
    migrations: &[Migration {
        version: 1,
        name: "register-writer",
        apply: initialize,
    }],
    initialize_current: initialize,
    allowed_existing_versions: &[1],
    bridge_recoverable_versions: &[],
    released_predecessors: &[],
    retired_objects: &[],
    owned_objects: &[SchemaObject {
        kind: SchemaObjectKind::Table,
        name: "workgraph_register_writer",
    }],
};

fn initialize(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        "CREATE TABLE workgraph_register_writer (
             singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
             generation INTEGER NOT NULL,
             token TEXT NOT NULL
         );",
    )
}

fn unavailable() -> WorkGraphError {
    store_error("register writer unavailable or continuity not established")
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stamp {
    generation: u64,
    token: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Witness {
    database: PathBuf,
    witness: PathBuf,
    previous: Option<Stamp>,
    head: Stamp,
}

fn enrolled(conn: &Connection) -> Result<bool, WorkGraphError> {
    Ok(meerkat_sqlite::preflight_domain_version(conn, &DOMAIN)
        .map_err(store_error)?
        .is_some())
}

fn current(conn: &Connection) -> Result<Option<Stamp>, WorkGraphError> {
    conn.query_row(
        "SELECT generation, token FROM workgraph_register_writer WHERE singleton = 1",
        [],
        |row| {
            Ok(Stamp {
                generation: row.get(0)?,
                token: row.get(1)?,
            })
        },
    )
    .optional()
    .map_err(store_error)
}

pub(crate) struct RegisterWriter {
    database: PathBuf,
    witness: PathBuf,
    lock_path: PathBuf,
    lease: File,
    // Keep a concurrent read from seeing the next witness with the old snapshot.
    gate: RwLock<()>,
}

impl RegisterWriter {
    fn acquire(database: &Path, witness: &Path) -> Result<Self, WorkGraphError> {
        let database = database.canonicalize().map_err(|_| unavailable())?;
        let parent = witness
            .parent()
            .ok_or_else(unavailable)?
            .canonicalize()
            .map_err(|_| unavailable())?;
        let name = witness.file_name().ok_or_else(unavailable)?;
        let witness = parent.join(name);
        let mut lock_name = name.to_os_string();
        lock_name.push(".lock");
        let lock_path = parent.join(lock_name);
        if database == witness || database == lock_path {
            return Err(unavailable());
        }
        let lease = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(|_| unavailable())?;
        lease.try_lock().map_err(|_| unavailable())?;
        Ok(Self {
            database,
            witness,
            lock_path,
            lease,
            gate: RwLock::new(()),
        })
    }

    fn verify(&self, database: &Path, conn: &Connection) -> Result<Witness, WorkGraphError> {
        let held = self.lease.metadata().map_err(|_| unavailable())?;
        let named = fs::symlink_metadata(&self.lock_path).map_err(|_| unavailable())?;
        if !held.is_file()
            || !named.is_file()
            || database.canonicalize().map_err(|_| unavailable())? != self.database
        {
            return Err(unavailable());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if held.dev() != named.dev() || held.ino() != named.ino() {
                return Err(unavailable());
            }
        }
        let bytes = fs::read(&self.witness).map_err(|_| unavailable())?;
        let witness: Witness = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
        let actual = current(conn)?.ok_or_else(unavailable)?;
        if witness.database != self.database
            || witness.witness != self.witness
            || witness.head != actual
        {
            return Err(unavailable());
        }
        Ok(witness)
    }

    fn publish(&self, tx: &Transaction<'_>, previous: Option<Stamp>) -> Result<(), WorkGraphError> {
        let generation = previous
            .as_ref()
            .map_or(0, |s| s.generation)
            .checked_add(1)
            .ok_or_else(unavailable)?;
        let head = Stamp {
            generation,
            token: Uuid::new_v4().to_string(),
        };
        tx.execute(
            "INSERT OR REPLACE INTO workgraph_register_writer
             (singleton, generation, token) VALUES (1, ?1, ?2)",
            params![generation, head.token],
        )
        .map_err(store_error)?;
        self.write_witness(&Witness {
            database: self.database.clone(),
            witness: self.witness.clone(),
            previous,
            head,
        })
    }

    fn write_witness(&self, value: &Witness) -> Result<(), WorkGraphError> {
        let bytes = serde_json::to_vec(value).map_err(store_error)?;
        let parent = self.witness.parent().ok_or_else(unavailable)?;
        let temp = parent.join(format!(".register-{}.tmp", Uuid::new_v4()));
        let mut file = File::create_new(&temp).map_err(|_| unavailable())?;
        let result = (|| -> std::io::Result<()> {
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, &self.witness)?;
            #[cfg(unix)]
            File::open(parent)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
            return Err(unavailable());
        }
        Ok(())
    }
}

impl SqliteWorkGraphStore {
    /// Enroll this database or resume its current register writer. Call at
    /// host startup before serving. The witness is an operator-owned file in
    /// an existing directory outside the database's backup and restore set.
    /// The lock is held until the last store view or worker is dropped.
    /// A mismatch requires independent recovery, never automatic adoption.
    /// Unenrolled embedded stores retain their prior behavior.
    pub fn claim_register_writer(&self, witness: impl AsRef<Path>) -> Result<(), WorkGraphError> {
        if self.register_writer.get().is_some() {
            return Err(unavailable());
        }
        let writer = RegisterWriter::acquire(self.path(), witness.as_ref())?;
        self.with_connection(|conn| {
            let exists = writer.witness.try_exists().map_err(|_| unavailable())?;
            if enrolled(conn)? {
                writer.verify(self.path(), conn)?;
            } else {
                if exists {
                    return Err(unavailable());
                }
                meerkat_sqlite::apply_domain_migrations(conn, &DOMAIN).map_err(store_error)?;
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(store_error)?;
                if current(&tx)?.is_some() {
                    return Err(unavailable());
                }
                writer.publish(&tx, None)?;
                tx.commit().map_err(store_error)?;
            }
            Ok(())
        })?;
        self.register_writer.set(writer).map_err(|_| unavailable())
    }

    pub(super) fn verify_register_writer(&self, conn: &Connection) -> Result<(), WorkGraphError> {
        match (self.register_writer.get(), enrolled(conn)?) {
            (None, false) => Ok(()),
            (Some(writer), true) => writer.verify(self.path(), conn).map(|_| ()),
            _ => Err(unavailable()),
        }
    }

    pub(super) fn observe_register<T>(
        &self,
        read: impl FnOnce(&Connection) -> Result<T, WorkGraphError>,
    ) -> Result<T, WorkGraphError> {
        let _guard = self
            .register_writer
            .get()
            .map(|w| w.gate.read())
            .transpose()
            .map_err(|_| unavailable())?;
        self.with_observation(|conn| {
            self.verify_register_writer(conn)?;
            read(conn)
        })
    }

    pub(super) fn mutate_register<T>(
        &self,
        write: impl FnOnce(&mut Connection) -> Result<T, WorkGraphError>,
    ) -> Result<T, WorkGraphError> {
        let _guard = self
            .register_writer
            .get()
            .map(|w| w.gate.write())
            .transpose()
            .map_err(|_| unavailable())?;
        self.with_connection(|conn| {
            self.verify_register_writer(conn)?;
            write(conn)
        })
    }

    /// Check time-sensitive terms after the potentially slow witness sync.
    /// Only a known rollback before calling COMMIT can restore the old witness.
    /// An uncertain COMMIT instead leaves the announced head for recovery.
    pub(super) fn commit_register_write(
        &self,
        tx: Transaction<'_>,
        still_current: impl FnOnce() -> bool,
    ) -> Result<bool, WorkGraphError> {
        if let Some(writer) = self.register_writer.get() {
            let previous = writer.verify(self.path(), &tx)?;
            writer.publish(&tx, Some(previous.head.clone()))?;
            if !still_current() {
                tx.rollback().map_err(store_error)?;
                writer.write_witness(&previous)?;
                return Ok(false);
            }
        } else if !still_current() {
            return Ok(false);
        }
        tx.commit().map_err(store_error)?;
        Ok(true)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_known_rollback_restores_the_witness_but_a_crash_before_commit_is_ambiguous() {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("graph.sqlite");
        let witness = dir.path().join("host.witness");
        let store = SqliteWorkGraphStore::open(&database).unwrap();
        store.claim_register_writer(&witness).unwrap();
        let before = fs::read(&witness).unwrap();
        store
            .mutate_register(|conn| {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(store_error)?;
                assert!(!store.commit_register_write(tx, || false)?);
                Ok(())
            })
            .unwrap();
        assert_eq!(fs::read(&witness).unwrap(), before);

        store
            .mutate_register(|conn| {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(store_error)?;
                let writer = store.register_writer.get().unwrap();
                let head = writer.verify(&database, &tx)?.head;
                writer.publish(&tx, Some(head))?;
                // Losing the process here leaves SQLite at the previous head.
                drop(tx);
                Ok(())
            })
            .unwrap();
        let pending = fs::read(&witness).unwrap();
        assert_ne!(pending, before);
        assert!(store.observe_register(|_| Ok(())).is_err());
        drop(store);
        let next = SqliteWorkGraphStore::open(&database).unwrap();
        assert!(next.claim_register_writer(&witness).is_err());
        assert_eq!(fs::read(&witness).unwrap(), pending);
    }
}
