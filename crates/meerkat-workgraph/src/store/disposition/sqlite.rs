//! Lazy, independent receipt domain alongside the existing work and order
//! domains. Old projections and events retain their original wire formats.
use super::*;
use std::cell::Cell;

const DOMAIN: meerkat_sqlite::SchemaDomain = meerkat_sqlite::SchemaDomain {
    name: "workgraph-dispositions",
    migrations: &[meerkat_sqlite::Migration {
        version: 1,
        name: "work-dispositions",
        apply: create,
    }],
    initialize_current: create,
    allowed_existing_versions: &[1],
    bridge_recoverable_versions: &[],
    released_predecessors: &[],
    owned_objects: &[meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "workgraph_dispositions",
    }],
    retired_objects: &[],
};

fn create(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS workgraph_dispositions (
        realm_id TEXT NOT NULL,
        namespace TEXT NOT NULL,
        actor_key TEXT NOT NULL,
        input_key TEXT NOT NULL,
        receipt_json TEXT NOT NULL,
        PRIMARY KEY (realm_id, namespace, actor_key, input_key)
    );",
    )
}

fn db(error: impl std::fmt::Display) -> WorkGraphError {
    WorkGraphError::Store(error.to_string())
}

fn read(
    conn: &Connection,
    op: &WorkDispositionOperation,
) -> Result<Option<WorkDispositionReceipt>, WorkGraphError> {
    let saved = conn
        .query_row(
            "SELECT receipt_json FROM workgraph_dispositions
         WHERE realm_id=?1 AND namespace=?2 AND actor_key=?3 AND input_key=?4",
            params![
                op.realm,
                op.namespace.as_str(),
                op.actor.canonical(),
                op.key.as_ref().ok_or_else(unsafe_change)?.as_str()
            ],
            |row| row_json(row, 0),
        )
        .optional()
        .map_err(db)?;
    if !op.authorize(saved.as_ref(), |id| {
        sqlite_gives_item(conn, &op.realm, &op.namespace, id, &op.reader)
    })? {
        return Ok(None);
    }
    Ok(saved)
}

// Committed insertion order, including ties on the store clock. Input
// keys are caller-chosen and never a proxy for chronology. A retry never
// inserts a second receipt. Filter visibility after taking the window.
fn history(
    conn: &Connection,
    op: &WorkDispositionOperation,
) -> Result<Vec<WorkDispositionReceipt>, WorkGraphError> {
    let mut query = conn
        .prepare(
            "SELECT input_key, receipt_json FROM workgraph_dispositions
         WHERE realm_id=?1 AND namespace=?2 AND actor_key=?3
         ORDER BY rowid DESC LIMIT ?4",
        )
        .map_err(db)?;
    let mut receipts = Vec::new();
    for row in query
        .query_map(
            params![
                op.realm,
                op.namespace.as_str(),
                op.actor.canonical(),
                HISTORY_LIMIT
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row_json::<WorkDispositionReceipt>(row, 1)?,
                ))
            },
        )
        .map_err(db)?
    {
        let (key, saved) = row.map_err(db)?;
        if key != saved.key.as_str() {
            return Err(WorkGraphError::Store("invalid disposition key".into()));
        }
        if op.authorize(Some(&saved), |id| {
            sqlite_gives_item(conn, &op.realm, &op.namespace, id, &op.reader)
        })? {
            receipts.push(saved);
        }
    }
    Ok(receipts)
}

fn prepare(
    tx: &Transaction<'_>,
    op: &mut WorkDispositionOperation,
) -> Result<Plan, WorkGraphError> {
    let items = list_sqlite_items(
        tx,
        &WorkItemFilter {
            realm_id: Some(op.realm.clone()),
            namespace: Some(op.namespace.clone()),
            include_terminal: true,
            ..Default::default()
        },
    )?;
    let edges = list_sqlite_edges(tx, &op.realm, &op.namespace, None)?;
    if !op.will_close() {
        return op.prepare(items, &edges, &[], &BTreeSet::new());
    }
    let attention = list_sqlite_attention(
        tx,
        &AttentionListRequest {
            realm_id: Some(op.realm.clone()),
            namespace: Some(op.namespace.clone()),
            target: None,
            status: None,
        },
        None,
        None,
    )?;
    let mut query = WorkOrderQuery::new(op.realm.clone(), op.namespace.clone());
    query.states = BTreeSet::from([WorkOrderState::Offered, WorkOrderState::Accepted]);
    let orders = crate::order_store_sqlite::read_orders(tx, &query)?;
    let mut stmt = tx
        .prepare(
            "SELECT binding_json FROM workgraph_execution_bindings
         WHERE realm_id=?1 AND namespace=?2 AND item_id=?3",
        )
        .map_err(db)?;
    let mut bindings = Vec::new();
    let (request, _) = op.write.as_ref().ok_or_else(unsafe_change)?;
    for pin in &request.items {
        for binding in stmt
            .query_map(
                params![op.realm, op.namespace.as_str(), pin.id.as_str()],
                |row| row_json(row, 0),
            )
            .map_err(db)?
        {
            bindings.push(binding.map_err(db)?);
        }
    }
    let occupied = occupied_items(orders.iter(), bindings.iter())?;
    op.prepare(items, &edges, &attention, &occupied)
}

fn write(
    tx: &Transaction<'_>,
    op: &WorkDispositionOperation,
    plan: Plan,
    holds: bool,
    ended_waits: &Cell<bool>,
) -> Result<Answer, WorkGraphError> {
    let Plan {
        receipt,
        closes,
        links,
    } = plan;
    let mut changed = Vec::new();
    for (edge, event) in links {
        insert_edge_tx(tx, &edge)?;
        insert_event_record_tx(tx, &event, Some(&op.actor), None)?;
    }
    for close in closes {
        if update_item_noting_waits_tx(tx, &close.after, close.before, ended_waits)? != 1 {
            return Err(unsafe_change());
        }
        insert_event_record_tx(tx, &close.event, Some(&op.actor), None)?;
        mark_order_step_item_write_tx(tx, holds, &close.after, close.before, &close.mark)?;
        for (binding, previous, event) in close.stops {
            if update_attention_tx(tx, &binding, previous)? != 1 {
                return Err(unsafe_change());
            }
            insert_event_record_tx(tx, &event, Some(&op.actor), None)?;
        }
        changed.push(close.after);
    }
    tx.execute(
        "INSERT INTO workgraph_dispositions (realm_id, namespace, actor_key,
                  input_key, receipt_json)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            op.realm,
            op.namespace.as_str(),
            op.actor.canonical(),
            op.key.as_ref().ok_or_else(unsafe_change)?.as_str(),
            serde_json::to_string(&receipt).map_err(db)?
        ],
    )
    .map_err(db)?;
    Ok((vec![receipt], changed))
}

impl SqliteWorkGraphStore {
    pub(in crate::store) fn dispose_in_sqlite(
        &self,
        mut op: WorkDispositionOperation,
    ) -> Result<Answer, WorkGraphError> {
        if op.write.is_none() {
            return self.with_observation(|conn| {
                if meerkat_sqlite::preflight_domain_version(conn, &DOMAIN)
                    .map_err(db)?
                    .is_none()
                {
                    return Ok((Vec::new(), Vec::new()));
                }
                let receipts = if op.key.is_some() {
                    read(conn, &op)?.into_iter().collect()
                } else {
                    history(conn, &op)?
                };
                Ok((receipts, Vec::new()))
            });
        }
        let wake_after_commit = Cell::new(false);
        let holds = self.holds_attention_continuity_witness();
        let result = self.with_connection_checking(&[&DOMAIN], |conn| {
            meerkat_sqlite::apply_domain_migrations(conn, &DOMAIN).map_err(db)?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db)?;
            if let Some(receipt) = read(&tx, &op)? {
                op.check_replay(&receipt, |id| {
                    select_item(&tx, &op.realm, &op.namespace, id)?
                        .map(|item| item.revision)
                        .ok_or_else(unsafe_change)
                })?;
                return Ok((vec![receipt], Vec::new()));
            }
            let plan = prepare(&tx, &mut op)?;
            let ended_waits = Cell::new(false);
            let answer = write(&tx, &op, plan, holds, &ended_waits)?;
            wake_after_commit.set(ended_waits.get());
            tx.commit()
                .map_err(|error| WorkGraphError::CommitNotKnown {
                    detail: error.to_string(),
                })?;
            Ok(answer)
        });
        self.wakes_may_be_owed_after_commit(&wake_after_commit);
        result
    }
}
