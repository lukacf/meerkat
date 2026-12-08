//! A dump of every table of a SQLite store, for rows that say a launch
//! wrote nothing to it: the dump before the launch and the dump after it are
//! compared whole, not by the rows a writer was expected to touch.

use std::collections::BTreeMap;
use std::path::Path;

/// One value of a row, with its storage class.
fn stored_value(value: rusqlite::types::ValueRef<'_>) -> String {
    match value {
        rusqlite::types::ValueRef::Null => "null".to_string(),
        rusqlite::types::ValueRef::Integer(integer) => format!("integer {integer}"),
        rusqlite::types::ValueRef::Real(real) => format!("real {real}"),
        rusqlite::types::ValueRef::Text(text) => {
            format!("text {}", String::from_utf8_lossy(text))
        }
        rusqlite::types::ValueRef::Blob(blob) => format!("blob {blob:?}"),
    }
}

/// Every table of the SQLite database at `path`: its definition, then
/// every row it holds with the row's id, in the order of the ids (a table
/// without row ids: its rows, sorted). It is read through a connection that
/// cannot write. A launch that writes nothing to a store leaves this exactly
/// as it was. The converse is weaker. A row deleted and inserted again with
/// equal values shows by its new id where the table gives it one; it does
/// not where the row was the table's last and its id is given again, or
/// where the table has no row ids. An equal value written over a row in
/// place (an upsert) shows nowhere.
pub(crate) fn every_table_of(
    path: &Path,
) -> Result<BTreeMap<String, Vec<String>>, Box<dyn std::error::Error>> {
    let conn = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let tables = conn
        .prepare(
            "SELECT name, COALESCE(sql, '') FROM sqlite_master WHERE type = 'table' \
             ORDER BY name",
        )?
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut dump = BTreeMap::new();
    for (table, definition) in tables {
        let quoted = table.replace('"', "\"\"");
        let (mut statement, by_row_id) =
            match conn.prepare(&format!("SELECT rowid, * FROM \"{quoted}\" ORDER BY rowid")) {
                Ok(statement) => (statement, true),
                Err(_) => (conn.prepare(&format!("SELECT * FROM \"{quoted}\""))?, false),
            };
        let columns = statement.column_count();
        let mut rows = statement
            .query_map([], |row| {
                (0..columns)
                    .map(|column| row.get_ref(column).map(stored_value))
                    .collect::<Result<Vec<_>, _>>()
                    .map(|values| values.join(" | "))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if !by_row_id {
            rows.sort();
        }
        let mut content = vec![definition];
        content.append(&mut rows);
        dump.insert(table, content);
    }
    Ok(dump)
}
