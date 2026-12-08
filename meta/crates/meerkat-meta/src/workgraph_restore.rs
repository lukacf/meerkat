//! The declared restore of a state directory's WorkGraph attention ledger:
//! what `meta_gateway storage-declare-restore` runs.
//!
//! A restore of a state directory is a file copy: nothing in the product
//! watches it happen. A store whose host opted in to the attention weighing
//! ledger (`[tools] workgraph_attention_ledger_enabled`) keeps, in that
//! ledger, what was started for each attention binding. Put back from an
//! older copy, the ledger no longer says what was started after the copy
//! was taken. The host's continuity witness, a file the host keeps outside
//! the state directory (`[tools] workgraph_attention_continuity_witness_dir`),
//! is what notices: its counts and the ledger's then differ, and nothing is
//! started from the ledger.
//!
//! The supported way to bring such a copy back into use is to declare it,
//! once, after the files are in place and before a gateway starts on them.
//! The declaration raises the ledger's epoch, so every row written before
//! it starts nothing and each binding stays closed until an operator
//! reconciles it, and it seats the witness on the ledger again. The same
//! command opens a ledger that was made while the host held no witness (an
//! opted-in host with no directory, or one whose directory was refused):
//! such a ledger starts nothing until it is declared with the witness
//! directory given.
//!
//! The declaration is the store's own act
//! ([`meerkat::SqliteWorkGraphStore::declare_attention_ledger_restored`]).
//! This module only brings it to an operator: it refuses a directory a
//! runtime is using, takes the directory's maintenance fence, gives the
//! store the witness when a directory for it was named, makes the one call
//! and reports what the store answered. It decides nothing about the ledger
//! and reads none of its tables.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use crate::storage_layout::MetaStorageLayout;
use crate::storage_migrate::MetaMaintenanceFence;
use crate::storage_migrate_native::NativeMigrateRefusal;

/// How long the declaration waits for in-flight store operations to drain
/// before it refuses.
const FENCE_DRAIN_DEADLINE: Duration = Duration::from_secs(10);

/// What a declaration did with the continuity witness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DeclaredWitness {
    /// The witness in the named directory was held and the declaration
    /// seated it on the ledger at the new epoch.
    Seated,
    /// No witness directory was named: the epoch was raised and no witness
    /// was seated. A host that keeps a witness finds it not carrying this
    /// ledger and starts nothing from it, until a declaration names the
    /// directory.
    NotGiven,
}

/// What a run of the declared restore did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum DeclareRestoreOutcome {
    /// The state directory holds no WorkGraph store: nothing to declare.
    NoStore,
    /// A dry run: the directory holds a WorkGraph store and no runtime is
    /// using it. Nothing was written and NOTHING IS DECLARED; an apply run
    /// declares.
    WouldDeclare,
    /// The store holds no attention ledger, so it holds no record of a
    /// start: nothing was written to it.
    NoLedger,
    /// Declared. The ledger's epoch is now `epoch`; every row written
    /// before this run starts nothing until it is reconciled.
    Declared {
        epoch: u64,
        witness: DeclaredWitness,
    },
    /// Refused before the store was asked: nothing was written to it, and
    /// `reason` says why.
    Refused { reason: String },
    /// The store was asked and answered an error. The store raises the
    /// epoch before it seats the witness, so the ledger may hold the raised
    /// epoch with no witness seated; it then starts nothing. Run the
    /// command again.
    Incomplete { reason: String },
}

/// The report of one run, printed by the verb (as text or as JSON).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeclareRestoreReport {
    pub state_dir: PathBuf,
    /// The WorkGraph store file the run is about.
    pub store: PathBuf,
    /// The witness directory the run was given, as given.
    pub witness_dir: Option<PathBuf>,
    /// Whether this was an apply run. A dry run writes nothing.
    pub applied: bool,
    pub outcome: DeclareRestoreOutcome,
}

impl DeclareRestoreReport {
    /// Whether the run did not do what it was asked (the verb's exit code
    /// 1): it was refused, or the store answered an error.
    pub fn is_failure(&self) -> bool {
        matches!(
            self.outcome,
            DeclareRestoreOutcome::Refused { .. } | DeclareRestoreOutcome::Incomplete { .. }
        )
    }
}

fn runtime_refusal(refusal: NativeMigrateRefusal) -> String {
    match refusal {
        NativeMigrateRefusal::RuntimeInUse { file } => format!(
            "a runtime is using the state directory (it holds {file}); stop the gateway first"
        ),
        NativeMigrateRefusal::RuntimeLockUnreadable { file, detail } => {
            format!("the runtime lock {file} could not be read: {detail}")
        }
        // The lock check returns only the two refusals above; any other is
        // reported in its own serialized form.
        other => serde_json::to_string(&other).unwrap_or_else(|error| error.to_string()),
    }
}

/// Declare that the WorkGraph store of `state_dir` was put back from an
/// older copy. `witness_dir` is the host's continuity witness directory
/// (the value of `[tools] workgraph_attention_continuity_witness_dir`); with
/// it the declaration seats the witness on the ledger. With `apply` false
/// nothing is written: the run only checks that an apply run could act.
///
/// Running it again declares again: the epoch rises once more, and whatever
/// was reconciled since the last declaration is closed again. That is safe
/// and is never a no-op.
///
/// Blocking: it takes file locks and opens the store.
pub fn declare_workgraph_restore(
    state_dir: &Path,
    witness_dir: Option<&Path>,
    apply: bool,
) -> DeclareRestoreReport {
    let layout = MetaStorageLayout::with_injected_roots(state_dir.to_path_buf(), None);
    let store_path = layout.workgraph_db();
    let report = |outcome| DeclareRestoreReport {
        state_dir: state_dir.to_path_buf(),
        store: store_path.clone(),
        witness_dir: witness_dir.map(Path::to_path_buf),
        applied: apply,
        outcome,
    };
    let refused = |reason: String| report(DeclareRestoreOutcome::Refused { reason });

    if !state_dir.is_dir() {
        return refused(format!("{} is not a directory", state_dir.display()));
    }
    if !store_path.exists() {
        return report(DeclareRestoreOutcome::NoStore);
    }
    // Held to the end of the run, so no runtime starts on the directory
    // between the check and the declaration.
    let _runtime_locks =
        match crate::storage_migrate_native::census::exclude_live_runtimes(state_dir) {
            Ok(locks) => locks,
            Err(refusal) => return refused(runtime_refusal(refusal)),
        };
    if !apply {
        return report(DeclareRestoreOutcome::WouldDeclare);
    }
    // A process with the stores open and no runtime hosted holds no runtime
    // lock; the fence keeps it out of the store while the epoch is raised.
    let _fence = match MetaMaintenanceFence::acquire(state_dir, FENCE_DRAIN_DEADLINE) {
        Ok(fence) => fence,
        Err(error) => {
            return refused(format!(
                "the state directory's maintenance fence could not be taken: {error}"
            ));
        }
    };
    let store = match meerkat::SqliteWorkGraphStore::open(&store_path) {
        Ok(store) => store,
        Err(error) => {
            return refused(format!(
                "the WorkGraph store {} could not be opened: {error}",
                store_path.display()
            ));
        }
    };
    // The witness goes on this handle before the declaration: the
    // declaration seats the witness the store holds, and no other.
    let witness = match witness_dir {
        Some(directory) => {
            if let Err(refusal) = crate::workgraph_wiring::hold_attention_continuity_witness(
                &store, state_dir, directory,
            ) {
                return refused(format!(
                    "the continuity witness in {} could not be held: {refusal}",
                    directory.display()
                ));
            }
            DeclaredWitness::Seated
        }
        None => DeclaredWitness::NotGiven,
    };
    match store.declare_attention_ledger_restored() {
        Ok(Some(epoch)) => report(DeclareRestoreOutcome::Declared { epoch, witness }),
        Ok(None) => report(DeclareRestoreOutcome::NoLedger),
        Err(error) => report(DeclareRestoreOutcome::Incomplete {
            reason: format!("the store did not complete the declaration: {error}"),
        }),
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn store_path(state_dir: &Path) -> PathBuf {
        state_dir.join(crate::workgraph_wiring::WORKGRAPH_STORE_FILE)
    }

    /// Every object of a store file and every row of its schema record.
    fn file_schema(path: &Path) -> (Vec<String>, Vec<String>) {
        let conn =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .expect("open the store file read-only");
        let rows = |sql: &str| -> Vec<String> {
            let mut statement = conn.prepare(sql).expect("prepare");
            statement
                .query_map([], |row| row.get::<_, String>(0))
                .expect("query")
                .collect::<Result<Vec<_>, _>>()
                .expect("rows")
        };
        (
            rows(
                "SELECT type || ' ' || name || ' ' || COALESCE(sql, '') FROM sqlite_master \
                 ORDER BY type, name",
            ),
            rows("SELECT domain || ' ' || version FROM meerkat_schema ORDER BY domain"),
        )
    }

    /// The file names in a directory, sorted.
    fn names_in(directory: &Path) -> Vec<String> {
        let mut names = std::fs::read_dir(directory)
            .expect("read the directory")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    /// A host's start on `state_dir`, as a gateway runs it: the store is
    /// opened for the host's configuration and the start steps run. The
    /// service is dropped at the end, as a stopped gateway's is.
    async fn host_start(state_dir: &Path, host_config: &str) {
        try_host_start(state_dir, host_config)
            .await
            .expect("the start steps");
    }

    /// [`host_start`], with the start steps' answer: a host may be refused.
    async fn try_host_start(
        state_dir: &Path,
        host_config: &str,
    ) -> Result<(), meerkat::WorkGraphError> {
        let attention =
            meerkat::WorkGraphAttentionHostKeys::from_toml_str(host_config).expect("host config");
        let service = crate::workgraph_wiring::open_workgraph_service_for_host(
            state_dir, "restore", &attention,
        )
        .expect("the store opens");
        crate::workgraph_wiring::run_workgraph_start_steps(&service, Default::default())
            .await
            .map(|_| ())
    }

    fn opted_in(witness_dir: Option<&Path>) -> String {
        let mut config = "[tools]\nworkgraph_attention_ledger_enabled = true\n".to_string();
        if let Some(directory) = witness_dir {
            config.push_str(&format!(
                "workgraph_attention_continuity_witness_dir = \"{}\"\n",
                directory.display()
            ));
        }
        config
    }

    /// A directory with no WorkGraph store has nothing to declare, and a
    /// path that is no directory is refused; neither run creates a file.
    #[test]
    fn a_directory_without_a_store_has_nothing_to_declare() {
        let dir = tempfile::tempdir().expect("tempdir");
        for apply in [false, true] {
            let report = declare_workgraph_restore(dir.path(), None, apply);
            assert_eq!(report.outcome, DeclareRestoreOutcome::NoStore, "{report:?}");
            assert_eq!(report.applied, apply);
            assert_eq!(report.store, store_path(dir.path()));
            assert!(!report.is_failure());
        }
        assert!(!store_path(dir.path()).exists(), "no store was created");

        let missing = dir.path().join("not-there");
        let report = declare_workgraph_restore(&missing, None, true);
        assert!(report.is_failure(), "{report:?}");
        assert!(!missing.exists(), "nothing was created");
    }

    /// On a store with no ledger a dry run says an apply run would act and
    /// an apply run says there is no ledger; neither changes the file: it
    /// holds the objects and the schema record `open` left, and nothing of
    /// a ledger. The declaration never creates one.
    #[test]
    fn a_store_without_a_ledger_is_left_as_it_was() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = store_path(dir.path());
        drop(meerkat::SqliteWorkGraphStore::open(&path).expect("a store"));
        let before = file_schema(&path);

        let dry = declare_workgraph_restore(dir.path(), None, false);
        assert_eq!(dry.outcome, DeclareRestoreOutcome::WouldDeclare, "{dry:?}");
        assert!(!dry.applied);
        assert_eq!(file_schema(&path), before);

        let applied = declare_workgraph_restore(dir.path(), None, true);
        assert_eq!(
            applied.outcome,
            DeclareRestoreOutcome::NoLedger,
            "{applied:?}"
        );
        assert!(applied.applied);
        assert!(!applied.is_failure());
        assert_eq!(file_schema(&path), before, "no ledger was created");
    }

    /// A directory a runtime is using is refused, dry or applied, and
    /// nothing is written: a Meta runtime holds `meta-runtime.lock`, which
    /// the check finds held.
    #[test]
    fn a_directory_a_runtime_is_using_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = store_path(dir.path());
        drop(meerkat::SqliteWorkGraphStore::open(&path).expect("a store"));
        let before = file_schema(&path);
        let lock_path = dir.path().join("meta-runtime.lock");
        let lock = std::fs::File::create(&lock_path).expect("runtime lock file");
        lock.lock().expect("hold the runtime lock");

        for apply in [false, true] {
            let report = declare_workgraph_restore(dir.path(), None, apply);
            match &report.outcome {
                DeclareRestoreOutcome::Refused { reason } => {
                    assert!(reason.contains("a runtime is using"), "{reason}");
                    assert!(reason.contains("meta-runtime.lock"), "{reason}");
                }
                other => panic!("expected a refusal, got {other:?}"),
            }
            assert!(report.is_failure());
        }
        assert_eq!(file_schema(&path), before);

        // Released: the same directory is taken.
        drop(lock);
        let report = declare_workgraph_restore(dir.path(), None, false);
        assert_eq!(report.outcome, DeclareRestoreOutcome::WouldDeclare);
    }

    /// THE DECLARATION RAISES THE EPOCH AND SEATS THE WITNESS. An opted-in
    /// host with a witness directory starts once and stops: the ledger is
    /// there and the witness is enrolled. A dry run writes nothing to the
    /// store or the witness directory. An apply run with the directory
    /// declares: the epoch rises, and the report says the witness was
    /// seated. A second apply run declares again, one epoch on. An apply run
    /// without the directory raises the epoch and says no witness was given.
    /// After each, the host starts again and holds its witness.
    #[tokio::test]
    async fn a_declaration_raises_the_epoch_and_seats_the_witness() {
        let state = tempfile::tempdir().expect("state dir");
        let witness = tempfile::tempdir().expect("witness dir");
        let config = opted_in(Some(witness.path()));
        host_start(state.path(), &config).await;
        let path = store_path(state.path());
        let made = file_schema(&path);
        let witness_names = names_in(witness.path());
        assert!(
            witness_names.iter().any(|name| name.ends_with(".witness")),
            "the host's start enrolled the witness: {witness_names:?}"
        );

        let dry = declare_workgraph_restore(state.path(), Some(witness.path()), false);
        assert_eq!(dry.outcome, DeclareRestoreOutcome::WouldDeclare, "{dry:?}");
        assert_eq!(dry.witness_dir.as_deref(), Some(witness.path()));
        assert_eq!(file_schema(&path), made);
        assert_eq!(names_in(witness.path()), witness_names);

        let first = declare_workgraph_restore(state.path(), Some(witness.path()), true);
        let DeclareRestoreOutcome::Declared {
            epoch: first_epoch,
            witness: DeclaredWitness::Seated,
        } = first.outcome
        else {
            panic!("expected a declaration with the witness seated, got {first:?}");
        };
        assert!(!first.is_failure());
        assert_eq!(file_schema(&path), made, "the declaration makes no object");

        let second = declare_workgraph_restore(state.path(), Some(witness.path()), true);
        assert_eq!(
            second.outcome,
            DeclareRestoreOutcome::Declared {
                epoch: first_epoch + 1,
                witness: DeclaredWitness::Seated
            },
            "running it again declares again"
        );

        let bare = declare_workgraph_restore(state.path(), None, true);
        assert_eq!(
            bare.outcome,
            DeclareRestoreOutcome::Declared {
                epoch: first_epoch + 2,
                witness: DeclaredWitness::NotGiven
            }
        );
        assert_eq!(bare.witness_dir, None);

        // The verb's hold ended with each run: the host holds its witness.
        host_start(state.path(), &config).await;
    }

    /// A WITNESS THAT CANNOT BE HELD REFUSES THE DECLARATION BEFORE THE STORE
    /// IS ASKED. A directory inside the state directory, one that is not
    /// there, and a witness another holder has open are each refused with
    /// the reason, and the ledger's epoch is what it was: the next
    /// declaration that succeeds is the first.
    #[tokio::test]
    async fn a_witness_that_cannot_be_held_refuses_the_declaration() {
        let state = tempfile::tempdir().expect("state dir");
        let witness = tempfile::tempdir().expect("witness dir");
        let config = opted_in(Some(witness.path()));
        host_start(state.path(), &config).await;

        let inside = state.path().join("witness");
        std::fs::create_dir(&inside).expect("a directory inside the state dir");
        let missing = witness.path().join("not-mounted");
        for (directory, expected) in [
            (inside.as_path(), "inside the restored root"),
            (missing.as_path(), "cannot be resolved"),
        ] {
            let report = declare_workgraph_restore(state.path(), Some(directory), true);
            match &report.outcome {
                DeclareRestoreOutcome::Refused { reason } => {
                    assert!(reason.contains(expected), "{reason}");
                }
                other => panic!("expected a refusal, got {other:?}"),
            }
        }
        assert!(!missing.exists(), "the directory was not created");
        assert!(names_in(&inside).is_empty(), "nothing was written inside");

        // Another holder: a second handle of the store, holding the witness
        // as a process with the stores open and no runtime lock would.
        let holder =
            Arc::new(meerkat::SqliteWorkGraphStore::open(store_path(state.path())).expect("open"));
        crate::workgraph_wiring::hold_attention_continuity_witness(
            &holder,
            state.path(),
            witness.path(),
        )
        .expect("the first holder");
        // The same handle again keeps the witness it took and answers Ok;
        // another handle is refused, typed.
        crate::workgraph_wiring::hold_attention_continuity_witness(
            &holder,
            state.path(),
            witness.path(),
        )
        .expect("a handle that holds its witness keeps it");
        let other = meerkat::SqliteWorkGraphStore::open(store_path(state.path())).expect("open");
        let refusal = crate::workgraph_wiring::hold_attention_continuity_witness(
            &other,
            state.path(),
            witness.path(),
        )
        .expect_err("one holder at a time");
        assert_eq!(refusal.kind(), "not_held", "{refusal}");
        assert!(refusal.to_string().contains("another holder"), "{refusal}");
        assert_eq!(
            serde_json::to_value(&refusal).expect("serialize")["kind"],
            "not_held"
        );
        drop(other);
        let held = declare_workgraph_restore(state.path(), Some(witness.path()), true);
        match &held.outcome {
            DeclareRestoreOutcome::Refused { reason } => {
                assert!(reason.contains("another holder"), "{reason}");
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
        drop(holder);

        let first = declare_workgraph_restore(state.path(), Some(witness.path()), true);
        let DeclareRestoreOutcome::Declared { epoch, .. } = first.outcome else {
            panic!("expected a declaration, got {first:?}");
        };
        let again = declare_workgraph_restore(state.path(), Some(witness.path()), true);
        assert_eq!(
            again.outcome,
            DeclareRestoreOutcome::Declared {
                epoch: epoch + 1,
                witness: DeclaredWitness::Seated
            },
            "the refused runs raised nothing"
        );
    }

    /// A HOST THAT NAMES NO WITNESS DIRECTORY MAKES NO LEDGER TO DECLARE. An
    /// opted-in host that names no directory does not start and makes no
    /// ledger, so the declaration finds none: it makes no ledger and writes
    /// no witness, with a directory too. The host that names the directory
    /// then starts, and its first start makes the ledger with the witness
    /// enrolled.
    #[tokio::test]
    async fn a_host_that_names_no_witness_directory_makes_no_ledger_to_declare() {
        let state = tempfile::tempdir().expect("state dir");
        let witness = tempfile::tempdir().expect("witness dir");
        let refused = try_host_start(state.path(), &opted_in(None))
            .await
            .expect_err("an opted-in host that names no witness directory");
        assert!(
            refused
                .to_string()
                .contains("was given no continuity witness"),
            "{refused}"
        );
        let left = file_schema(&store_path(state.path()));

        let report = declare_workgraph_restore(state.path(), Some(witness.path()), true);
        assert_eq!(
            report.outcome,
            DeclareRestoreOutcome::NoLedger,
            "{report:?}"
        );
        assert_eq!(file_schema(&store_path(state.path())), left);
        assert!(
            names_in(witness.path())
                .iter()
                .all(|name| !name.ends_with(".witness")),
            "no witness was written: {:?}",
            names_in(witness.path())
        );

        host_start(state.path(), &opted_in(Some(witness.path()))).await;
        let names = names_in(witness.path());
        assert!(
            names.iter().any(|name| name.ends_with(".witness")),
            "the first start enrolled the witness: {names:?}"
        );
    }

    /// The report's JSON form names the outcome by kind.
    #[test]
    fn the_report_serializes_its_outcome_by_kind() {
        let report = DeclareRestoreReport {
            state_dir: PathBuf::from("/state"),
            store: PathBuf::from("/state/workgraph.sqlite3"),
            witness_dir: Some(PathBuf::from("/witness")),
            applied: true,
            outcome: DeclareRestoreOutcome::Declared {
                epoch: 2,
                witness: DeclaredWitness::Seated,
            },
        };
        assert_eq!(
            serde_json::to_value(&report).expect("serialize"),
            serde_json::json!({
                "state_dir": "/state",
                "store": "/state/workgraph.sqlite3",
                "witness_dir": "/witness",
                "applied": true,
                "outcome": { "kind": "declared", "epoch": 2, "witness": "seated" }
            })
        );
        assert_eq!(
            serde_json::to_value(DeclareRestoreOutcome::WouldDeclare).expect("serialize"),
            serde_json::json!({ "kind": "would_declare" })
        );
        assert_eq!(
            serde_json::to_value(DeclareRestoreOutcome::Declared {
                epoch: 3,
                witness: DeclaredWitness::NotGiven
            })
            .expect("serialize"),
            serde_json::json!({ "kind": "declared", "epoch": 3, "witness": "not_given" })
        );
    }
}
