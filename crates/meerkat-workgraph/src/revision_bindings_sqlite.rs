//! An additive index in the register's own file. Older register writers
//! cannot discard these pins by rewriting proposals or rulings.
use super::{list_json, select_responsibility, select_ruling, store_error};
use crate::register_service::revision_bindings::held_insert;
use crate::{
    WorkBindingLookup, WorkDecisionBinding, WorkGraphAudienceGrant, WorkGraphError, WorkNamespace,
    WorkRegisterCommitHold,
};
use chrono::Utc;
use meerkat_sqlite::{Migration, SchemaDomain, SchemaObject, SchemaObjectKind};
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use std::sync::Arc;

const DOMAIN: SchemaDomain = SchemaDomain {
    name: "workgraph-register-bindings",
    migrations: &[Migration {
        version: 1,
        name: "revision-bindings",
        apply: initialize,
    }],
    initialize_current: initialize,
    allowed_existing_versions: &[1],
    bridge_recoverable_versions: &[],
    released_predecessors: &[],
    retired_objects: &[],
    owned_objects: &[
        SchemaObject {
            kind: SchemaObjectKind::Table,
            name: "workgraph_register_bindings",
        },
        SchemaObject {
            kind: SchemaObjectKind::Index,
            name: "idx_workgraph_register_bindings_revision",
        },
        SchemaObject {
            kind: SchemaObjectKind::Index,
            name: "idx_workgraph_register_bindings_ruling",
        },
    ],
};

fn initialize(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        "CREATE TABLE workgraph_register_bindings (
            ord INTEGER PRIMARY KEY,
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            revision_json TEXT NOT NULL,
            ruling_id TEXT NOT NULL,
            binding_json TEXT NOT NULL
         );
         CREATE UNIQUE INDEX idx_workgraph_register_bindings_revision
             ON workgraph_register_bindings (realm_id, namespace, revision_json);
         CREATE INDEX idx_workgraph_register_bindings_ruling
             ON workgraph_register_bindings (realm_id, namespace, ruling_id, ord);",
    )
}

pub(super) fn select(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    lookup: &WorkBindingLookup,
) -> Result<Vec<WorkDecisionBinding>, WorkGraphError> {
    if meerkat_sqlite::preflight_domain_version(conn, &DOMAIN)
        .map_err(store_error)?
        .is_none()
    {
        return Ok(Vec::new());
    }
    let (sql, key) = match lookup {
        WorkBindingLookup::Revision(r) => (
            "SELECT binding_json FROM workgraph_register_bindings
             WHERE realm_id = ?1 AND namespace = ?2 AND revision_json = ?3",
            serde_json::to_string(r).map_err(store_error)?,
        ),
        WorkBindingLookup::Ruling(id) => (
            "SELECT binding_json FROM workgraph_register_bindings
             WHERE realm_id = ?1 AND namespace = ?2 AND ruling_id = ?3 ORDER BY ord",
            id.as_str().to_owned(),
        ),
    };
    let rows: Vec<WorkDecisionBinding> =
        list_json(conn, sql, params![realm_id, namespace.as_str(), key])?;
    if rows.iter().any(|row| {
        row.realm_id != realm_id || row.namespace != *namespace || !lookup.matches(&row.citation)
    }) {
        return Err(store_error("decision binding index mismatch"));
    }
    Ok(rows)
}

pub(super) fn record(
    store: &crate::SqliteWorkGraphStore,
    conn: &mut Connection,
    binding: WorkDecisionBinding,
    audience: WorkGraphAudienceGrant,
    hold: Arc<dyn WorkRegisterCommitHold>,
) -> Result<WorkDecisionBinding, WorkGraphError> {
    meerkat_sqlite::apply_domain_migrations(conn, &DOMAIN).map_err(store_error)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(store_error)?;
    store.verify_register_writer(&tx)?;
    held_insert(hold.as_ref(), || {
        let realm = &binding.realm_id;
        let ns = &binding.namespace;
        let c = &binding.citation;
        let missing = || WorkGraphError::Conflict("decision binding changed".into());
        let responsibility =
            select_responsibility(&tx, realm, ns, &c.responsibility)?.ok_or_else(missing)?;
        let ruling = select_ruling(&tx, realm, ns, &c.ruling)?.ok_or_else(missing)?;
        binding.check_commit(
            &responsibility,
            &ruling,
            Utc::now(),
            &audience,
            |id, reader| crate::store::sqlite_gives_item(&tx, realm, ns, id, reader),
        )?;
        if let Some(first) = select(
            &tx,
            realm,
            ns,
            &WorkBindingLookup::Revision(c.revision.clone()),
        )?
        .pop()
        {
            return first
                .same_citation(&binding)
                .then_some(first)
                .ok_or_else(missing);
        }
        tx.execute(
            "INSERT INTO workgraph_register_bindings
                (realm_id, namespace, revision_json, ruling_id, binding_json)
                VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                realm,
                ns.as_str(),
                serde_json::to_string(&c.revision).map_err(store_error)?,
                c.ruling.as_str(),
                serde_json::to_string(&binding).map_err(store_error)?
            ],
        )
        .map_err(store_error)?;
        if !store.commit_register_write(tx, || !ruling.expired_at(Utc::now()))? {
            return Err(missing());
        }
        Ok(binding)
    })
}
