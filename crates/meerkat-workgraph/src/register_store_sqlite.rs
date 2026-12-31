//! The SQLite storage of the responsibility register: the one commit and
//! the reads, in the WorkGraph's own file, at parity with the Memory store
//! (`register_store.rs`).
//!
//! One step is ONE `BEGIN IMMEDIATE` transaction on the store's one file.
//! The transaction takes the write lock before the first read, so two
//! connections that commit a step on one responsibility serialize: the
//! second runs its checks over what the first committed. Inside it the
//! checks run in the order the trait states (the caller's key, the
//! responsibility's version, the work the step stands on being held, the
//! work of every responsibility it creates), reading only; then every row
//! is written and the transaction commits. A check that fails, an error, a
//! dropped connection and a crash all leave the transaction uncommitted,
//! which is nothing written.
//!
//! The register's tables are in the file that holds the WorkGraph's items,
//! so the item a step stands on ([`WorkRegisterHeldWork`]) is read INSIDE
//! that transaction: a claim that was released, or taken by another owner,
//! since the service looked is seen by the commit, and a claim cannot move
//! between that read and the write.
//!
//! The hold ([`WorkRegisterCommitHold`]) is run inside the transaction as
//! well: the store begins it, hands the whole step to the hold, and the
//! step, its `COMMIT` included, runs while the host's answers are held. A
//! hold that does not run the step leaves the transaction to roll back.
//! No transaction crosses an await.
//!
//! As in the Memory store, the service owns the lifecycle and digest.
//! The store checks the step's authority deadline at the write boundary.
//!
//! # A domain of its own, created by the first step that reaches the store
//!
//! The register's tables live under their own schema domain
//! ([`WORKGRAPH_REGISTER_DOMAIN`]). The released `workgraph` domain and its
//! tables are not touched: opening a store, reading it and writing items
//! create nothing, and a store no register step ever reached stays the
//! file an earlier release wrote and opens. The first register step that
//! reaches the store creates the domain, in the ledger runner's own
//! transaction, and then runs in its own: the domain is there from then
//! on, also where that step itself writes nothing (work not held at the
//! commit, a hold that does not run it). An input the service refuses
//! never reaches the store. A read of a file without the domain answers
//! that there is no such record, key or ledger entry.
//!
//! # Order
//!
//! "Oldest first" is the order in which the records were first written:
//! each table has an `ord` of its own that a record keeps for good, so a
//! record written again (a responsibility at its next version, a proposal
//! with an answer, a ruling that was replaced) stays where it was.

#[path = "revision_bindings_sqlite.rs"]
mod bindings;
#[path = "register_writer.rs"]
mod writer;
pub(crate) use writer::RegisterWriter;

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::value::RawValue;

use crate::WorkGraphError;
use crate::order::WorkOrderParty;
use crate::order_service::{WorkOrderHoldAnswer, holds_item};
use crate::register::{
    WorkProposal, WorkProposalId, WorkRegisterEvent, WorkRegisterReceipt, WorkResponsibility,
    WorkResponsibilityId, WorkResponsibilityState, WorkRuling, WorkRulingId,
};
use crate::register_store::{
    WorkProposalCommitment, WorkRegisterCommitHold, WorkRegisterHeldStepOutcome,
    WorkRegisterStepCommit, WorkRegisterStepOutcome, WorkRegisterStore, validate_page_limit,
};
use crate::store::{SqliteWorkGraphStore, hand_over, row_json, select_item};
use crate::types::{WorkAdmissionKey, WorkItemId, WorkNamespace};

fn store_error(error: impl std::fmt::Display) -> WorkGraphError {
    WorkGraphError::Store(error.to_string())
}

/// The schema domain of the register's storage in the store's file: the
/// responsibilities, the proposals, the rulings, the recorded input keys
/// and the register's ledger.
///
/// It is a domain of its own beside the released `workgraph` domain, which
/// it does not touch: a binary that knows no register never reads or
/// writes these tables, and they hold no foreign key into, and no trigger
/// on, the WorkGraph tables. Opening a store does not create it. The first
/// register step does ([`provision_register_storage`]).
pub(crate) const WORKGRAPH_REGISTER_DOMAIN: meerkat_sqlite::SchemaDomain =
    meerkat_sqlite::SchemaDomain {
        name: "workgraph-register",
        migrations: &[meerkat_sqlite::Migration {
            version: 1,
            name: "work-register",
            apply: migration_0001_work_register,
        }],
        initialize_current: migration_0001_work_register,
        allowed_existing_versions: &[1],
        bridge_recoverable_versions: &[],
        released_predecessors: &[],
        owned_objects: &[
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Table,
                name: "workgraph_register_responsibilities",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Index,
                name: "idx_workgraph_register_responsibilities_id",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Index,
                name: "idx_workgraph_register_responsibilities_standing",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Index,
                name: "idx_workgraph_register_responsibilities_parent",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Table,
                name: "workgraph_register_proposals",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Index,
                name: "idx_workgraph_register_proposals_id",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Index,
                name: "idx_workgraph_register_proposals_of",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Table,
                name: "workgraph_register_rulings",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Index,
                name: "idx_workgraph_register_rulings_id",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Index,
                name: "idx_workgraph_register_rulings_of",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Table,
                name: "workgraph_register_keys",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Table,
                name: "workgraph_register_events",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Index,
                name: "idx_workgraph_register_events_scope_seq",
            },
        ],
        retired_objects: &[],
    };

/// `workgraph_register_responsibilities` holds one row per responsibility.
/// The unique index over the work of the rows whose state is `held` lets
/// one responsibility stand for a piece of work and no more, whatever a
/// writer checked.
///
/// `workgraph_register_proposals` and `workgraph_register_rulings` hold one
/// row per proposal and per ruling; a replaced ruling keeps its row, with
/// the state `superseded`.
///
/// `workgraph_register_keys` records each keyed input once, with its
/// receipt. A key belongs to the caller that made the input: `caller_key`
/// is that party's canonical key, and two callers may each record the same
/// key text.
///
/// `workgraph_register_events` is the register's ledger, with a `seq` of
/// its own.
fn migration_0001_work_register(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        r"
        CREATE TABLE IF NOT EXISTS workgraph_register_responsibilities (
            ord INTEGER PRIMARY KEY AUTOINCREMENT,
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            responsibility_id TEXT NOT NULL,
            version INTEGER NOT NULL,
            state TEXT NOT NULL,
            work_id TEXT NOT NULL,
            parent_id TEXT,
            responsibility_json TEXT NOT NULL
        );
        CREATE UNIQUE INDEX IF NOT EXISTS idx_workgraph_register_responsibilities_id
            ON workgraph_register_responsibilities (realm_id, namespace, responsibility_id);
        CREATE UNIQUE INDEX IF NOT EXISTS idx_workgraph_register_responsibilities_standing
            ON workgraph_register_responsibilities (realm_id, namespace, work_id)
            WHERE state = 'held';
        CREATE INDEX IF NOT EXISTS idx_workgraph_register_responsibilities_parent
            ON workgraph_register_responsibilities (realm_id, namespace, parent_id, ord)
            WHERE parent_id IS NOT NULL;

        CREATE TABLE IF NOT EXISTS workgraph_register_proposals (
            ord INTEGER PRIMARY KEY AUTOINCREMENT,
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            proposal_id TEXT NOT NULL,
            responsibility_id TEXT NOT NULL,
            state TEXT NOT NULL,
            proposal_json TEXT NOT NULL
        );
        CREATE UNIQUE INDEX IF NOT EXISTS idx_workgraph_register_proposals_id
            ON workgraph_register_proposals (realm_id, namespace, proposal_id);
        CREATE INDEX IF NOT EXISTS idx_workgraph_register_proposals_of
            ON workgraph_register_proposals (realm_id, namespace, responsibility_id, ord);

        CREATE TABLE IF NOT EXISTS workgraph_register_rulings (
            ord INTEGER PRIMARY KEY AUTOINCREMENT,
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            ruling_id TEXT NOT NULL,
            responsibility_id TEXT NOT NULL,
            proposal_id TEXT NOT NULL,
            state TEXT NOT NULL,
            ruling_json TEXT NOT NULL
        );
        CREATE UNIQUE INDEX IF NOT EXISTS idx_workgraph_register_rulings_id
            ON workgraph_register_rulings (realm_id, namespace, ruling_id);
        CREATE INDEX IF NOT EXISTS idx_workgraph_register_rulings_of
            ON workgraph_register_rulings (realm_id, namespace, responsibility_id, ord);

        CREATE TABLE IF NOT EXISTS workgraph_register_keys (
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            input_key TEXT NOT NULL,
            caller_key TEXT NOT NULL,
            responsibility_id TEXT NOT NULL,
            step TEXT NOT NULL,
            recorded_at_utc TEXT NOT NULL,
            receipt_json TEXT NOT NULL,
            PRIMARY KEY (realm_id, namespace, input_key, caller_key)
        );

        CREATE TABLE IF NOT EXISTS workgraph_register_events (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            responsibility_id TEXT NOT NULL,
            step TEXT NOT NULL,
            at_utc TEXT NOT NULL,
            event_json TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_workgraph_register_events_scope_seq
            ON workgraph_register_events (realm_id, namespace, seq);
        ",
    )
}

/// Give the file its register storage where it has none, and check the one
/// it has. Only a register step calls this, before its own transaction:
/// the ledger's runner owns the transaction that creates a domain. Two
/// connections that both find none race safely there, and the second
/// creates nothing.
///
/// A storage of a version this build does not know, or one whose tables
/// are not this schema, is refused here, before the step reads anything.
fn provision_register_storage(conn: &mut Connection) -> Result<(), WorkGraphError> {
    meerkat_sqlite::apply_domain_migrations(conn, &WORKGRAPH_REGISTER_DOMAIN)
        .map(|_| ())
        .map_err(store_error)
}

/// Whether the file holds the register's storage. A read asks this first
/// and answers "none" for a file without it, creating nothing; a storage
/// this build cannot read is an error, never "none".
fn register_storage_exists(conn: &Connection) -> Result<bool, WorkGraphError> {
    meerkat_sqlite::preflight_domain_version(conn, &WORKGRAPH_REGISTER_DOMAIN)
        .map(|version| version.is_some())
        .map_err(store_error)
}

fn select_responsibility(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    id: &WorkResponsibilityId,
) -> Result<Option<WorkResponsibility>, WorkGraphError> {
    conn.query_row(
        "SELECT responsibility_json FROM workgraph_register_responsibilities
          WHERE realm_id = ?1 AND namespace = ?2 AND responsibility_id = ?3",
        params![realm_id, namespace.as_str(), id.as_str()],
        |row| row_json(row, 0),
    )
    .optional()
    .map_err(store_error)
}

fn select_standing(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    work: &WorkItemId,
) -> Result<Option<WorkResponsibility>, WorkGraphError> {
    conn.query_row(
        "SELECT responsibility_json FROM workgraph_register_responsibilities
          WHERE realm_id = ?1 AND namespace = ?2 AND work_id = ?3 AND state = ?4",
        params![
            realm_id,
            namespace.as_str(),
            work.as_str(),
            WorkResponsibilityState::Held.as_str()
        ],
        |row| row_json(row, 0),
    )
    .optional()
    .map_err(store_error)
}

fn select_proposal(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    id: &WorkProposalId,
) -> Result<Option<WorkProposal>, WorkGraphError> {
    conn.query_row(
        "SELECT proposal_json FROM workgraph_register_proposals
          WHERE realm_id = ?1 AND namespace = ?2 AND proposal_id = ?3",
        params![realm_id, namespace.as_str(), id.as_str()],
        |row| row_json(row, 0),
    )
    .optional()
    .map_err(store_error)
}

fn select_ruling(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    id: &WorkRulingId,
) -> Result<Option<WorkRuling>, WorkGraphError> {
    conn.query_row(
        "SELECT ruling_json FROM workgraph_register_rulings
          WHERE realm_id = ?1 AND namespace = ?2 AND ruling_id = ?3",
        params![realm_id, namespace.as_str(), id.as_str()],
        |row| row_json(row, 0),
    )
    .optional()
    .map_err(store_error)
}

fn select_register_input(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    caller: &WorkOrderParty,
    key: &WorkAdmissionKey,
) -> Result<Option<WorkRegisterReceipt>, WorkGraphError> {
    conn.query_row(
        "SELECT receipt_json FROM workgraph_register_keys
          WHERE realm_id = ?1 AND namespace = ?2 AND input_key = ?3 AND caller_key = ?4",
        params![
            realm_id,
            namespace.as_str(),
            key.as_str(),
            caller.canonical()
        ],
        |row| row_json(row, 0),
    )
    .optional()
    .map_err(store_error)
}

/// Every row's JSON of one query, in the query's order.
fn list_json<T: serde::de::DeserializeOwned>(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<T>, WorkGraphError> {
    let mut stmt = conn.prepare(sql).map_err(store_error)?;
    let rows = stmt
        .query_map(params, |row| row_json::<T>(row, 0))
        .map_err(store_error)?;
    let mut values = Vec::new();
    for row in rows {
        values.push(row.map_err(store_error)?);
    }
    Ok(values)
}

/// Preserve extensions written by newer hosts without copying them to a
/// different decider or seat. Compare the old and new *typed* projections
/// and apply their changes to the original JSON. Unchanged fields and the
/// existing prefix of append-only lists retain even nested, opaque values.
/// Changing a whole object that carries unknown fields is unsafe: refuse
/// this transaction instead of dropping fields or transferring authority.
fn updated_json<T>(
    tx: &Transaction<'_>,
    select: &str,
    key: impl rusqlite::Params,
    record: &T,
) -> Result<String, WorkGraphError>
where
    T: serde::Serialize + serde::de::DeserializeOwned,
{
    let next = serde_json::to_string(record).map_err(store_error)?;
    let Some(stored) = tx
        .query_row(select, key, |row| row.get::<_, String>(0))
        .optional()
        .map_err(store_error)?
    else {
        return Ok(next);
    };
    let previous = serde_json::from_str::<T>(&stored).map_err(store_error)?;
    let known = serde_json::to_string(&previous).map_err(store_error)?;
    if stored == known {
        return Ok(next);
    }
    type Fields = BTreeMap<String, Box<RawValue>>;
    let mut raw: Fields = serde_json::from_str(&stored).map_err(store_error)?;
    let before: Fields = serde_json::from_str(&known).map_err(store_error)?;
    let mut after: Fields = serde_json::from_str(&next).map_err(store_error)?;
    for (name, old) in before {
        let Some(current) = raw.get(&name) else {
            continue;
        };
        let changed = after.get(&name).map(|value| value.get());
        if changed == Some(old.get()) {
            after.remove(&name);
            continue;
        }
        if current.get() != old.get()
            && old.get().starts_with('[')
            && let Some(value) = changed
        {
            let prior: Vec<&RawValue> = serde_json::from_str(old.get()).map_err(store_error)?;
            let mut original: Vec<&RawValue> =
                serde_json::from_str(current.get()).map_err(store_error)?;
            let following: Vec<&RawValue> = serde_json::from_str(value).map_err(store_error)?;
            if original.len() == prior.len()
                && following.len() >= prior.len()
                && prior
                    .iter()
                    .zip(&following)
                    .all(|(l, r)| l.get() == r.get())
            {
                original.extend_from_slice(&following[prior.len()..]);
                let merged = serde_json::value::to_raw_value(&original).map_err(store_error)?;
                after.insert(name, merged);
                continue;
            }
        }
        if current.get() != old.get()
            && serde_json::from_str::<serde_json::Value>(current.get()).map_err(store_error)?
                != serde_json::from_str::<serde_json::Value>(old.get()).map_err(store_error)?
        {
            return Err(store_error(
                "cannot replace a register field carrying unknown data",
            ));
        }
        raw.remove(&name);
    }
    raw.extend(after);
    serde_json::to_string(&raw).map_err(store_error)
}

/// Write one responsibility row: inserted when the step expects none
/// (`expected_version` is `None`), else written over the row at exactly
/// `expected_version`. The version was checked; a row that is not there is
/// a store failure.
fn write_responsibility_tx(
    tx: &Transaction<'_>,
    responsibility: &WorkResponsibility,
    expected_version: Option<u64>,
) -> Result<(), WorkGraphError> {
    let json = updated_json(
        tx,
        "SELECT responsibility_json FROM workgraph_register_responsibilities
         WHERE realm_id = ?1 AND namespace = ?2 AND responsibility_id = ?3",
        params![
            responsibility.realm_id,
            responsibility.namespace.as_str(),
            responsibility.id.as_str()
        ],
        responsibility,
    )?;
    let parent = responsibility
        .parent
        .as_ref()
        .map(WorkResponsibilityId::as_str);
    let changed = match expected_version {
        None => tx.execute(
            "INSERT INTO workgraph_register_responsibilities
                (realm_id, namespace, responsibility_id, version, state, work_id, parent_id,
                 responsibility_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                responsibility.realm_id,
                responsibility.namespace.as_str(),
                responsibility.id.as_str(),
                responsibility.version,
                responsibility.state.as_str(),
                responsibility.work.as_str(),
                parent,
                json,
            ],
        ),
        Some(expected_version) => tx.execute(
            "UPDATE workgraph_register_responsibilities
                SET version = ?4, state = ?5, work_id = ?6, parent_id = ?7,
                    responsibility_json = ?8
              WHERE realm_id = ?1 AND namespace = ?2 AND responsibility_id = ?3
                AND version = ?9",
            params![
                responsibility.realm_id,
                responsibility.namespace.as_str(),
                responsibility.id.as_str(),
                responsibility.version,
                responsibility.state.as_str(),
                responsibility.work.as_str(),
                parent,
                json,
                expected_version,
            ],
        ),
    }
    .map_err(store_error)?;
    if changed != 1 {
        return Err(WorkGraphError::Store(format!(
            "responsibility {} was not at the version its step checked inside the step's own transaction",
            responsibility.id
        )));
    }
    Ok(())
}

/// Write one proposal row: a new one, or the row it has, written over.
fn write_proposal_tx(
    tx: &Transaction<'_>,
    realm_id: &str,
    namespace: &WorkNamespace,
    proposal: &WorkProposal,
) -> Result<(), WorkGraphError> {
    let json = updated_json(
        tx,
        "SELECT proposal_json FROM workgraph_register_proposals
         WHERE realm_id = ?1 AND namespace = ?2 AND proposal_id = ?3",
        params![realm_id, namespace.as_str(), proposal.id.as_str()],
        proposal,
    )?;
    tx.execute(
        "INSERT INTO workgraph_register_proposals
            (realm_id, namespace, proposal_id, responsibility_id, state, proposal_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (realm_id, namespace, proposal_id) DO UPDATE
            SET responsibility_id = excluded.responsibility_id,
                state = excluded.state,
                proposal_json = excluded.proposal_json",
        params![
            realm_id,
            namespace.as_str(),
            proposal.id.as_str(),
            proposal.responsibility.as_str(),
            proposal.state.as_str(),
            json,
        ],
    )
    .map_err(store_error)?;
    Ok(())
}

/// Write one ruling row: a new one, or the row it has, written over.
fn write_ruling_tx(
    tx: &Transaction<'_>,
    realm_id: &str,
    namespace: &WorkNamespace,
    ruling: &WorkRuling,
) -> Result<(), WorkGraphError> {
    let json = updated_json(
        tx,
        "SELECT ruling_json FROM workgraph_register_rulings
         WHERE realm_id = ?1 AND namespace = ?2 AND ruling_id = ?3",
        params![realm_id, namespace.as_str(), ruling.id.as_str()],
        ruling,
    )?;
    tx.execute(
        "INSERT INTO workgraph_register_rulings
            (realm_id, namespace, ruling_id, responsibility_id, proposal_id, state, ruling_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (realm_id, namespace, ruling_id) DO UPDATE
            SET responsibility_id = excluded.responsibility_id,
                proposal_id = excluded.proposal_id,
                state = excluded.state,
                ruling_json = excluded.ruling_json",
        params![
            realm_id,
            namespace.as_str(),
            ruling.id.as_str(),
            ruling.responsibility.as_str(),
            ruling.proposal.as_str(),
            ruling.state.as_str(),
            json,
        ],
    )
    .map_err(store_error)?;
    Ok(())
}

/// One step inside its IMMEDIATE transaction: every check first, in the
/// trait's order and reading only; then every write and the `COMMIT`. Any
/// return before the `COMMIT` drops `tx`, which rolls back.
///
/// The clock is read here, inside the transaction and inside a hold that
/// runs the step: a lease is judged at the instant the step is committed,
/// not at the instant it was handed to the store, so a claim whose lease
/// ran out while the step waited for the file's write lock or for its
/// hold is not held.
fn commit_register_step_tx(
    store: &SqliteWorkGraphStore,
    tx: Transaction<'_>,
    mut step: WorkRegisterStepCommit,
) -> Result<WorkRegisterHeldStepOutcome, WorkGraphError> {
    use WorkRegisterHeldStepOutcome::Step;
    let now = Utc::now();
    let realm_id = step.responsibility.realm_id.clone();
    let namespace = step.responsibility.namespace.clone();
    step.check_event_scope()?;
    step.check_item_reader(|id, reader| {
        crate::store::sqlite_gives_item(&tx, &realm_id, &namespace, id, reader)
    })?;
    if let Some(recorded) = select_register_input(
        &tx,
        &realm_id,
        &namespace,
        &step.caller,
        &step.receipt.identity.key,
    )? {
        return Ok(Step(WorkRegisterStepOutcome::KeyRecorded(recorded)));
    }
    let stored = select_responsibility(&tx, &realm_id, &namespace, &step.responsibility.id)?;
    match (step.expected_version, &stored) {
        (None, None) => {}
        (Some(expected), Some(stored)) if stored.version == expected => {}
        _ => return Ok(Step(WorkRegisterStepOutcome::VersionMoved(stored))),
    }
    for held in &step.held_work {
        let holds = select_item(&tx, &realm_id, &namespace, &held.work)?
            .is_some_and(|item| holds_item(&item, &held.holder, now));
        if !holds {
            return Ok(Step(WorkRegisterStepOutcome::WorkNotHeld(
                held.work.clone(),
            )));
        }
    }
    if step.expected_version.is_none()
        && select_standing(&tx, &realm_id, &namespace, &step.responsibility.work)?.is_some()
    {
        return Ok(Step(WorkRegisterStepOutcome::WorkTaken(
            step.responsibility.work,
        )));
    }
    if let Some(child) = &step.child
        && (child.work == step.responsibility.work
            || select_responsibility(&tx, &realm_id, &namespace, &child.id)?.is_some()
            || select_standing(&tx, &realm_id, &namespace, &child.work)?.is_some())
    {
        return Ok(Step(WorkRegisterStepOutcome::WorkTaken(child.work.clone())));
    }
    write_responsibility_tx(&tx, &step.responsibility, step.expected_version)?;
    if let Some(child) = &step.child {
        write_responsibility_tx(&tx, child, None)?;
    }
    if let Some(proposal) = &step.proposal {
        write_proposal_tx(&tx, &realm_id, &namespace, proposal)?;
    }
    for ruling in &step.rulings {
        write_ruling_tx(&tx, &realm_id, &namespace, ruling)?;
    }
    let receipt_json = serde_json::to_string(&step.receipt).map_err(store_error)?;
    tx.execute(
        "INSERT INTO workgraph_register_keys
            (realm_id, namespace, input_key, caller_key, responsibility_id, step,
             recorded_at_utc, receipt_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            realm_id,
            namespace.as_str(),
            step.receipt.identity.key.as_str(),
            step.caller.canonical(),
            step.receipt.responsibility_id.as_str(),
            step.receipt.step.as_str(),
            step.receipt.at.to_rfc3339(),
            receipt_json,
        ],
    )
    .map_err(store_error)?;
    // The row's `seq` is the entry's position; the stored JSON carries
    // none.
    let event = &mut step.event;
    event.seq = 0;
    let event_json = serde_json::to_string(event).map_err(store_error)?;
    tx.execute(
        "INSERT INTO workgraph_register_events
            (realm_id, namespace, responsibility_id, step, at_utc, event_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            realm_id,
            namespace.as_str(),
            event.responsibility_id.as_str(),
            event.step.as_str(),
            event.at.to_rfc3339(),
            event_json,
        ],
    )
    .map_err(store_error)?;
    // All rows are still private. A term that ended while waiting for
    // the writer or during the write rolls back the receipt and event too.
    if !store.commit_register_write(tx, || step.within_decision_term(Utc::now()))? {
        return Ok(WorkRegisterHeldStepOutcome::NotCurrent);
    }
    Ok(Step(WorkRegisterStepOutcome::Committed))
}

impl SqliteWorkGraphStore {
    /// Carry the whole scoped observation to a worker. No register tables
    /// means no matching records. An unknown schema remains an error.
    async fn read_register<K, T>(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        key: K,
        read: impl FnOnce(&Connection, &str, &WorkNamespace, &K) -> Result<T, WorkGraphError>
        + Send
        + 'static,
    ) -> Result<T, WorkGraphError>
    where
        K: Send + 'static,
        T: Default + Send + 'static,
    {
        let realm_id = realm_id.to_owned();
        let namespace = namespace.clone();
        hand_over(self, move |store| {
            store.observe_register(|conn| {
                if !register_storage_exists(conn)? {
                    return Ok(T::default());
                }
                read(conn, &realm_id, &namespace, &key)
            })
        })
        .await
    }

    fn commit_register_on_this_thread(
        &self,
        step: WorkRegisterStepCommit,
        hold: Option<&dyn WorkRegisterCommitHold>,
    ) -> Result<WorkRegisterHeldStepOutcome, WorkGraphError> {
        self.mutate_register(|conn| {
            provision_register_storage(conn)?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(store_error)?;
            self.verify_register_writer(&tx)?;
            let Some(hold) = hold else {
                return commit_register_step_tx(self, tx, step);
            };
            let mut pending = Some((tx, step));
            let mut result = None;
            let held = hold.commit_while_current(&mut || {
                if let Some((tx, step)) = pending.take() {
                    result = Some(commit_register_step_tx(self, tx, step));
                }
            });
            // A step the hold did not run is still pending: dropping its
            // transaction here rolls it back, with nothing written.
            drop(pending);
            // The write is the fact, whatever the hold answered after it.
            match (result, held) {
                (Some(outcome), _) => outcome,
                (None, WorkOrderHoldAnswer::CouldNotHold) => {
                    Ok(WorkRegisterHeldStepOutcome::CouldNotHold)
                }
                (None, _) => Ok(WorkRegisterHeldStepOutcome::NotCurrent),
            }
        })
    }

    async fn read_responsibility_ids(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        after: Option<&WorkResponsibilityId>,
        limit: usize,
        sql: &'static str,
    ) -> Result<Vec<WorkResponsibilityId>, WorkGraphError> {
        validate_page_limit(limit)?;
        self.read_register(
            realm_id,
            namespace,
            after.cloned(),
            move |conn, realm, ns, after| {
                let mut stmt = conn.prepare(sql).map_err(store_error)?;
                let cursor = after.as_ref().map_or("", WorkResponsibilityId::as_str);
                let ids = stmt
                    .query_map(params![realm, ns.as_str(), cursor, limit], |row| {
                        row.get::<_, String>(0)
                    })
                    .map_err(store_error)?;
                ids.map(|id| {
                    WorkResponsibilityId::new(id.map_err(store_error)?).map_err(store_error)
                })
                .collect()
            },
        )
        .await
    }

    async fn read_register_events(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        after_seq: u64,
        limit: i64,
        within: Option<(&WorkResponsibilityId, u64)>,
    ) -> Result<Vec<WorkRegisterEvent>, WorkGraphError> {
        let after = i64::try_from(after_seq).unwrap_or(i64::MAX);
        let local =
            within.map(|(id, offset)| (id.clone(), i64::try_from(offset).unwrap_or(i64::MAX)));
        self.read_register(
            realm_id,
            namespace,
            (after, limit, local),
            |conn, realm_id, namespace, (after, limit, local)| {
                let (owner, offset) = local.as_ref().map_or((None, 0), |(id, skip)| (Some(id.as_str()), *skip));
                let mut stmt = conn
                    .prepare(
                        "SELECT seq, event_json, responsibility_id
                     FROM workgraph_register_events
                     WHERE realm_id = ?1 AND namespace = ?2 AND seq > ?3
                     AND (?5 IS NULL OR responsibility_id = ?5) ORDER BY seq ASC LIMIT ?4 OFFSET ?6",
                    )
                    .map_err(store_error)?;
                let rows = stmt
                    .query_map(params![realm_id, namespace.as_str(), after, limit, owner, offset], |row| {
                        let mut event = row_json::<WorkRegisterEvent>(row, 1)?;
                        event.seq = row.get(0)?;
                        Ok((event, row.get::<_, String>(2)?))
                    })
                    .map_err(store_error)?;
                let mut events = Vec::new();
                for row in rows {
                    let (event, owner) = row.map_err(store_error)?;
                    if event.realm_id != realm_id
                        || event.namespace != *namespace
                        || event.responsibility_id.as_str() != owner
                    {
                        return Err(store_error(
                            "register event disagrees with its stored scope",
                        ));
                    }
                    events.push(event);
                }
                Ok(events)
            },
        )
        .await
    }
}

#[async_trait]
impl WorkRegisterStore for SqliteWorkGraphStore {
    async fn register_time_utc(&self) -> Result<DateTime<Utc>, WorkGraphError> {
        Ok(Utc::now())
    }

    async fn commit_step(
        &self,
        step: WorkRegisterStepCommit,
        hold: Option<&dyn WorkRegisterCommitHold>,
    ) -> Result<WorkRegisterHeldStepOutcome, WorkGraphError> {
        match hold {
            // A borrowed callback cannot outlive this future.
            Some(hold) => self.commit_register_on_this_thread(step, Some(hold)),
            None => self.commit_step_held(step, None).await,
        }
    }

    async fn commit_step_held(
        &self,
        step: WorkRegisterStepCommit,
        hold: Option<Arc<dyn WorkRegisterCommitHold>>,
    ) -> Result<WorkRegisterHeldStepOutcome, WorkGraphError> {
        hand_over(self, move |store| {
            store.commit_register_on_this_thread(step, hold.as_deref())
        })
        .await
    }

    async fn responsibility_page(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        after: Option<&WorkResponsibilityId>,
        limit: usize,
    ) -> Result<Vec<WorkResponsibilityId>, WorkGraphError> {
        self.read_responsibility_ids(
            realm_id,
            namespace,
            after,
            limit,
            "SELECT responsibility_id FROM workgraph_register_responsibilities
             WHERE realm_id = ?1 AND namespace = ?2 AND responsibility_id > ?3
             ORDER BY responsibility_id ASC LIMIT ?4",
        )
        .await
    }

    async fn operative_candidate_page(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        after: Option<&WorkResponsibilityId>,
        limit: usize,
    ) -> Result<Vec<WorkResponsibilityId>, WorkGraphError> {
        // The index groups local rulings by scope and responsibility.
        // Skip only known historical states where the column agrees with
        // the JSON read by rulings_of. A stale column, unreadable JSON or
        // unknown state must reach the normal authorized readback.
        // Compare whole keys, since json_extract can treat an escaped
        // NUL in a future field name as the end of the key.
        self.read_responsibility_ids(
            realm_id,
            namespace,
            after,
            limit,
            "SELECT DISTINCT responsibility_id FROM workgraph_register_rulings
             WHERE realm_id = ?1 AND namespace = ?2 AND responsibility_id > ?3
               AND CASE WHEN state IN ('superseded', 'revoked', 'spent', 'deleted')
                             AND json_valid(ruling_json)
                        THEN (SELECT count(*) != 1 OR min(value) IS NOT state
                              FROM json_each(ruling_json) WHERE key = 'state')
                        ELSE 1 END
             ORDER BY responsibility_id ASC LIMIT ?4",
        )
        .await
    }

    async fn responsibility_events(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkResponsibilityId,
        offset: u64,
        limit: usize,
    ) -> Result<Vec<WorkRegisterEvent>, WorkGraphError> {
        validate_page_limit(limit)?;
        self.read_register_events(
            realm_id,
            namespace,
            0,
            i64::try_from(limit).map_err(store_error)?,
            Some((id, offset)),
        )
        .await
    }

    async fn register_events_page(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<WorkRegisterEvent>, WorkGraphError> {
        validate_page_limit(limit)?;
        self.read_register_events(
            realm_id,
            namespace,
            after_seq,
            i64::try_from(limit).map_err(store_error)?,
            None,
        )
        .await
    }

    async fn responsibility(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkResponsibilityId,
    ) -> Result<Option<WorkResponsibility>, WorkGraphError> {
        self.read_register(realm_id, namespace, id.clone(), select_responsibility)
            .await
    }

    async fn responsibility_for_work(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        work: &WorkItemId,
    ) -> Result<Option<WorkResponsibility>, WorkGraphError> {
        self.read_register(realm_id, namespace, work.clone(), select_standing)
            .await
    }

    async fn delegated_under(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        parent: &WorkResponsibilityId,
    ) -> Result<Vec<WorkResponsibility>, WorkGraphError> {
        self.read_register(
            realm_id,
            namespace,
            parent.clone(),
            |conn, realm_id, namespace, parent| {
                list_json(
                    conn,
                    "SELECT responsibility_json FROM workgraph_register_responsibilities
                  WHERE realm_id = ?1 AND namespace = ?2 AND parent_id = ?3
                  ORDER BY ord ASC",
                    params![realm_id, namespace.as_str(), parent.as_str()],
                )
            },
        )
        .await
    }

    async fn proposal(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkProposalId,
    ) -> Result<Option<WorkProposal>, WorkGraphError> {
        self.read_register(realm_id, namespace, id.clone(), select_proposal)
            .await
    }

    async fn proposals_of(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        responsibility: &WorkResponsibilityId,
    ) -> Result<Vec<WorkProposal>, WorkGraphError> {
        self.read_register(
            realm_id,
            namespace,
            responsibility.clone(),
            |conn, realm_id, namespace, responsibility| {
                list_json(
                    conn,
                    "SELECT proposal_json FROM workgraph_register_proposals
                  WHERE realm_id = ?1 AND namespace = ?2 AND responsibility_id = ?3
                  ORDER BY ord ASC",
                    params![realm_id, namespace.as_str(), responsibility.as_str()],
                )
            },
        )
        .await
    }

    async fn ruling(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkRulingId,
    ) -> Result<Option<WorkRuling>, WorkGraphError> {
        self.read_register(realm_id, namespace, id.clone(), select_ruling)
            .await
    }

    async fn rulings_of(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        responsibility: &WorkResponsibilityId,
    ) -> Result<Vec<WorkRuling>, WorkGraphError> {
        self.read_register(
            realm_id,
            namespace,
            responsibility.clone(),
            |conn, realm_id, namespace, responsibility| {
                list_json(
                    conn,
                    "SELECT ruling_json FROM workgraph_register_rulings
                  WHERE realm_id = ?1 AND namespace = ?2 AND responsibility_id = ?3
                  ORDER BY ord ASC",
                    params![realm_id, namespace.as_str(), responsibility.as_str()],
                )
            },
        )
        .await
    }

    async fn register_input(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        caller: &WorkOrderParty,
        key: &WorkAdmissionKey,
    ) -> Result<Option<WorkRegisterReceipt>, WorkGraphError> {
        self.read_register(
            realm_id,
            namespace,
            (caller.clone(), key.clone()),
            |conn, realm_id, namespace, (caller, key)| {
                select_register_input(conn, realm_id, namespace, caller, key)
            },
        )
        .await
    }

    async fn proposal_commitment(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        proposer: &WorkOrderParty,
        responsibility: &WorkResponsibilityId,
        proposal: &WorkProposalId,
    ) -> Result<Option<WorkProposalCommitment>, WorkGraphError> {
        self.read_register(
            realm_id,
            namespace,
            (proposer.clone(), responsibility.clone(), proposal.clone()),
            |conn, realm_id, namespace, (proposer, responsibility, proposal)| {
                // Only the existing admission carries the input digest. Two hits
                // suffice to reject ambiguity; never prefer one key over another.
                let mut stmt = conn
                    .prepare(
                        "SELECT receipt_json FROM workgraph_register_keys
                  WHERE realm_id = ?1 AND namespace = ?2 AND caller_key = ?3
                    AND responsibility_id = ?4 AND step = ?5
                    AND json_extract(receipt_json, '$.proposal_id') = ?6 LIMIT 2",
                    )
                    .map_err(store_error)?;
                let mut rows = stmt
                    .query_map(
                        params![
                            realm_id,
                            namespace.as_str(),
                            proposer.canonical(),
                            responsibility.as_str(),
                            crate::WorkRegisterStep::Propose.as_str(),
                            proposal.as_str()
                        ],
                        |row| row_json::<WorkRegisterReceipt>(row, 0),
                    )
                    .map_err(store_error)?;
                let Some(receipt) = rows.next().transpose().map_err(store_error)? else {
                    return Ok(None);
                };
                if rows.next().transpose().map_err(store_error)?.is_some() {
                    return Err(WorkProposalCommitment::ambiguous());
                }
                WorkProposalCommitment::from_receipt(&receipt, responsibility, proposal)
                    .map(Some)
                    .ok_or_else(|| {
                        store_error("proposal admission disagrees with its stored subject")
                    })
            },
        )
        .await
    }

    async fn record_decision_binding(
        &self,
        binding: crate::WorkDecisionBinding,
        audience: crate::WorkGraphAudienceGrant,
        hold: Arc<dyn WorkRegisterCommitHold>,
    ) -> Result<crate::WorkDecisionBinding, WorkGraphError> {
        hand_over(self, move |store| {
            store.mutate_register(|conn| bindings::record(&store, conn, binding, audience, hold))
        })
        .await
    }

    async fn decision_bindings(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        lookup: crate::WorkBindingLookup,
    ) -> Result<Vec<crate::WorkDecisionBinding>, WorkGraphError> {
        self.read_register(realm_id, namespace, lookup, bindings::select)
            .await
    }

    async fn register_events(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkRegisterEvent>, WorkGraphError> {
        self.read_register_events(realm_id, namespace, 0, -1, None)
            .await
    }
}
