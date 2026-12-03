//! Rows for a store that a writer which knows no ledger wrote past the
//! ledger.
//!
//! Every write of an item, an attention binding, an edge or an execution
//! binding appends an event to the store, whichever build makes it: a
//! 0.9.19 build, which knows no ledger, and a store object of this build
//! that holds no witness. The ledger's head records how far the store's
//! event sequence had come when a writer that holds the witness last wrote.
//! A store that is not level with that record is carried by nothing.
//!
//! "The other writer" in these rows is a second store object over the same
//! file that holds no witness, and in one row a plain statement that appends
//! an event the way every released write does. No released binary is run.

use super::*;
use crate::CreateWorkItemRequest;
use crate::store::AttentionLedgerHostStartOutcome as Outcome;

/// A service over a store object of the same file that holds no witness:
/// the handle of a writer that knows no ledger.
fn the_other_writer(scene: &Durable) -> WorkGraphService {
    WorkGraphService::with_scope(
        Arc::new(scene.handle_with_no_witness()),
        "realm",
        WorkNamespace::default(),
    )
}

/// The other writer raises the item's revision.
async fn written_by_the_other(scene: &Durable, item: &WorkItem) -> WorkItem {
    let service = the_other_writer(scene);
    let current = service
        .get(None, None, item.id.clone())
        .await
        .expect("the other writer reads the item");
    let moved = service
        .update(UpdateWorkItemRequest {
            id: current.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: current.revision,
            title: Some(format!("{} (written by the other)", current.title)),
            description: None,
            priority: None,
            completion_policy: None,
            labels: None,
            due_at: None,
            not_before: None,
            snoozed_until: None,
            external_refs: Vec::new(),
        })
        .await
        .expect("the other writer's update");
    assert!(moved.revision > current.revision);
    moved
}

/// The start of a host that opted in, over the scene's store object.
fn start(scene: &Durable) -> Outcome {
    scene
        .store
        .start_attention_ledger_for_an_opted_in_host()
        .expect("the opted-in start does not fail")
}

/// The start went on with attention turns closed, and names the store
/// written past the ledger as the reason.
fn start_is_closed(outcome: &Outcome) -> bool {
    matches!(
        outcome,
        Outcome::TakenAttentionTurnsClosed {
            reason: crate::store::AttentionTurnsClosed::StoreWrittenPastTheLedger
        }
    )
}

/// The decision starts nothing and names the store written past the ledger.
fn decision_is_closed(decision: &AttentionTurnStartDecision) -> bool {
    matches!(
        decision,
        AttentionTurnStartDecision::StoreWrittenPastTheLedger
    )
}

/// The store's refusal of a read or of a resolution names the store written
/// past the ledger, and nothing else.
fn refused_as_written_past<T>(answer: &Result<T, AttentionLedgerError>) -> bool {
    matches!(answer, Err(AttentionLedgerError::StoreWrittenPastTheLedger))
}

/// The head's record of the store's event sequence, as the file stores it.
fn stored_store_seen(scene: &Durable) -> Option<i64> {
    scene
        .raw()
        .query_row(
            "SELECT store_seen FROM workgraph_attention_weighing_head WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .expect("the ledger's head")
}

/// The store's event sequence, as the file stores it.
fn stored_sequence(scene: &Durable) -> i64 {
    scene
        .raw()
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'workgraph_events'",
            [],
            |row| row.get(0),
        )
        .expect("the store's event sequence")
}

/// The awaiting list of the scene's namespace, as the store answers it.
fn awaiting(
    scene: &Durable,
    item: &WorkItem,
) -> Result<Vec<super::super::AttentionRecordAwaiting>, AttentionLedgerError> {
    scene.store.attention_records_awaiting_reconciliation_at(
        &item.realm_id,
        &item.namespace,
        attention_dsl::AttentionReconciliationScope::NamedRecord,
        Utc::now(),
    )
}

/// THE START. A store object that holds no witness writes an item; the next
/// start of the opted-in host goes on with attention turns closed, a
/// decision starts nothing, and the ledger's reads refuse before any row.
/// The declared restore opens the ledger again.
#[tokio::test]
async fn attention_store_written_by_a_writer_that_knows_no_ledger_closes_the_next_start() {
    let scene = Durable::new(true);
    let (item, binding) = scene.goal("pursued by the opted-in host").await;
    let (other, _) = scene.goal("written by the other writer").await;
    assert_eq!(start(&scene), Outcome::Taken, "own writes leave it carried");
    assert_eq!(
        scene.decide(&binding, &item, 0),
        AttentionTurnStartDecision::UpToDate
    );

    written_by_the_other(&scene, &other).await;
    let scene = scene.reopen();

    assert!(
        start_is_closed(&start(&scene)),
        "a store written past the ledger is carried by nothing"
    );
    assert!(decision_is_closed(&scene.decide(&binding, &item, 0)));
    assert!(
        refused_as_written_past(&awaiting(&scene, &item)),
        "the read refuses, with the cause"
    );
    assert!(refused_as_written_past(
        &scene.store.attention_ledger_namespaces()
    ));
    assert!(
        stored_store_seen(&scene).is_some_and(|seen| seen < stored_sequence(&scene)),
        "the ledger's record stays where the last witness holder left it"
    );

    scene
        .store
        .declare_attention_weighing_restored()
        .expect("the declared restore");
    assert_eq!(
        start(&scene),
        Outcome::Taken,
        "the declared restore reopens"
    );
    assert!(awaiting(&scene, &item).is_ok());
}

/// THE SAME, BY A PLAIN STATEMENT. An event appended to the store's event
/// table by a connection that knows nothing else of the file, as every
/// released write appends one.
#[tokio::test]
async fn attention_event_appended_by_a_plain_statement_closes_the_next_start() {
    let scene = Durable::new(true);
    let (item, binding) = scene.goal("pursued by the opted-in host").await;
    assert_eq!(start(&scene), Outcome::Taken);

    let appended = scene
        .raw()
        .execute(
            "INSERT INTO workgraph_events
                 (realm_id, namespace, item_id, event_kind, at_utc, event_json)
             SELECT realm_id, namespace, item_id, event_kind, at_utc, event_json
               FROM workgraph_events ORDER BY seq DESC LIMIT 1",
            [],
        )
        .expect("the appended event");
    assert_eq!(appended, 1);

    assert!(start_is_closed(&start(&scene)));
    assert!(decision_is_closed(&scene.decide(&binding, &item, 0)));
}

/// A RUNNING HOST. The other writer writes between two decisions of one
/// store object that holds the witness: the second decision starts nothing,
/// with no restart between.
#[tokio::test]
async fn attention_store_written_between_two_decisions_closes_the_second() {
    let scene = Durable::new(true);
    let (item, binding) = scene.goal("pursued by the opted-in host").await;
    let (other, _) = scene.goal("written by the other writer").await;
    assert_eq!(
        scene.decide(&binding, &item, 0),
        AttentionTurnStartDecision::UpToDate
    );

    written_by_the_other(&scene, &other).await;

    assert!(decision_is_closed(&scene.decide(&binding, &item, 0)));
}

/// AN INCOMPLETE END. A record that stands at an incomplete end counts only
/// marked writes by another, and the other writer marks nothing: its write
/// of that very item is answered as a store written past the ledger, not as
/// an incomplete end that waits.
#[tokio::test]
async fn attention_incomplete_end_does_not_hide_a_write_that_knows_no_ledger() {
    let scene = Durable::new(true);
    let (item, binding) = scene.goal("ended incomplete").await;
    let item = scene.start_a_turn(&binding, &item).await;
    end_turn(&scene, &binding, &incomplete_end(item.revision, 0)).expect("the incomplete end");
    assert_eq!(
        scene.decide(&binding, &item, 1),
        AttentionTurnStartDecision::EndedIncomplete
    );

    let item = written_by_the_other(&scene, &item).await;

    assert!(decision_is_closed(&scene.decide(&binding, &item, 1)));
}

/// THE ACKNOWLEDGMENT. The operator's acknowledgment of that incomplete end
/// is not taken over the other writer's write: nothing is written, and no
/// receipt.
#[tokio::test]
async fn attention_acknowledgment_is_refused_over_a_write_that_knows_no_ledger() {
    let scene = Durable::new(true);
    let (item, binding) = scene.goal("ended incomplete").await;
    let item = scene.start_a_turn(&binding, &item).await;
    end_turn(&scene, &binding, &incomplete_end(item.revision, 0)).expect("the incomplete end");
    let item = written_by_the_other(&scene, &item).await;
    let row = scene.row(&binding);
    let before = receipts(&scene);

    let answer = reconcile(&scene, &binding, &acknowledgment(&binding, &item, 1));

    assert!(
        refused_as_written_past(&answer),
        "the acknowledgment is refused, with the cause: {answer:?}"
    );
    assert_eq!(scene.row(&binding), row, "nothing is written");
    assert_eq!(receipts(&scene), before, "and no receipt");
}

/// AN ITEM THE OTHER WRITER MAKES. It is not behind the ledger's boundary,
/// so a binding made on it later would begin baselined: the store is closed
/// first, and the declared restore puts the item behind the boundary.
#[tokio::test]
async fn attention_item_made_by_a_writer_that_knows_no_ledger_starts_nothing() {
    let scene = Durable::new(true);
    let made = the_other_writer(&scene)
        .create(CreateWorkItemRequest {
            title: "made by the other writer".to_string(),
            ..Default::default()
        })
        .await
        .expect("the other writer's item");
    let binding = scene.bind(&made, session_target()).await;
    let made = scene.item(&made).await;

    assert!(decision_is_closed(&scene.decide(&binding, &made, 0)));

    scene
        .store
        .declare_attention_weighing_restored()
        .expect("the declared restore");
    assert_untrusted(&scene, &binding, &made);
}

/// TWO HANDLES THAT EACH HOLD A WITNESS. A second store object over the file
/// with a witness of its own writes in turn with the first: the ledger
/// stays carried for the host whose witness is enrolled. A third store
/// object that holds none writes, and the store is written past the ledger.
#[tokio::test]
async fn attention_two_handles_with_a_witness_each_stay_level_and_a_third_without_does_not() {
    let scene = Durable::new(true);
    let (item, binding) = scene.goal("pursued by the opted-in host").await;
    let (other, _) = scene.goal("written in turn").await;
    let second = Arc::new(scene.handle_with_no_witness());
    second
        .hold_attention_continuity_witness(Arc::new(KeptWitness::default()))
        .expect("the second store object takes a witness of its own");
    let second = WorkGraphService::with_scope(second, "realm", WorkNamespace::default());

    let mut other = other;
    for _ in 0..2 {
        let current = second
            .get(None, None, other.id.clone())
            .await
            .expect("the second handle reads the item");
        other = second
            .update(UpdateWorkItemRequest {
                id: current.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: current.revision,
                title: Some(format!("{} (second handle)", current.title)),
                description: None,
                priority: None,
                completion_policy: None,
                labels: None,
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
            })
            .await
            .expect("the second handle's update");
        other = scene.move_item(&other).await;
    }
    assert_eq!(
        start(&scene),
        Outcome::Taken,
        "two witness holders stay level"
    );
    assert_eq!(
        scene.decide(&binding, &item, 0),
        AttentionTurnStartDecision::UpToDate
    );

    written_by_the_other(&scene, &other).await;

    assert!(start_is_closed(&start(&scene)));
    assert!(decision_is_closed(&scene.decide(&binding, &item, 0)));
}

/// A PRUNE THAT KNOWS NO LEDGER. A released prune removes an ended binding
/// whose row this build's prune would have left (its start ended
/// incomplete) and appends no event, so the store stays level and the start
/// is taken. Nothing stands on the row it orphaned: every act on the
/// removed binding finds no binding, the row is counted as one no
/// reconciliation can take and is in no awaiting list, and a binding made
/// on the item later begins unresolved.
#[tokio::test]
async fn attention_prune_that_knows_no_ledger_leaves_a_row_nothing_stands_on() {
    use attention_dsl::AttentionWeighingRecord as Record;

    let scene = Durable::new(true);
    let (item, binding) = scene.goal("ended incomplete, then replaced").await;
    let item = scene.start_a_turn(&binding, &item).await;
    end_turn(&scene, &binding, &incomplete_end(item.revision, 0)).expect("the incomplete end");
    let (replaced, replacement) = scene.reassign(&binding, session_target()).await;
    assert!(
        super::super::row_keeps_its_binding(&scene.row(&replaced).expect("row"), 1),
        "this build's prune would leave the binding"
    );

    scene.prune(&replaced);

    assert_eq!(start(&scene), Outcome::Taken, "a prune appends no event");
    let acted = reconcile(&scene, &replaced, &acknowledgment(&replaced, &item, 1));
    assert!(
        matches!(
            acted,
            Err(AttentionLedgerError::Store(ref error))
                if matches!(**error, WorkGraphError::AttentionNotFound { .. })
        ),
        "an act on the removed binding finds no binding: {acted:?}"
    );
    let listed = scene
        .store
        .attention_ledger_namespaces()
        .expect("the listing");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].unreachable_rows, 1);
    assert!(
        awaiting(&scene, &item)
            .expect("the awaiting list")
            .iter()
            .all(|record| record.binding_id != replaced.binding_id),
        "the orphaned row is in no awaiting list"
    );
    let later = scene.bind(&item, session_target()).await;
    assert_eq!(
        scene.row(&later).expect("row").weighing.record,
        Record::Unresolved,
        "a binding made on the item later begins unresolved"
    );
    let _ = replacement;
}

/// EVERY KIND OF OWN WRITE. A store object that holds the witness writes an
/// item, a claim and its release, a binding, a pause and a resume, and a
/// reassign: after each the ledger's record is level with the store's event
/// sequence, and the start is taken.
#[tokio::test]
async fn attention_own_writes_of_every_kind_leave_the_ledger_level() {
    let scene = Durable::new(true);
    let level = |scene: &Durable| {
        assert_eq!(
            stored_store_seen(scene),
            Some(stored_sequence(scene)),
            "the record is level"
        );
    };
    let (item, binding) = scene.goal("written by the witness holder").await;
    level(&scene);
    let item = scene.move_item(&item).await;
    level(&scene);
    let owner = WorkOwner::new(binding.target.owner_key().expect("target key"));
    let item = scene.claim(&item, owner).await;
    level(&scene);
    let item = scene.release(&item).await;
    level(&scene);
    let _beside = scene.bind(&item, session_target()).await;
    level(&scene);
    let (_, _replacement) = scene.reassign(&binding, session_target()).await;
    level(&scene);
    assert_eq!(start(&scene), Outcome::Taken);
}

/// A HEAD MADE BEFORE THE RECORD EXISTED. A ledger whose head holds no
/// record of the store's event sequence is never read as level: it is
/// closed, with the cause, and only the declared restore opens it. The row
/// takes the value away from a head of this build, which is what a head
/// brought forward from the form before the record existed holds. No
/// release made a ledger table, so only files of this development cycle
/// can hold such a head.
#[tokio::test]
async fn attention_head_with_no_record_of_the_store_is_closed_until_a_declared_restore() {
    let scene = Durable::new(true);
    let (item, binding) = scene.goal("pursued by the opted-in host").await;
    assert_eq!(start(&scene), Outcome::Taken);
    let cleared = scene
        .raw()
        .execute(
            "UPDATE workgraph_attention_weighing_head SET store_seen = NULL WHERE id = 1",
            [],
        )
        .expect("the head as it was before the record existed");
    assert_eq!(cleared, 1);

    assert!(start_is_closed(&start(&scene)), "no record is not level");
    assert!(decision_is_closed(&scene.decide(&binding, &item, 0)));
    // A witness holder's own write does not make a record where none is.
    let item = scene.move_item(&item).await;
    assert_eq!(stored_store_seen(&scene), None);
    assert!(decision_is_closed(&scene.decide(&binding, &item, 0)));

    scene
        .store
        .declare_attention_weighing_restored()
        .expect("the declared restore");
    assert_eq!(stored_store_seen(&scene), Some(stored_sequence(&scene)));
    assert_eq!(start(&scene), Outcome::Taken);
}

/// The service of a host that stated `opt_in`, over a store object of the
/// same file that holds no witness: what a second open of an opted-in
/// realm's store by the same build is, when nothing gave it the witness.
fn a_host_with_no_witness(
    scene: &Durable,
    opt_in: crate::AttentionLedgerOptIn,
) -> WorkGraphService {
    WorkGraphService::with_scope(
        Arc::new(scene.handle_with_no_witness()),
        "realm",
        WorkNamespace::default(),
    )
    .with_attention_ledger_host(crate::AttentionLedgerHost::new(opt_in))
}

/// A write that raises the item's revision, as a request.
fn retitled(item: &WorkItem, title: &str) -> UpdateWorkItemRequest {
    UpdateWorkItemRequest {
        id: item.id.clone(),
        realm_id: None,
        namespace: None,
        expected_revision: item.revision,
        title: Some(title.to_string()),
        description: None,
        priority: None,
        completion_policy: None,
        labels: None,
        due_at: None,
        not_before: None,
        snoozed_until: None,
        external_refs: Vec::new(),
    }
}

/// The write was refused as one whose part in the ledger could not be
/// recorded, it names no binding, and its text holds no number: no
/// sequence, no span and no count reach a caller.
fn refused_with_no_witness<T: std::fmt::Debug>(answer: Result<T, WorkGraphError>) {
    assert!(
        matches!(
            &answer,
            Err(WorkGraphError::AttentionMarkNotMade {
                binding_id: None,
                detail,
            }) if !detail.chars().any(|character| character.is_ascii_digit())
        ),
        "the write is refused typed, before anything is committed, and the refusal holds no \
         number: {answer:?}"
    );
}

/// How many items, bindings, edges and events the file holds, and its event
/// sequence.
fn stored_rows(scene: &Durable) -> (i64, i64, i64, i64, i64) {
    let raw = scene.raw();
    let count = |table: &str| -> i64 {
        raw.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .expect("a count")
    };
    (
        count("workgraph_items"),
        count("workgraph_attention"),
        count("workgraph_edges"),
        count("workgraph_events"),
        stored_sequence(scene),
    )
}

/// A STORE OBJECT OF AN OPTED-IN HOST THAT HOLDS NO WITNESS. This build
/// does not write past its own ledger: a store object that was built for a
/// host that opted in and holds no witness refuses every write over a file
/// that holds a ledger, typed, before anything is committed. The ledger
/// stays level and attention turns stay open; reads answer; the witness
/// holder writes on. A host that did not opt in is untouched: its write is
/// made, and the store is then written past the ledger.
#[tokio::test]
async fn attention_write_by_an_opted_in_hosts_store_object_with_no_witness_is_refused() {
    use crate::AttentionLedgerOptIn::{OptedIn, OptedOut};

    let scene = Durable::new(true);
    let (item, binding) = scene.goal("pursued by the opted-in host").await;
    let (other, _) = scene.goal("beside it").await;
    assert_eq!(start(&scene), Outcome::Taken);
    let stored = stored_rows(&scene);

    let unheld = a_host_with_no_witness(&scene, OptedIn);
    refused_with_no_witness(
        unheld
            .update(retitled(&item, "moved with no witness"))
            .await,
    );
    refused_with_no_witness(
        unheld
            .create(CreateWorkItemRequest {
                title: "made with no witness".to_string(),
                ..Default::default()
            })
            .await,
    );
    refused_with_no_witness(
        unheld
            .create_goal(goal_request(
                "a goal made with no witness",
                WorkAttentionMode::Pursue,
                session_target(),
            ))
            .await,
    );
    refused_with_no_witness(
        unheld
            .link(crate::LinkWorkItemsRequest {
                realm_id: None,
                namespace: None,
                kind: crate::WorkEdgeKind::Related,
                from_id: item.id.clone(),
                to_id: other.id.clone(),
            })
            .await,
    );
    // The store's view for a caller is the same store object's.
    let for_a_caller = unheld
        .for_caller(WorkOwnerKey::agent("a-caller").expect("owner key"))
        .await
        .expect("the view for a caller");
    refused_with_no_witness(
        for_a_caller
            .update(retitled(&item, "moved by a caller with no witness"))
            .await,
    );
    assert_eq!(
        unheld
            .get(None, None, item.id.clone())
            .await
            .expect("a read answers")
            .revision,
        item.revision
    );

    assert_eq!(stored_rows(&scene), stored, "nothing was committed");
    assert_eq!(
        stored_store_seen(&scene),
        Some(stored_sequence(&scene)),
        "the ledger stays level"
    );
    assert_eq!(start(&scene), Outcome::Taken, "attention turns stay open");
    assert_eq!(
        scene.decide(&binding, &item, 0),
        AttentionTurnStartDecision::UpToDate
    );

    // The witness holder writes on.
    scene.move_item(&other).await;
    assert_eq!(start(&scene), Outcome::Taken);

    // A host that did not opt in is untouched.
    a_host_with_no_witness(&scene, OptedOut)
        .update(retitled(&item, "moved by a host that did not opt in"))
        .await
        .expect("the write of a host that did not opt in is made");
    assert!(
        start_is_closed(&start(&scene)),
        "and the store is written past the ledger"
    );
}

/// THE GOAL STATUS READ. The read's continuity verdict names the store
/// written past the ledger with a word of its own, while the witness still
/// names the ledger; the read's answer gains no member, so no sequence and
/// no count of the store reach a caller.
#[tokio::test]
async fn attention_goal_status_read_names_a_store_written_past_the_ledger() {
    use crate::{AttentionContinuityVerdict, AttentionContinuityView, AttentionWitnessView};

    let scene = Durable::new(true);
    let (_, binding) = scene.goal("read by its goal status").await;
    let (other, _) = scene.goal("written by the other writer").await;
    let status_of = |scene: &Durable| {
        let service = scene.service.clone();
        let binding_id = binding.binding_id.clone();
        async move {
            service
                .goal_attention_status(crate::GoalStatusRequest {
                    binding_id,
                    realm_id: None,
                    namespace: None,
                })
                .await
                .expect("the goal status read")
        }
    };
    let carried = status_of(&scene).await;
    assert!(matches!(
        carried.attention_continuity,
        Some(AttentionContinuityView::Read {
            verdict: AttentionContinuityVerdict::Carried,
            ..
        })
    ));
    let members = |status: &crate::GoalAttentionStatus| -> Vec<String> {
        serde_json::to_value(status).expect("wire")["attention_continuity"]
            .as_object()
            .expect("the continuity read is an object")
            .keys()
            .cloned()
            .collect()
    };
    let members_while_carried = members(&carried);

    written_by_the_other(&scene, &other).await;

    let status = status_of(&scene).await;
    assert!(
        matches!(
            status.attention_continuity,
            Some(AttentionContinuityView::Read {
                witness: AttentionWitnessView::Held {
                    names_ledger: true,
                    ..
                },
                verdict: AttentionContinuityVerdict::StoreWrittenPast,
                ..
            })
        ),
        "the verdict names the cause: {:?}",
        status.attention_continuity
    );
    assert_eq!(
        serde_json::to_value(&status).expect("wire")["attention_continuity"]["verdict"],
        serde_json::json!("store_written_past")
    );
    assert_eq!(
        members(&status),
        members_while_carried,
        "the read gains no member"
    );
}

/// BEFORE ANY LEDGER. A file that holds no ledger has nothing a write can
/// pass: the same store object's write is made, and the ledger that is
/// created afterwards is level with it. From the creation on that store
/// object is refused.
#[tokio::test]
async fn attention_write_before_any_ledger_is_made_and_the_ledger_begins_level() {
    let scene = Durable::new(false);
    let unheld = a_host_with_no_witness(&scene, crate::AttentionLedgerOptIn::OptedIn);

    let made = unheld
        .create(CreateWorkItemRequest {
            title: "made before any ledger".to_string(),
            ..Default::default()
        })
        .await
        .expect("a write over a file with no ledger is made");

    scene
        .store
        .ensure_attention_weighing_ledger()
        .expect("the ledger");
    assert_eq!(
        stored_store_seen(&scene),
        Some(stored_sequence(&scene)),
        "the ledger begins level with what was written before it"
    );
    assert_eq!(start(&scene), Outcome::Taken);

    refused_with_no_witness(unheld.update(retitled(&made, "after the ledger")).await);
    assert_eq!(start(&scene), Outcome::Taken);
}
