//! The way back to a release that knows only whole session documents: the
//! listing of the sessions that hold segments, the call that saves every
//! document whole again, what such a release answers for a realm before and
//! after that call, and a journal checkpoint made after the declaration was
//! withdrawn.
//!
//! "A release without segments" is the adapter opened without the layer that
//! keeps documents as segments
//! ([`SpiRuntimeStore::open_as_release_without_segments`]): a loaded body
//! reaches the importer as the host holds it. The importer, the journal's
//! codec and the in-memory store are the files such a release has, and the
//! adapter differs from that release's only by its calls into that layer.

use meerkat_core::SessionLifecycleTerminal;

use super::*;
use crate::store::recovery_obligation::scan_contract;

/// The whole form: the committed document as one value, the candidate too
/// while a run is in flight, and no manifest or segment.
fn whole_form(run_in_flight: bool) -> StoredForm {
    StoredForm {
        whole_session: true,
        whole_candidate: run_in_flight,
        session_manifest: false,
        candidate_manifest: false,
        segments: 0,
    }
}

/// `ids` in id order, as the calls answer them.
fn in_id_order(mut ids: Vec<LogicalRuntimeId>) -> Vec<LogicalRuntimeId> {
    ids.sort_by(|left, right| left.0.cmp(&right.0));
    ids
}

/// How many journal operations in `runtime`'s visible rows on the host name
/// a manifest or a segment, spilled rows included: zero once nothing of the
/// segmented form is left on the host, not even a superseded row.
fn segment_operations(host: &TestHost, runtime: &LogicalRuntimeId) -> usize {
    fn naming_segments(operations: &[RowOp]) -> usize {
        operations
            .iter()
            .filter(|operation| match operation {
                RowOp::Put(key, _) | RowOp::PutChunk(key, _) | RowOp::Delete(key) => {
                    key == "ssm" || key == "wptm" || key.starts_with("sg/")
                }
                RowOp::Reset | RowOp::Spill(_) => false,
            })
            .count()
    }
    let window = host_window(host, runtime);
    let mut found = 0;
    for index in window.start..window.end {
        let row = host
            .row_at(ScopeKind::Session, &window.name, index)
            .expect("a visible row");
        let operations = codec::decode_row(&row).expect("the row decodes");
        found += naming_segments(&operations);
        for operation in operations {
            if let RowOp::Spill(chunk) = operation {
                let packed = chunk_bytes(host, chunk.name.as_str());
                for inner in codec::unpack_rows(&packed).expect("the spill unpacks") {
                    found += naming_segments(
                        &codec::decode_row(&inner).expect("the spilled row decodes"),
                    );
                }
            }
        }
    }
    found
}

/// Open the realm over `host`, once the last writer's lease ended, as a
/// release without segments does.
async fn open_without_segments(
    host: &Arc<TestHost>,
) -> Result<(Arc<SpiRealm>, SpiRuntimeStore), SpiError> {
    host.expire_lease();
    let realm = SpiRealm::open(Arc::clone(host) as _, SpiRealmConfig::default())
        .await
        .expect("the realm's fence and listing open");
    let store = SpiRuntimeStore::open_as_release_without_segments(Arc::clone(&realm)).await?;
    Ok((realm, store))
}

/// A store written partly before its host declared segmented documents and
/// partly under the declaration.
struct Written {
    host: Arc<TestHost>,
    /// The session in the middle of a run: its runtime, its committed
    /// document, the session as the run's last round left it, and the run.
    live_id: LogicalRuntimeId,
    live_base: Vec<u8>,
    live: Session,
    run: Run,
    /// The session saved before the declaration: the only one that holds no
    /// segment.
    whole_id: LogicalRuntimeId,
    /// The idle session.
    idle_id: LogicalRuntimeId,
    /// The archived session.
    archived_id: LogicalRuntimeId,
    /// Every session at rest with its committed document: the one saved
    /// before the declaration, an idle one, a short one, an archived one, a
    /// retired member's and a destroyed one's.
    at_rest: Vec<(LogicalRuntimeId, Vec<u8>)>,
}

impl Written {
    /// The sessions saved under the declaration, in id order.
    fn segmented(&self) -> Vec<LogicalRuntimeId> {
        in_id_order(
            self.at_rest
                .iter()
                .map(|(id, _)| id.clone())
                .filter(|id| *id != self.whole_id)
                .chain([self.live_id.clone()])
                .collect(),
        )
    }

    /// How many sessions the store holds.
    fn sessions(&self) -> usize {
        self.at_rest.len() + 1
    }
}

/// Write the store of [`Written`]: one session before the declaration, the
/// others under it. Answers the process that wrote it, still open.
async fn written_store() -> (Written, (Arc<SpiRealm>, SpiRuntimeStore)) {
    let host = Arc::new(TestHost::new());
    let opened = open(&host).await;
    let mut at_rest = Vec::new();

    // Saved before the declaration: one whole document, in a chunk.
    let whole = long_session(6, 64 * 1024);
    let whole_id = LogicalRuntimeId::for_session(whole.id());
    commit_base(&opened.1, &whole_id, &whole).await;
    at_rest.push((whole_id.clone(), document(&whole)));

    host.declare_segmented_documents(true);
    let opened = reopen(&host, opened).await;

    // In the middle of a run.
    let mut live = long_session(6, 64 * 1024);
    let live_id = LogicalRuntimeId::for_session(live.id());
    let live_base = document(&live);
    commit_base(&opened.1, &live_id, &live).await;
    let mut run = Run::start(&opened.1, &live_id).await;
    append_round(&mut live, 0);
    run.round(&opened.1, &live_id, &live)
        .await
        .expect("the round commits");

    // Idle, and a short one whose document is a single segment.
    let idle = long_session(4, 64 * 1024);
    let idle_id = LogicalRuntimeId::for_session(idle.id());
    commit_base(&opened.1, &idle_id, &idle).await;
    at_rest.push((idle_id.clone(), document(&idle)));
    let short = long_session(1, 2 * 1024);
    let short_id = LogicalRuntimeId::for_session(short.id());
    commit_base(&opened.1, &short_id, &short).await;
    at_rest.push((short_id, document(&short)));

    // Archived: its document carries the terminal, and its body leaves
    // memory once the archive landed.
    let mut archived = long_session(5, 64 * 1024);
    archived
        .set_lifecycle_terminal(SessionLifecycleTerminal::Archived)
        .expect("the terminal is set");
    let archived_id = LogicalRuntimeId::for_session(archived.id());
    commit_base(&opened.1, &archived_id, &archived).await;
    assert!(
        !opened.1.runtime_loaded_for_test(&archived_id.0).await,
        "an archived session's body leaves memory"
    );
    at_rest.push((archived_id.clone(), document(&archived)));

    // A retired member's session, and a destroyed one's.
    for (messages, state) in [(3_u64, RuntimeState::Retired), (2, RuntimeState::Destroyed)] {
        let session = long_session(messages, 64 * 1024);
        let id = LogicalRuntimeId::for_session(session.id());
        commit_base(&opened.1, &id, &session).await;
        opened
            .1
            .commit_machine_lifecycle(&id, scan_contract::ended_lifecycle(state), &[])
            .await
            .expect("the runtime ends");
        at_rest.push((id, document(&session)));
    }

    for (id, _) in &at_rest {
        let form = stored_form(&host, id);
        if *id == whole_id {
            assert_eq!(form, whole_form(false), "saved before the declaration");
        } else {
            assert!(
                form.session_manifest && form.segments > 0 && !form.whole_session,
                "saved under the declaration: {form:?}"
            );
        }
    }
    let form = stored_form(&host, &live_id);
    assert!(
        form.session_manifest && form.candidate_manifest && form.segments > 0,
        "the run's documents are segments: {form:?}"
    );
    let written = Written {
        host,
        live_id,
        live_base,
        live,
        run,
        whole_id,
        idle_id,
        archived_id,
        at_rest,
    };
    (written, opened)
}

// The row that decides the way back. A store is written under the
// declaration: a session in the middle of a run, an idle one, a short one, an
// archived one, a retired member's and a destroyed one's, beside a session
// saved before the declaration. The host withdraws the declaration and the
// process restarts. The listing names exactly the sessions that hold
// segments and writes nothing; the call saves each of them whole, the
// archived, retired and destroyed ones and the one in the middle of its run
// included. A second call finds nothing to save and writes nothing. A release
// without segments then opens the realm, reads every session's committed
// document and the run's candidate byte for byte, answers its session
// listing, its delivery authority listing and its controller custody, and
// goes on with the run to its boundary.
#[tokio::test]
async fn a_release_without_segments_serves_the_realm_once_every_document_was_saved_whole() {
    let (mut written, opened) = written_store().await;
    let host = Arc::clone(&written.host);

    host.declare_segmented_documents(false);
    let opened = reopen(&host, opened).await;
    let before = host_image(&host);
    let listing = opened
        .1
        .sessions_holding_segments()
        .await
        .expect("the listing answers");
    assert_eq!(
        listing.segmented,
        written.segmented(),
        "every session saved under the declaration, and no other"
    );
    assert_eq!(listing.whole, 1, "the session saved before the declaration");
    assert!(
        listing.unexamined.is_empty() && listing.unnamed.is_empty(),
        "{listing:?}"
    );
    assert!(!listing.is_clear());
    assert!(host_image(&host) == before, "the listing wrote nothing");
    assert!(
        segment_operations(&host, &written.idle_id) > 0,
        "before the call the idle session's rows carry its segments"
    );

    let report = opened
        .1
        .save_session_documents_whole()
        .await
        .expect("the call answers");
    assert_eq!(report.saved, written.segmented());
    assert_eq!(report.whole, 1);
    assert!(report.is_clear(), "{report:?}");
    for (id, _) in &written.at_rest {
        assert_eq!(stored_form(&host, id), whole_form(false), "{id:?}");
    }
    assert_eq!(
        stored_form(&host, &written.live_id),
        whole_form(true),
        "the run's two documents are whole"
    );
    for id in written.segmented() {
        assert!(
            host_window(&host, &id).start > 0,
            "the save started the rows of {id:?} over"
        );
        assert_eq!(
            segment_operations(&host, &id),
            0,
            "no row of {id:?} names a manifest or a segment any more"
        );
    }
    assert!(
        !opened
            .1
            .runtime_loaded_for_test(&written.archived_id.0)
            .await,
        "the archived session's body left memory again"
    );

    // A second call finds nothing to save and writes nothing.
    let before = host_image(&host);
    let again = opened
        .1
        .save_session_documents_whole()
        .await
        .expect("the call answers again");
    assert!(again.saved.is_empty() && again.is_clear(), "{again:?}");
    assert_eq!(again.whole, written.sessions());
    assert!(host_image(&host) == before, "a second call wrote nothing");
    assert!(
        opened
            .1
            .sessions_holding_segments()
            .await
            .expect("the listing answers")
            .is_clear(),
        "no session holds segments"
    );

    // A release without segments opens the realm and serves it.
    drop(opened);
    let (_realm, old) = open_without_segments(&host)
        .await
        .expect("a release without segments opens the realm");
    for (id, committed) in &written.at_rest {
        assert!(
            committed_document(&old, id).await == *committed,
            "it reads {id:?}"
        );
    }
    assert!(
        committed_document(&old, &written.live_id).await == written.live_base,
        "it reads the committed document of the session in the middle of a run"
    );
    assert!(
        candidate_document(&old, &written.live_id).await == Some(document(&written.live)),
        "and the run's candidate"
    );
    assert_eq!(
        realm_wide_answers(&old).await.expect(
            "its session listing, delivery authority listing and controller custody answer"
        ),
        written.sessions()
    );

    // It goes on with the run and ends it.
    append_round(&mut written.live, 1);
    written
        .run
        .round(&old, &written.live_id, &written.live)
        .await
        .expect("the round commits");
    written.run.promote(&old, &written.live_id).await;
    assert!(
        committed_document(&old, &written.live_id).await == document(&written.live),
        "the boundary it commits is the run's last candidate"
    );
    assert_eq!(stored_form(&host, &written.live_id), whole_form(false));
}

// What going back without that call costs. The same store, the declaration
// withdrawn, and no document saved whole. While a session that holds segments
// is in the middle of a run, a release without segments does not open the
// realm: recovery must act on that session, so its body is read at open, and
// the importer refuses the entry group it does not know. Once that run ended
// the realm opens, since nothing of a session at rest is read at open. One
// read of a session that holds segments is then refused as stored data that
// does not import, and it poisons the session's scope: from that read on the
// session refuses, and so do the session listing, the delivery authority
// listing and the controller custody, for the whole realm, until that release
// restarts. Nothing is destroyed: the release that wrote the store reads
// every session afterwards.
#[tokio::test]
async fn a_release_without_segments_cannot_serve_a_realm_that_still_holds_segments() {
    let (written, opened) = written_store().await;
    let host = Arc::clone(&written.host);
    let Written {
        live_id,
        mut live,
        mut run,
        whole_id,
        idle_id,
        at_rest,
        ..
    } = written;
    host.declare_segmented_documents(false);
    drop(opened);

    let refused = open_without_segments(&host).await.map(|_| ());
    assert!(
        matches!(
            &refused,
            Err(SpiError::Corrupt(detail)) if detail.contains("entry group sg is unknown")
        ),
        "a session in the middle of a run fails the open: {refused:?}"
    );

    // The run ends under the release that wrote the store. The declaration
    // is withdrawn, so the run's session is whole from then on; the sessions
    // at rest still hold their segments.
    host.expire_lease();
    let opened = open(&host).await;
    append_round(&mut live, 1);
    run.round(&opened.1, &live_id, &live)
        .await
        .expect("the round commits");
    run.promote(&opened.1, &live_id).await;
    assert_eq!(stored_form(&host, &live_id), whole_form(false));
    drop(opened);

    let (_realm, old) = open_without_segments(&host)
        .await
        .expect("with every session at rest the realm opens");
    assert_eq!(
        realm_wide_answers(&old)
            .await
            .expect("the realm-wide answers"),
        at_rest.len() + 1
    );
    let whole = at_rest
        .iter()
        .find(|(id, _)| *id == whole_id)
        .map(|(_, committed)| committed)
        .expect("the session saved before the declaration");
    assert!(
        committed_document(&old, &whole_id).await == *whole,
        "a session that holds no segment is read"
    );

    let read = old
        .load_committed_whole_blob_snapshot(&idle_id)
        .await
        .map(|document| document.is_some());
    assert!(
        matches!(
            &read,
            Err(RuntimeStoreError::Corrupt(detail)) if detail.contains("entry group sg is unknown")
        ),
        "a read of a session that holds segments is refused: {read:?}"
    );
    let again = old
        .load_committed_whole_blob_snapshot(&idle_id)
        .await
        .map(|document| document.is_some());
    assert!(
        matches!(again, Err(RuntimeStoreError::ScopeRefused { .. })),
        "the session refuses from then on: {again:?}"
    );
    let sessions = old
        .list_runtime_session_catalog_entries(meerkat_core::SessionFilter::default())
        .await
        .map(|sessions| sessions.len());
    assert!(
        matches!(sessions, Err(RuntimeStoreError::ScopeRefused { .. })),
        "the session listing refuses: {sessions:?}"
    );
    let authorities = old
        .list_runtime_delivery_authorities()
        .await
        .map(|authorities| authorities.len());
    assert!(
        matches!(authorities, Err(RuntimeStoreError::ScopeRefused { .. })),
        "the delivery authority listing refuses: {authorities:?}"
    );
    {
        let claim = RuntimeStore::execution_custody(&old)
            .expect("the store has an execution custody")
            .try_acquire_governed()
            .expect("the execution claim");
        let custody = RuntimeStore::try_controller_mutation_custody(&old, &claim).map(drop);
        assert!(
            matches!(custody, Err(RuntimeStoreError::ScopeRefused { .. })),
            "the controller custody refuses: {custody:?}"
        );
    }
    assert!(
        committed_document(&old, &whole_id).await == *whole,
        "a session that holds no segment is still read"
    );

    // A restart of that release lifts the refusals, until its next read of a
    // session that holds segments.
    drop(old);
    let (_realm, old) = open_without_segments(&host)
        .await
        .expect("the realm opens again");
    assert_eq!(
        realm_wide_answers(&old)
            .await
            .expect("the realm-wide answers after the restart"),
        at_rest.len() + 1
    );
    drop(old);

    // Nothing was destroyed.
    host.expire_lease();
    let opened = open(&host).await;
    for (id, committed) in &at_rest {
        assert!(
            committed_document(&opened.1, id).await == *committed,
            "the release that wrote the store reads {id:?}"
        );
    }
    assert!(
        committed_document(&opened.1, &live_id).await == document(&live),
        "and the session whose run ended"
    );
}

// A session in the middle of a run is saved whole like any other, and its
// run goes on in the same process: the next round and the boundary commit as
// whole documents, and the committed history reads back after a restart.
#[tokio::test]
async fn a_run_in_flight_goes_on_after_its_documents_were_saved_whole() {
    let host = segmented_host();
    let opened = open(&host).await;
    let mut session = long_session(6, 64 * 1024);
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    let base = document(&session);
    commit_base(&opened.1, &runtime_id, &session).await;
    let mut run = Run::start(&opened.1, &runtime_id).await;
    for round in 0..2 {
        append_round(&mut session, round);
        run.round(&opened.1, &runtime_id, &session)
            .await
            .expect("the round commits");
    }

    host.declare_segmented_documents(false);
    let opened = reopen(&host, opened).await;
    let report = opened
        .1
        .save_session_documents_whole()
        .await
        .expect("the call answers");
    assert_eq!(report.saved, vec![runtime_id.clone()]);
    assert!(report.is_clear(), "{report:?}");
    assert_eq!(stored_form(&host, &runtime_id), whole_form(true));
    assert!(
        committed_document(&opened.1, &runtime_id).await == base,
        "the committed document is unchanged"
    );
    assert!(
        candidate_document(&opened.1, &runtime_id).await == Some(document(&session)),
        "and so is the run's candidate"
    );

    append_round(&mut session, 2);
    run.round(&opened.1, &runtime_id, &session)
        .await
        .expect("the round after the call commits");
    assert_eq!(stored_form(&host, &runtime_id), whole_form(true));
    run.promote(&opened.1, &runtime_id).await;
    assert_eq!(stored_form(&host, &runtime_id), whole_form(false));

    let opened = reopen(&host, opened).await;
    assert!(
        committed_document(&opened.1, &runtime_id).await == document(&session),
        "the committed history reads back after a restart"
    );
    assert_eq!(candidate_document(&opened.1, &runtime_id).await, None);
}

// While the host declares segmented documents the call is refused and writes
// nothing: the next save would cut the documents again. The listing answers
// under the declaration.
#[tokio::test]
async fn documents_are_not_saved_whole_while_the_host_declares_segments() {
    let host = segmented_host();
    let opened = open(&host).await;
    let session = long_session(4, 64 * 1024);
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    commit_base(&opened.1, &runtime_id, &session).await;
    let before = host_image(&host);

    let refused = opened
        .1
        .save_session_documents_whole()
        .await
        .map(|report| report.saved.len());
    assert!(
        matches!(
            &refused,
            Err(RuntimeStoreError::WriteFailed(detail))
                if detail.contains("declares segmented session documents")
        ),
        "{refused:?}"
    );
    assert!(
        host_image(&host) == before,
        "the refused call wrote nothing"
    );
    let listing = opened
        .1
        .sessions_holding_segments()
        .await
        .expect("the listing answers");
    assert_eq!(listing.segmented, vec![runtime_id]);
    assert!(host_image(&host) == before, "the listing wrote nothing");
}

// A batch of the call that does not land. The session it belonged to still
// holds its segments and is named with the cause; the other sessions are
// saved. In that process the session refuses, as after any batch that did
// not land, so a second call names it again and saves nothing more. After a
// restart the call saves it, and a release without segments reads every
// session.
#[tokio::test]
async fn a_session_whose_save_did_not_land_is_named_and_saved_after_a_restart() {
    let host = segmented_host();
    let opened = open(&host).await;
    let mut sessions = Vec::new();
    for (messages, bytes) in [(4_u64, 64 * 1024_usize), (1, 16 * 1024), (3, 64 * 1024)] {
        let session = long_session(messages, bytes);
        let id = LogicalRuntimeId::for_session(session.id());
        commit_base(&opened.1, &id, &session).await;
        sessions.push((id, document(&session)));
    }
    host.declare_segmented_documents(false);
    let opened = reopen(&host, opened).await;

    host.faults.lock().unwrap().conflict = 1;
    let report = opened
        .1
        .save_session_documents_whole()
        .await
        .expect("the call answers");
    assert_eq!(report.saved.len(), 2, "{report:?}");
    let [unsaved] = report.not_saved.as_slice() else {
        unreachable!("one session was not saved: {report:?}");
    };
    assert!(!unsaved.cause.is_empty(), "the cause is named");
    assert!(!report.is_clear());
    let form = stored_form(&host, &unsaved.runtime_id);
    assert!(
        form.session_manifest && form.segments > 0 && !form.whole_session,
        "the session whose batch did not land still holds its segments: {form:?}"
    );
    for id in &report.saved {
        assert_eq!(stored_form(&host, id), whole_form(false), "{id:?}");
    }

    let again = opened
        .1
        .save_session_documents_whole()
        .await
        .expect("the call answers again");
    assert!(again.saved.is_empty(), "{again:?}");
    assert_eq!(again.whole, 2);
    let [still] = again.not_saved.as_slice() else {
        unreachable!("the session is named again: {again:?}");
    };
    assert_eq!(still.runtime_id, unsaved.runtime_id);
    let listing = opened
        .1
        .sessions_holding_segments()
        .await
        .expect("the listing answers");
    assert!(
        listing.segmented.is_empty() && listing.unexamined.len() == 1 && !listing.is_clear(),
        "a session that refuses is never taken as whole: {listing:?}"
    );

    let opened = reopen(&host, opened).await;
    let report = opened
        .1
        .save_session_documents_whole()
        .await
        .expect("the call answers after the restart");
    assert_eq!(report.saved, vec![unsaved.runtime_id.clone()]);
    assert!(report.is_clear(), "{report:?}");
    drop(opened);
    let (_realm, old) = open_without_segments(&host)
        .await
        .expect("a release without segments opens the realm");
    for (id, committed) in &sessions {
        assert!(
            committed_document(&old, id).await == *committed,
            "it reads {id:?}"
        );
    }
}

// A session whose segmented document does not hold together (a segment its
// manifest names is gone from the host). The listing reads which entries a
// session holds, not its documents, so it names the session. The call cannot
// put the document together: it names the session with the cause, rewrites
// nothing of it, and saves the others. Nothing of that document reached
// memory, so its scope is not poisoned: the realm's session listing, its
// delivery authority listing and its controller custody answer after the
// call, and a second call names the session again for the same cause.
#[tokio::test]
async fn a_session_that_does_not_hold_together_is_named_and_the_others_are_saved() {
    let host = segmented_host();
    let opened = open(&host).await;
    let broken = long_session(6, 64 * 1024);
    let broken_id = LogicalRuntimeId::for_session(broken.id());
    commit_base(&opened.1, &broken_id, &broken).await;
    let sound = long_session(4, 64 * 1024);
    let sound_id = LogicalRuntimeId::for_session(sound.id());
    commit_base(&opened.1, &sound_id, &sound).await;
    drop(opened);
    alter_first_segment(&host, &broken_id, |key, _| RowOp::Delete(key));

    host.declare_segmented_documents(false);
    host.expire_lease();
    let opened = open(&host).await;
    let listing = opened
        .1
        .sessions_holding_segments()
        .await
        .expect("the listing answers");
    assert_eq!(
        listing.segmented,
        in_id_order(vec![broken_id.clone(), sound_id.clone()])
    );
    // The broken session's scope as the host holds it: its version, its
    // head and its rows.
    let broken_scope = |host: &TestHost| {
        let prefix = runtime_scope_prefix(&broken_id);
        host.scopes_of(ScopeKind::Session)
            .into_iter()
            .find(|(name, _)| name.starts_with(&prefix))
            .map(|(_, scope)| (scope.version.get(), scope.head, scope.rows))
            .expect("the session's scope is on the host")
    };
    let before = broken_scope(&host);

    let report = opened
        .1
        .save_session_documents_whole()
        .await
        .expect("the call answers");
    assert_eq!(report.saved, vec![sound_id.clone()]);
    let [unsaved] = report.not_saved.as_slice() else {
        unreachable!("one session was not saved: {report:?}");
    };
    assert_eq!(unsaved.runtime_id, broken_id);
    assert!(
        unsaved.cause.contains("that its scope does not hold"),
        "{}",
        unsaved.cause
    );
    assert_eq!(stored_form(&host, &sound_id), whole_form(false));
    assert!(
        broken_scope(&host) == before,
        "nothing of the session that does not hold together was rewritten"
    );
    assert!(
        committed_document(&opened.1, &sound_id).await == document(&sound),
        "the session that was saved reads back"
    );

    assert!(
        !opened.0.has_poisoned_scopes(),
        "the session that does not hold together is not poisoned"
    );
    assert_eq!(
        realm_wide_answers(&opened.1).await.expect(
            "the session listing, the delivery authority listing and the controller custody \
             answer"
        ),
        2
    );
    let again = opened
        .1
        .save_session_documents_whole()
        .await
        .expect("the call answers again");
    assert!(again.saved.is_empty(), "{again:?}");
    assert_eq!(again.whole, 1);
    let [still] = again.not_saved.as_slice() else {
        unreachable!("the session is named again: {again:?}");
    };
    assert_eq!(still, unsaved, "for the same cause");
    assert!(
        broken_scope(&host) == before,
        "and nothing of it was rewritten"
    );
}

// A call dropped while a session's batch is in flight. The batch runs on a
// task that owns the session's scope, so it lands and is adopted without its
// caller: the session is whole on the host, nothing refuses, and the next
// call finds nothing left to save.
#[tokio::test]
async fn a_call_dropped_during_a_batch_leaves_the_session_whole_and_nothing_refusing() {
    let host = segmented_host();
    let opened = open(&host).await;
    // A short document: its whole form is one value in the batch, with no
    // chunk batch before it, so one commit is in flight.
    let session = long_session(1, 16 * 1024);
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    commit_base(&opened.1, &runtime_id, &session).await;
    host.declare_segmented_documents(false);
    let (realm, store) = reopen(&host, opened).await;
    let store = Arc::new(store);

    let gate = Arc::new(tokio::sync::Notify::new());
    let started = host.commits_started.load(Ordering::Acquire);
    *host.commit_gate.lock().unwrap() = Some(Arc::clone(&gate));
    let call = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.save_session_documents_whole().await })
    };
    while host.commits_started.load(Ordering::Acquire) == started {
        tokio::task::yield_now().await;
    }
    call.abort();
    assert!(call.await.unwrap_err().is_cancelled());
    *host.commit_gate.lock().unwrap() = None;
    gate.notify_one();

    // The next call waits for the session's lock, which the batch's task
    // holds until the batch settled.
    let report = store
        .save_session_documents_whole()
        .await
        .expect("the next call answers");
    assert!(report.saved.is_empty() && report.is_clear(), "{report:?}");
    assert_eq!(
        report.whole, 1,
        "the dropped call's batch saved the session"
    );
    assert_eq!(stored_form(&host, &runtime_id), whole_form(false));
    assert!(realm.realm_poisoned().is_none() && !realm.has_poisoned_scopes());
    assert!(
        committed_document(&store, &runtime_id).await == document(&session),
        "the session reads back"
    );
}

// A session the store refuses (here a quarantined one: the host reports a
// conflict for its scope) is named as not examined by the listing and as not
// saved by the call, never left out: whether it holds segments is unknown.
#[tokio::test]
async fn a_session_the_store_refuses_is_named_and_never_taken_as_whole() {
    let host = segmented_host();
    let opened = open(&host).await;
    let refused = long_session(3, 64 * 1024);
    let refused_id = LogicalRuntimeId::for_session(refused.id());
    commit_base(&opened.1, &refused_id, &refused).await;
    let sound = long_session(4, 64 * 1024);
    let sound_id = LogicalRuntimeId::for_session(sound.id());
    commit_base(&opened.1, &sound_id, &sound).await;
    drop(opened);

    host.declare_segmented_documents(false);
    host.expire_lease();
    host.conflict_scope(ScopeKind::Session, &runtime_scope_prefix(&refused_id))
        .expect("one conflicted scope");
    let opened = open(&host).await;

    let listing = opened
        .1
        .sessions_holding_segments()
        .await
        .expect("the listing answers");
    assert_eq!(listing.segmented, vec![sound_id.clone()]);
    let [unexamined] = listing.unexamined.as_slice() else {
        unreachable!("one session was not examined: {listing:?}");
    };
    assert_eq!(unexamined.runtime_id, refused_id);
    assert!(!listing.is_clear());

    let report = opened
        .1
        .save_session_documents_whole()
        .await
        .expect("the call answers");
    assert_eq!(report.saved, vec![sound_id.clone()]);
    let [unsaved] = report.not_saved.as_slice() else {
        unreachable!("one session was not saved: {report:?}");
    };
    assert_eq!(unsaved.runtime_id, refused_id);
    assert!(!report.is_clear());
    assert_eq!(stored_form(&host, &sound_id), whole_form(false));
}

// What an examination costs for a session at rest that holds no segment: its
// journal rows, and none of its documents. Two long sessions are saved whole
// (each document sits in a chunk scope of its own) and the process restarts.
// The listing reads rows of the two session scopes only, far fewer bytes
// than one document, and loads neither body. A second listing reads nothing:
// a session found whole is remembered. The call that saves documents whole
// examines the same way: it reads nothing more, saves nothing and writes
// nothing.
#[tokio::test]
async fn an_examination_reads_the_rows_of_a_session_at_rest_and_none_of_its_documents() {
    let host = Arc::new(TestHost::new());
    let opened = open(&host).await;
    let mut ids = Vec::new();
    let mut shortest = u64::MAX;
    for messages in [6_u64, 8] {
        let session = long_session(messages, 64 * 1024);
        let id = LogicalRuntimeId::for_session(session.id());
        commit_base(&opened.1, &id, &session).await;
        shortest = shortest.min(document(&session).len() as u64);
        ids.push(id);
    }
    let opened = reopen(&host, opened).await;
    for id in &ids {
        assert!(
            !opened.1.runtime_loaded_for_test(&id.0).await,
            "a session at rest is not read at open"
        );
    }
    let row_reads = |calls: Vec<HostCall>| -> Vec<ScopeKind> {
        calls
            .into_iter()
            .filter_map(|call| match call {
                HostCall::ReadRows { kind, .. } => Some(kind),
                _ => None,
            })
            .collect()
    };

    host.take_calls();
    let read = host.rows_read_bytes();
    let listing = opened
        .1
        .sessions_holding_segments()
        .await
        .expect("the listing answers");
    assert!(listing.is_clear(), "{listing:?}");
    assert_eq!(listing.whole, 2);
    let reads = row_reads(host.take_calls());
    assert!(
        !reads.is_empty() && reads.iter().all(|kind| *kind == ScopeKind::Session),
        "it reads rows of the session scopes and of no chunk: {reads:?}"
    );
    let read = host.rows_read_bytes() - read;
    assert!(
        read < shortest / 8,
        "it read {read} row bytes; the shorter document is {shortest} bytes"
    );
    for id in &ids {
        assert!(
            !opened.1.runtime_loaded_for_test(&id.0).await,
            "the listing loads no body"
        );
    }

    let listing = opened
        .1
        .sessions_holding_segments()
        .await
        .expect("the listing answers again");
    assert!(listing.is_clear(), "{listing:?}");
    assert!(
        row_reads(host.take_calls()).is_empty(),
        "a session found whole is not read again"
    );

    let before = host_image(&host);
    let report = opened
        .1
        .save_session_documents_whole()
        .await
        .expect("the call answers");
    assert!(report.saved.is_empty() && report.is_clear(), "{report:?}");
    assert_eq!(report.whole, 2);
    assert!(
        row_reads(host.take_calls()).is_empty(),
        "the call reads nothing more"
    );
    assert!(host_image(&host) == before, "and writes nothing");
}

// What is remembered of a session found whole ends when its body loads. A
// session saved before the declaration is examined at rest: found whole, and
// not read again by the next examination. Its body then loads: the session
// is saved again under the declaration, which cuts its document into
// segments, and archived, so its body leaves memory. The next examination
// reads the session again and finds its segments.
#[tokio::test]
async fn a_session_found_whole_is_examined_again_once_its_body_was_loaded() {
    let host = Arc::new(TestHost::new());
    let opened = open(&host).await;
    let mut session = long_session(4, 64 * 1024);
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    commit_base(&opened.1, &runtime_id, &session).await;

    host.declare_segmented_documents(true);
    let opened = reopen(&host, opened).await;
    let row_reads = |host: &TestHost| {
        host.take_calls()
            .into_iter()
            .filter(|call| matches!(call, HostCall::ReadRows { .. }))
            .count()
    };
    host.take_calls();
    let listing = opened
        .1
        .sessions_holding_segments()
        .await
        .expect("the listing answers");
    assert!(listing.is_clear(), "{listing:?}");
    assert_eq!(listing.whole, 1);
    assert!(row_reads(&host) > 0, "the session's rows were read");
    let listing = opened
        .1
        .sessions_holding_segments()
        .await
        .expect("the listing answers again");
    assert!(listing.is_clear(), "{listing:?}");
    assert_eq!(row_reads(&host), 0, "a session found whole is remembered");

    session
        .set_lifecycle_terminal(SessionLifecycleTerminal::Archived)
        .expect("the terminal is set");
    commit_base(&opened.1, &runtime_id, &session).await;
    assert!(
        !opened.1.runtime_loaded_for_test(&runtime_id.0).await,
        "the archived session's body left memory"
    );
    let form = stored_form(&host, &runtime_id);
    assert!(
        form.session_manifest && form.segments > 0,
        "the save under the declaration cut the document: {form:?}"
    );

    let listing = opened
        .1
        .sessions_holding_segments()
        .await
        .expect("the listing answers a third time");
    assert_eq!(
        listing.segmented,
        vec![runtime_id],
        "the session is read again and its segments are found"
    );
    assert_eq!(listing.whole, 0);
}

// The read of a session at rest can fail where a load of its body would: a
// row that does not decode, and a typed conflict the store answers for the
// scope once the open has listed it. Each such session is named as not
// examined by the listing and as not saved by the call, with the cause, and
// the conflicted one is quarantined as a load quarantines it. The session
// beside them is examined and saved.
#[tokio::test]
async fn a_session_whose_rows_do_not_read_is_named_and_never_taken_as_whole() {
    let host = segmented_host();
    let opened = open(&host).await;
    let mut ids = Vec::new();
    for _ in 0..3 {
        let session = long_session(3, 64 * 1024);
        let id = LogicalRuntimeId::for_session(session.id());
        commit_base(&opened.1, &id, &session).await;
        ids.push(id);
    }
    let [undecodable_id, conflicted_id, sound_id] = ids.as_slice() else {
        unreachable!("three sessions");
    };
    drop(opened);

    host.alter_rows(
        ScopeKind::Session,
        &runtime_scope_prefix(undecodable_id),
        |_, row| {
            row.clear();
            row.extend_from_slice(b"not a row");
        },
    )
    .expect("the session's scope is on the host");
    host.conflict_scope_after_listing(ScopeKind::Session, &runtime_scope_prefix(conflicted_id))
        .expect("one conflicted scope");
    host.declare_segmented_documents(false);
    host.expire_lease();
    let opened = open(&host).await;
    let unread = in_id_order(vec![undecodable_id.clone(), conflicted_id.clone()]);

    let listing = opened
        .1
        .sessions_holding_segments()
        .await
        .expect("the listing answers");
    assert_eq!(listing.segmented, vec![sound_id.clone()]);
    assert_eq!(listing.whole, 0);
    assert_eq!(
        listing
            .unexamined
            .iter()
            .map(|refusal| refusal.runtime_id.clone())
            .collect::<Vec<_>>(),
        unread,
        "{listing:?}"
    );
    assert!(
        listing
            .unexamined
            .iter()
            .all(|refusal| !refusal.cause.is_empty()),
        "each with its cause: {listing:?}"
    );
    assert!(
        opened
            .0
            .quarantined_scopes()
            .iter()
            .any(|quarantined| quarantined.scope.contains(conflicted_id.0.as_str())),
        "the conflicted session is quarantined, as a load quarantines it"
    );

    let report = opened
        .1
        .save_session_documents_whole()
        .await
        .expect("the call answers");
    assert_eq!(report.saved, vec![sound_id.clone()]);
    assert_eq!(
        report
            .not_saved
            .iter()
            .map(|refusal| refusal.runtime_id.clone())
            .collect::<Vec<_>>(),
        unread,
        "{report:?}"
    );
    assert!(!report.is_clear());
    assert_eq!(stored_form(&host, sound_id), whole_form(false));
}

// A journal checkpoint after the declaration was withdrawn, over a scope
// that still holds manifests. A run's rounds under the declaration go on
// until the scope's next commit is a checkpoint; the scope then holds the
// committed document and the candidate as manifests. The host withdraws the
// declaration and the process restarts. The next commit changes neither
// document (an input is accepted) and is the checkpoint: it writes both
// documents whole and leaves no manifest and no segment. The documents read
// back, and a release without segments opens the realm and reads them.
#[tokio::test]
async fn a_checkpoint_after_the_declaration_was_withdrawn_leaves_no_manifest_and_no_segment() {
    let host = segmented_host();
    let opened = open(&host).await;
    let mut session = long_session(6, 64 * 1024);
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    let base = document(&session);
    commit_base(&opened.1, &runtime_id, &session).await;
    let mut run = Run::start(&opened.1, &runtime_id).await;
    let mut round = 0_u64;
    loop {
        let window = host_window(&host, &runtime_id);
        if window.bytes > (CHECKPOINT_FACTOR * window.live).max(CHECKPOINT_MIN_BYTES) {
            assert_eq!(window.start, 0, "no checkpoint was written yet");
            break;
        }
        assert!(round < 400, "no checkpoint is due within 400 rounds");
        append_round(&mut session, round);
        run.round(&opened.1, &runtime_id, &session)
            .await
            .expect("the round commits");
        round += 1;
    }
    let form = stored_form(&host, &runtime_id);
    assert!(
        form.session_manifest && form.candidate_manifest && form.segments > 0,
        "the scope holds both documents as manifests: {form:?}"
    );

    host.declare_segmented_documents(false);
    let before = host_image(&host);
    let opened = reopen(&host, opened).await;
    assert!(
        host_image(&host) == before,
        "the open reads the run's body and writes nothing"
    );
    opened
        .1
        .persist_input_state(
            &runtime_id,
            &persistable(StoredInputState::new_accepted(InputId::new())),
        )
        .await
        .expect("the input persists");
    assert!(
        host_window(&host, &runtime_id).start > 0,
        "that commit was the checkpoint"
    );
    assert_eq!(
        stored_form(&host, &runtime_id),
        whole_form(true),
        "the checkpoint wrote both documents whole, with no manifest and no segment"
    );
    assert!(
        committed_document(&opened.1, &runtime_id).await == base,
        "the committed document reads back"
    );
    assert!(
        candidate_document(&opened.1, &runtime_id).await == Some(document(&session)),
        "and the run's candidate"
    );

    drop(opened);
    let (_realm, old) = open_without_segments(&host)
        .await
        .expect("a release without segments opens the realm");
    assert!(
        committed_document(&old, &runtime_id).await == base,
        "a release without segments reads the committed document"
    );
    assert!(
        candidate_document(&old, &runtime_id).await == Some(document(&session)),
        "and the run's candidate"
    );
}
