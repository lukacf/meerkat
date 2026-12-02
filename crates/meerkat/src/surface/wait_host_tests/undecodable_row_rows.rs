//! A wait whose stored row the store cannot read is reported by its key
//! alone.
//!
//! The store calls a wait's row unreadable when its column cannot be read,
//! when its JSON does not decode, when the wait it decodes to is not valid
//! for its lifecycle state, and when the wait does not carry the key of its
//! row. The store's error for a row that does not decode carries the
//! decoder's message, and a decoder's message can quote a value it found in
//! the stored row. What a pass reports and logs for any such wait is the
//! wait's key (realm, namespace, wait id) and one fixed phrase: nothing a
//! row holds reaches a log line through it. A host that asks the store
//! itself still gets the store's error whole.

use super::*;

/// What a pass says of a wait whose row the store cannot read, beside the
/// wait's key.
const THE_FIXED_PHRASE: &str = "its stored row cannot be read";

/// Change the wait table from a second connection to the store's file:
/// `statement` changes exactly one row.
fn change_one_row(path: &std::path::Path, statement: &str, values: [&str; 2]) {
    let conn = meerkat_sqlite::Connection::open(path).expect("open the store's file");
    let changed = conn.execute(statement, values).expect("change the row");
    assert_eq!(changed, 1, "one wait row was changed");
}

/// Put `stored` in place of the wait `wait_id`'s row JSON.
fn store_in_place_of_the_row(path: &std::path::Path, wait_id: &str, stored: &str) {
    change_one_row(
        path,
        "UPDATE workgraph_waits SET wait_json = ?1 WHERE wait_id = ?2",
        [stored, wait_id],
    );
}

/// Put the row JSON of the wait `of` in place of the wait `wait_id`'s: the
/// row then holds a wait that decodes and names another wait than its key.
fn store_another_waits_json(path: &std::path::Path, wait_id: &str, of: &str) {
    change_one_row(
        path,
        "UPDATE workgraph_waits
            SET wait_json = (SELECT wait_json FROM workgraph_waits WHERE wait_id = ?1)
          WHERE wait_id = ?2",
        [of, wait_id],
    );
}

/// Three waits whose rows the store cannot read. Two rows do not decode:
/// one wait is still waiting past its deadline, so the list of due waits
/// finds it, and one has ended and owes its waiter a wake, so the list of
/// owed wakes finds it; each row holds a JSON string where a wait is read,
/// so the decoder's message quotes that string. The third row decodes: it
/// holds another wait's JSON, so the wait it holds does not carry the key
/// of its row; it is still waiting, and the list of due waits finds it.
///
/// The store's own errors for the two rows that do not decode hold the
/// quoted strings, and the store names all three as rows it cannot read.
/// The failures of a pass over the same store name each wait by its id,
/// with the one fixed phrase, and hold neither string, as text and as a
/// debug print; and the pass asks for no further pass.
#[tokio::test]
async fn a_wait_row_the_store_cannot_read_is_reported_by_its_key_alone() {
    const IN_THE_DUE_ROW: &str = "a-value-stored-in-the-due-row";
    const IN_THE_OWED_ROW: &str = "a-value-stored-in-the-owed-row";

    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    let store: Arc<dyn WorkGraphStore> =
        Arc::new(meerkat_workgraph::SqliteWorkGraphStore::open(&path).expect("open the store"));
    let fx = fixture_over(store);
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let far = Utc::now() + chrono::Duration::hours(1);
    let mut waits_opened = Vec::new();
    for title in [
        "report whose wait is still waiting",
        "report whose wait owes a wake",
        "report whose wait row holds another wait",
    ] {
        let item = fx.open_item(title).await;
        let wait =
            wait_id_of(&open_wait(&fx.tools_of_session(&SessionId::new()), &item, far).await);
        waits_opened.push((item, wait));
    }
    let [(_, due_wait), (owed_item, owed_wait), (_, mismatched_wait)] = &waits_opened[..] else {
        panic!("three waits");
    };
    host.shutdown().await;
    // The second wait ends while no host runs: it owes its waiter a wake.
    fx.close(owed_item).await;
    // The third row takes the first wait's JSON while that still decodes.
    store_another_waits_json(&path, mismatched_wait, due_wait);
    store_in_place_of_the_row(&path, due_wait, &format!("\"{IN_THE_DUE_ROW}\""));
    store_in_place_of_the_row(&path, owed_wait, &format!("\"{IN_THE_OWED_ROW}\""));
    let past_the_deadline = far + chrono::Duration::hours(1);

    // What the store itself says of the three rows.
    let waits = meerkat_workgraph::WorkWaitHost::new(Arc::clone(&fx.wg_store));
    let sweep = waits
        .observe_due(past_the_deadline, 64)
        .await
        .expect("the list of due waits is read");
    let the_stores_due_error: Vec<String> = sweep
        .failures
        .iter()
        .filter(|failure| failure.wait_id == *due_wait)
        .map(|failure| failure.error.to_string())
        .collect();
    let the_store_cannot_read_the_mismatched_row: Vec<bool> = sweep
        .failures
        .iter()
        .filter(|failure| failure.wait_id == *mismatched_wait)
        .map(|failure| failure.cause == meerkat_workgraph::WorkWaitSweepFailureCause::RowUnreadable)
        .collect();
    let owed = waits
        .owed_wakes(None, 64)
        .await
        .expect("the list of owed wakes is read");
    let the_stores_owed_error: Vec<String> = owed
        .unreadable
        .iter()
        .filter(|row| row.wait_id == *owed_wait)
        .map(|row| row.error.to_string())
        .collect();

    // What a pass over the same store says of them: as its log line prints
    // a failure, and as a debug print of the failure.
    let pass = adapter
        .observe_and_deliver_workgraph_wakes(past_the_deadline)
        .await
        .expect("the adapter serves waits");
    let printed = |failure: &WorkWaitPassFailure| format!("{failure} {failure:?}");
    let not_observed = |wait: &String| -> Vec<String> {
        pass.failures
            .iter()
            .filter(|failure| {
                matches!(
                    failure,
                    WorkWaitPassFailure::WaitNotObserved { wait_id, .. } if wait_id == wait
                )
            })
            .map(printed)
            .collect()
    };
    let the_passes_due_failure = not_observed(due_wait);
    let the_passes_mismatched_failure = not_observed(mismatched_wait);
    let the_passes_owed_failure: Vec<String> = pass
        .failures
        .iter()
        .filter(|failure| {
            matches!(
                failure,
                WorkWaitPassFailure::WaitUnreadable { wait_id, .. } if wait_id == owed_wait
            )
        })
        .map(printed)
        .collect();

    let holds = |texts: &[String], what: &str| texts.iter().any(|text| text.contains(what));
    assert_eq!(
        (
            (
                the_stores_due_error.len(),
                holds(&the_stores_due_error, IN_THE_DUE_ROW),
                the_stores_owed_error.len(),
                holds(&the_stores_owed_error, IN_THE_OWED_ROW),
                the_store_cannot_read_the_mismatched_row,
            ),
            (
                the_passes_due_failure.len(),
                holds(&the_passes_due_failure, due_wait),
                holds(&the_passes_due_failure, THE_FIXED_PHRASE),
                holds(&the_passes_due_failure, IN_THE_DUE_ROW),
            ),
            (
                the_passes_owed_failure.len(),
                holds(&the_passes_owed_failure, owed_wait),
                holds(&the_passes_owed_failure, THE_FIXED_PHRASE),
                holds(&the_passes_owed_failure, IN_THE_OWED_ROW),
            ),
            (
                the_passes_mismatched_failure.len(),
                holds(&the_passes_mismatched_failure, mismatched_wait),
                holds(&the_passes_mismatched_failure, THE_FIXED_PHRASE),
                holds(&the_passes_mismatched_failure, due_wait),
            ),
            pass.owes_a_redrive(),
        ),
        (
            (1, true, 1, true, vec![true]),
            (1, true, true, false),
            (1, true, true, false),
            (1, true, true, false),
            false,
        ),
        "the store: its errors for the due row and the owed row (how many, holding the stored \
         value), and the row that holds another wait named as unreadable; the pass's failure \
         for the due row (how many, naming the wait, with the fixed phrase, holding the stored \
         value); the same for the owed row; for the row that holds another wait (how many, \
         naming the wait of the row's key, with the fixed phrase, naming the wait the row \
         holds); the pass asking for another: the store: {the_stores_due_error:?} \
         {the_stores_owed_error:?}; the pass: {the_passes_due_failure:?} \
         {the_passes_owed_failure:?} {the_passes_mismatched_failure:?}"
    );
}
